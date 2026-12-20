//! Dedicated background GPU inference worker implementing live sliding-window streaming dictation.
//!
//! Keeps the selected Whisper model resident in VRAM (`0 ms` cold start) and supports instant
//! hot-swapping between models at runtime.

use crate::audio::SharedAudioBuffer;
use crate::ffi::{DecodedSegment, LoadedWhisperModel, WhisperLib, WHISPER_SAMPLE_RATE};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Commands sent from the UI / hotkey controller to the inference thread.
#[derive(Debug)]
pub enum TranscriberCommand {
    /// Load or hot-swap a model file into VRAM.
    LoadModel {
        model_path: PathBuf,
        model_name: String,
        use_gpu: bool,
    },
    /// Update decoding options (`language`, `cpu_threads`, `initial_prompt`).
    UpdateOptions {
        language: String,
        cpu_threads: i32,
        initial_prompt: String,
    },
    /// Reset live streaming buffers when starting a fresh dictation session.
    ResetSession,
    /// Flush any remaining uncommitted audio immediately (e.g. right when user clicks Copy & Close),
    /// notifying via the oneshot reply channel once the final text update has been emitted.
    FlushFinal {
        reply: Sender<()>,
    },
    Shutdown,
}

/// Live state updates pushed from the inference worker to the UI.
#[derive(Debug, Clone)]
pub enum TranscriberEvent {
    ModelLoading {
        model_name: String,
    },
    ModelReady {
        model_name: String,
        using_gpu: bool,
        is_multilingual: bool,
        whisper_version: String,
        gpu_device: Option<String>,
    },
    ModelError {
        error: String,
    },
    /// Updated live transcript:
    /// - `committed_delta`: newly finalized text chunk to append permanently to the user's text box.
    /// - `provisional`: in-flight live words currently being spoken (replaces prior provisional tail).
    /// - `latency_ms`: duration of the latest GPU/CPU decode pass.
    TranscriptUpdate {
        committed_delta: Option<String>,
        provisional: String,
        latency_ms: u32,
    },
}

/// RMS speech energy threshold (~-44 dBFS) used to gate silence and prevent Whisper hallucinations.
const SPEECH_RMS_THRESHOLD: f32 = 0.0055;
/// Trailing silence duration (900 ms) after speech that commits the active phrase cleanly.
const SILENCE_COMMIT_SAMPLES: usize = (WHISPER_SAMPLE_RATE as usize * 900) / 1000;
/// Minimum speech audio required before running a decode pass (320 ms).
const MIN_DECODE_SAMPLES: usize = (WHISPER_SAMPLE_RATE as usize * 320) / 1000;
/// Maximum active sliding window before committing completed prefix segments (~22 seconds).
const MAX_WINDOW_SAMPLES: usize = WHISPER_SAMPLE_RATE as usize * 22;

pub struct TranscriberInitConfig {
    pub runtime_dir: PathBuf,
    pub initial_model_path: PathBuf,
    pub initial_model_name: String,
    pub use_gpu: bool,
    pub language: String,
    pub cpu_threads: i32,
    pub initial_prompt: String,
}

pub fn spawn_transcriber_worker(
    init: TranscriberInitConfig,
    audio: Arc<SharedAudioBuffer>,
    repaint_wakeup: impl Fn() + Send + 'static,
) -> (Sender<TranscriberCommand>, Receiver<TranscriberEvent>) {
    let TranscriberInitConfig {
        runtime_dir,
        initial_model_path,
        initial_model_name,
        mut use_gpu,
        mut language,
        mut cpu_threads,
        mut initial_prompt,
    } = init;
    let (cmd_tx, cmd_rx) = mpsc::channel::<TranscriberCommand>();
    let (evt_tx, evt_rx) = mpsc::channel::<TranscriberEvent>();

    thread::Builder::new()
        .name("whisper-cuda-worker".to_string())
        .spawn(move || {
            let emit = |evt: TranscriberEvent| {
                let _ = evt_tx.send(evt);
                repaint_wakeup();
            };

            emit(TranscriberEvent::ModelLoading {
                model_name: initial_model_name.clone(),
            });

            let lib = match WhisperLib::load(&runtime_dir) {
                Ok(l) => l,
                Err(e) => {
                    emit(TranscriberEvent::ModelError { error: e });
                    return;
                }
            };
            let whisper_version = lib.version();
            let gpu_device = lib.gpu_device_description().map(str::to_string);
            let _sys_info = lib.system_info();

            let mut active_model: Option<LoadedWhisperModel<'_>> =
                match LoadedWhisperModel::load(&lib, &initial_model_path, use_gpu) {
                    Ok(m) => {
                        emit(TranscriberEvent::ModelReady {
                            model_name: initial_model_name,
                            using_gpu: m.using_gpu,
                            is_multilingual: m.is_multilingual,
                            whisper_version: whisper_version.clone(),
                            gpu_device: gpu_device.clone(),
                        });
                        Some(m)
                    }
                    Err(e) => {
                        emit(TranscriberEvent::ModelError { error: e });
                        None
                    }
                };

            let mut last_decoded_len: usize = 0;
            let mut had_speech_in_chunk = false;
            let mut last_decode_at = Instant::now();

            loop {
                // Drain pending commands with a short poll interval when recording, or longer sleep when idle.
                let timeout = if audio.is_recording() {
                    Duration::from_millis(80)
                } else {
                    Duration::from_millis(120)
                };

                match cmd_rx.recv_timeout(timeout) {
                    Ok(TranscriberCommand::Shutdown) => break,
                    Ok(TranscriberCommand::ResetSession) => {
                        audio.clear_samples();
                        last_decoded_len = 0;
                        had_speech_in_chunk = false;
                        emit(TranscriberEvent::TranscriptUpdate {
                            committed_delta: None,
                            provisional: String::new(),
                            latency_ms: 0,
                        });
                        continue;
                    }
                    Ok(TranscriberCommand::UpdateOptions {
                        language: lang,
                        cpu_threads: threads,
                        initial_prompt: prompt,
                    }) => {
                        language = lang;
                        cpu_threads = threads;
                        initial_prompt = prompt;
                        continue;
                    }
                    Ok(TranscriberCommand::LoadModel {
                        model_path,
                        model_name,
                        use_gpu: gpu,
                    }) => {
                        use_gpu = gpu;
                        // Drop old model FIRST so VRAM on the 4 GB T1200 is freed before allocating the new one!
                        active_model = None;
                        emit(TranscriberEvent::ModelLoading {
                            model_name: model_name.clone(),
                        });
                        match LoadedWhisperModel::load(&lib, &model_path, use_gpu) {
                            Ok(m) => {
                                emit(TranscriberEvent::ModelReady {
                                    model_name,
                                    using_gpu: m.using_gpu,
                                    is_multilingual: m.is_multilingual,
                                    whisper_version: whisper_version.clone(),
                                    gpu_device: gpu_device.clone(),
                                });
                                active_model = Some(m);
                            }
                            Err(e) => {
                                emit(TranscriberEvent::ModelError { error: e });
                            }
                        }
                        last_decoded_len = 0;
                        had_speech_in_chunk = false;
                        continue;
                    }
                    Ok(TranscriberCommand::FlushFinal { reply }) => {
                        if let Some(ref mut model) = active_model {
                            let snapshot = audio.snapshot_samples();
                            if snapshot.len() >= MIN_DECODE_SAMPLES
                                && has_speech_energy(&snapshot, SPEECH_RMS_THRESHOLD)
                            {
                                let t0 = Instant::now();
                                if let Ok(segs) = model.transcribe(
                                    &snapshot,
                                    Some(&language),
                                    cpu_threads,
                                    non_empty(&initial_prompt),
                                ) {
                                    let text = clean_segments_text(&segs);
                                    let latency_ms = t0.elapsed().as_millis() as u32;
                                    if !text.is_empty() {
                                        emit(TranscriberEvent::TranscriptUpdate {
                                            committed_delta: Some(text),
                                            provisional: String::new(),
                                            latency_ms,
                                        });
                                    } else {
                                        emit(TranscriberEvent::TranscriptUpdate {
                                            committed_delta: None,
                                            provisional: String::new(),
                                            latency_ms,
                                        });
                                    }
                                }
                            } else {
                                emit(TranscriberEvent::TranscriptUpdate {
                                    committed_delta: None,
                                    provisional: String::new(),
                                    latency_ms: 0,
                                });
                            }
                        }
                        audio.clear_samples();
                        last_decoded_len = 0;
                        had_speech_in_chunk = false;
                        let _ = reply.send(());
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }

                if !audio.is_recording() {
                    continue;
                }

                // Throttle live streaming GPU passes to every ~420 ms so typing/UI stays buttery smooth.
                if last_decode_at.elapsed() < Duration::from_millis(420) {
                    continue;
                }

                let Some(ref mut model) = active_model else {
                    continue;
                };

                let snapshot = audio.snapshot_samples();
                if snapshot.len() < MIN_DECODE_SAMPLES {
                    continue;
                }

                // If no new samples arrived since last pass, skip redundant work.
                if snapshot.len() == last_decoded_len {
                    continue;
                }

                // Check whether the active window actually contains human speech energy.
                if !had_speech_in_chunk {
                    if has_speech_energy(&snapshot, SPEECH_RMS_THRESHOLD) {
                        had_speech_in_chunk = true;
                    } else {
                        // Trim pure ambient silence older than 400 ms so latency stays instant when speech starts.
                        let keep_preroll = (WHISPER_SAMPLE_RATE as usize * 350) / 1000;
                        if snapshot.len() > keep_preroll * 2 {
                            audio.drain_front(snapshot.len() - keep_preroll);
                            last_decoded_len = keep_preroll;
                        }
                        continue;
                    }
                }

                // Detect if user paused speaking at the end of the active utterance (>= 900 ms silence).
                let trailing_silence = snapshot.len() > SILENCE_COMMIT_SAMPLES + MIN_DECODE_SAMPLES
                    && !has_speech_energy(
                        &snapshot[snapshot.len() - SILENCE_COMMIT_SAMPLES..],
                        SPEECH_RMS_THRESHOLD * 0.85,
                    );

                last_decode_at = Instant::now();
                let t0 = Instant::now();
                let segs = match model.transcribe(
                    &snapshot,
                    Some(&language),
                    cpu_threads,
                    non_empty(&initial_prompt),
                ) {
                    Ok(s) => s,
                    Err(_) => continue,
                };
                let latency_ms = t0.elapsed().as_millis() as u32;
                last_decoded_len = snapshot.len();

                if trailing_silence {
                    // User finished a phrase/sentence: commit cleanly and reset active audio chunk!
                    let committed = clean_segments_text(&segs);
                    audio.drain_front(snapshot.len().saturating_sub(2400)); // keep tiny 150ms overlap
                    last_decoded_len = 0;
                    had_speech_in_chunk = false;

                    emit(TranscriberEvent::TranscriptUpdate {
                        committed_delta: if committed.is_empty() {
                            None
                        } else {
                            Some(committed)
                        },
                        provisional: String::new(),
                        latency_ms,
                    });
                } else if snapshot.len() >= MAX_WINDOW_SAMPLES && segs.len() >= 2 {
                    // User has been speaking non-stop for >22s: commit all completed segments except the last one
                    // and slide the audio buffer forward by the second-to-last segment's timestamp (`t1_cs`).
                    let split_idx = segs.len() - 1;
                    let prefix_text = clean_segments_text(&segs[..split_idx]);
                    let tail_text = clean_segments_text(&segs[split_idx..]);
                    let cut_cs = segs[split_idx - 1].t1_cs.max(0) as usize;
                    let cut_samples = (cut_cs * WHISPER_SAMPLE_RATE as usize) / 100;

                    if cut_samples > MIN_DECODE_SAMPLES && cut_samples < snapshot.len() {
                        audio.drain_front(cut_samples);
                        last_decoded_len = 0;
                        emit(TranscriberEvent::TranscriptUpdate {
                            committed_delta: if prefix_text.is_empty() {
                                None
                            } else {
                                Some(prefix_text)
                            },
                            provisional: tail_text,
                            latency_ms,
                        });
                    } else {
                        emit(TranscriberEvent::TranscriptUpdate {
                            committed_delta: None,
                            provisional: clean_segments_text(&segs),
                            latency_ms,
                        });
                    }
                } else {
                    // Mid-utterance live streaming update!
                    let live_text = clean_segments_text(&segs);
                    emit(TranscriberEvent::TranscriptUpdate {
                        committed_delta: None,
                        provisional: live_text,
                        latency_ms,
                    });
                }
            }
        })
        .expect("spawn whisper worker thread");

    (cmd_tx, evt_rx)
}

fn non_empty(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

/// Checks whether any 50 ms frame in `samples` exceeds the RMS speech threshold.
pub fn has_speech_energy(samples: &[f32], threshold: f32) -> bool {
    let frame_len = (WHISPER_SAMPLE_RATE as usize * 50) / 1000; // 800 samples = 50 ms
    if samples.len() < frame_len {
        let sum_sq: f32 = samples.iter().map(|s| s * s).sum();
        let rms = (sum_sq / samples.len().max(1) as f32).sqrt();
        return rms >= threshold;
    }
    let thresh_sq = threshold * threshold;
    let mut active_frames = 0usize;
    for chunk in samples.chunks(frame_len) {
        if chunk.len() < frame_len / 2 {
            break;
        }
        let mean_sq = chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32;
        if mean_sq >= thresh_sq {
            active_frames += 1;
            if active_frames >= 2 {
                return true;
            }
        }
    }
    false
}

/// Filters Whisper non-speech hallucinations (`[BLANK_AUDIO]`, `(music)`, high `no_speech_prob`)
/// and joins decoded segments with clean spacing.
pub fn clean_segments_text(segments: &[DecodedSegment]) -> String {
    let mut out = String::new();
    for seg in segments {
        if seg.no_speech_prob > 0.72 {
            continue;
        }
        let trimmed = seg.text.trim();
        if trimmed.is_empty() || is_non_speech_artifact(trimmed) {
            continue;
        }
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

pub fn is_non_speech_artifact(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    // Bracketed / parenthesized stage directions emitted by Whisper on background noise
    if (t.starts_with('[') && t.ends_with(']'))
        || (t.starts_with('(') && t.ends_with(')'))
        || (t.starts_with('*') && t.ends_with('*'))
        || (t.starts_with('♪') || t.ends_with('♪'))
    {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "you" | "thank you." | "thanks for watching!" | "subtitles by the amara.org community"
    ) && t.len() <= 10
}

/// Combines committed dictation text with live provisional text using natural spacing.
pub fn merge_committed_and_provisional(committed: &str, provisional: &str) -> String {
    let c = committed.trim_end();
    let p = provisional.trim();
    if c.is_empty() {
        p.to_string()
    } else if p.is_empty() {
        committed.to_string()
    } else {
        format!("{c} {p}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_whisper_blank_audio_and_noise_artifacts() {
        let segs = vec![
            DecodedSegment {
                text: " [BLANK_AUDIO] ".to_string(),
                t1_cs: 100,
                no_speech_prob: 0.1,
            },
            DecodedSegment {
                text: " Hello world, let's build a dictation app.".to_string(),
                t1_cs: 320,
                no_speech_prob: 0.05,
            },
            DecodedSegment {
                text: "(keyboard clicking)".to_string(),
                t1_cs: 400,
                no_speech_prob: 0.2,
            },
            DecodedSegment {
                text: "Hallucinated silence".to_string(),
                t1_cs: 500,
                no_speech_prob: 0.88,
            },
        ];
        assert_eq!(
            clean_segments_text(&segs),
            "Hello world, let's build a dictation app."
        );
    }

    #[test]
    fn speech_energy_gate_rejects_silence_and_accepts_voice() {
        let silence = vec![0.0005_f32; 4_000];
        assert!(!has_speech_energy(&silence, SPEECH_RMS_THRESHOLD));

        let voice = vec![0.04_f32; 4_000];
        assert!(has_speech_energy(&voice, SPEECH_RMS_THRESHOLD));
    }

    #[test]
    fn merges_committed_and_provisional_cleanly() {
        assert_eq!(
            merge_committed_and_provisional("First sentence.", "second phrase"),
            "First sentence. second phrase"
        );
        assert_eq!(
            merge_committed_and_provisional("", "speaking live"),
            "speaking live"
        );
        assert_eq!(merge_committed_and_provisional("Done.", ""), "Done.");
    }
}
