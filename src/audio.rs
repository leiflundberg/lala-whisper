//! Low-latency Windows WASAPI microphone capture (`cpal`), downmixing to mono,
//! anti-aliased resampling to 16,000 Hz `f32`, and live RMS audio level metering.

use crate::ffi::WHISPER_SAMPLE_RATE;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

/// Shared thread-safe audio capture state accessed by the WASAPI callback, inference thread, and UI.
pub struct SharedAudioBuffer {
    recording: AtomicBool,
    /// Smoothed RMS microphone level in `[0.0, 1.0]` stored as `f32::to_bits`.
    level_bits: AtomicU32,
    samples_16k: Mutex<Vec<f32>>,
}

impl Default for SharedAudioBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedAudioBuffer {
    pub fn new() -> Self {
        Self {
            recording: AtomicBool::new(false),
            level_bits: AtomicU32::new(0.0_f32.to_bits()),
            samples_16k: Mutex::new(Vec::with_capacity(WHISPER_SAMPLE_RATE as usize * 30)),
        }
    }

    pub fn set_recording(&self, active: bool) {
        self.recording.store(active, Ordering::SeqCst);
        if !active {
            self.level_bits.store(0.0_f32.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn is_recording(&self) -> bool {
        self.recording.load(Ordering::SeqCst)
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level_bits.load(Ordering::Relaxed))
    }

    pub fn clear_samples(&self) {
        if let Ok(mut guard) = self.samples_16k.lock() {
            guard.clear();
        }
    }

    pub fn snapshot_samples(&self) -> Vec<f32> {
        self.samples_16k
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Trims `count` samples from the front of the active buffer (used when sliding/committing
    /// completed speech segments during long uninterrupted dictation).
    pub fn drain_front(&self, count: usize) {
        if let Ok(mut guard) = self.samples_16k.lock() {
            let drain_n = count.min(guard.len());
            if drain_n > 0 {
                guard.drain(0..drain_n);
            }
        }
    }

    pub fn push_mono_16k(&self, incoming: &[f32]) {
        if incoming.is_empty() || !self.is_recording() {
            return;
        }

        let sum_sq: f32 = incoming.iter().map(|s| s * s).sum();
        let rms = (sum_sq / incoming.len() as f32).sqrt();
        // Map typical voice RMS (~0.01..0.20) to a responsive 0..1 visual meter.
        let visual = (rms * 7.5).clamp(0.0, 1.0);
        let prev = self.level();
        let smoothed = if visual > prev {
            prev * 0.35 + visual * 0.65
        } else {
            prev * 0.80 + visual * 0.20
        };
        self.level_bits.store(smoothed.to_bits(), Ordering::Relaxed);

        if let Ok(mut guard) = self.samples_16k.lock() {
            guard.extend_from_slice(incoming);
            // Safety cap at 60 seconds so memory stays bounded even if inference stalls.
            let max_samples = WHISPER_SAMPLE_RATE as usize * 60;
            if guard.len() > max_samples {
                let excess = guard.len() - max_samples;
                guard.drain(0..excess);
            }
        }
    }
}

/// Stateful streaming resampler converting arbitrary input sample rate (e.g. 48 kHz / 44.1 kHz)
/// to 16 kHz mono with boxcar anti-aliasing.
pub struct StreamingResampler {
    in_rate: u32,
    out_rate: u32,
    phase: f64,
    prev_sample: f32,
}

impl StreamingResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        Self {
            in_rate: in_rate.max(1),
            out_rate: out_rate.max(1),
            phase: 0.0,
            prev_sample: 0.0,
        }
    }

    pub fn process(&mut self, mono_in: &[f32], out: &mut Vec<f32>) {
        out.clear();
        if mono_in.is_empty() {
            return;
        }
        if self.in_rate == self.out_rate {
            out.extend_from_slice(mono_in);
            self.prev_sample = *mono_in.last().unwrap_or(&0.0);
            return;
        }

        // Exact 3:1 fast path for Windows 11's standard 48,000 Hz WASAPI mix format -> 16,000 Hz
        // with a 3-tap boxcar low-pass filter to prevent aliasing.
        if self.in_rate == 48_000 && self.out_rate == 16_000 {
            let mut idx = self.phase.round() as usize;
            while idx + 2 < mono_in.len() {
                let avg = (mono_in[idx] + mono_in[idx + 1] + mono_in[idx + 2]) / 3.0;
                out.push(avg);
                idx += 3;
            }
            let leftover = mono_in.len().saturating_sub(idx);
            self.phase = if leftover == 0 {
                0.0
            } else {
                (3 - leftover) as f64
            };
            self.prev_sample = *mono_in.last().unwrap_or(&0.0);
            return;
        }

        let step = self.in_rate as f64 / self.out_rate as f64;
        let len = mono_in.len();

        while self.phase < len as f64 {
            let pos = self.phase;
            let i0 = pos.floor() as isize;
            let frac = (pos - pos.floor()) as f32;

            let s0 = if i0 < 0 {
                self.prev_sample
            } else {
                mono_in[i0 as usize]
            };
            let s1 = if (i0 + 1) < 0 {
                self.prev_sample
            } else if (i0 + 1) as usize >= len {
                mono_in[len - 1]
            } else {
                mono_in[(i0 + 1) as usize]
            };

            out.push(s0 + (s1 - s0) * frac);
            self.phase += step;
        }

        self.phase -= len as f64;
        self.prev_sample = mono_in[len - 1];
    }
}

/// Converts interleaved multi-channel audio frames into mono `f32`.
pub fn downmix_to_mono<T>(
    interleaved: &[T],
    channels: usize,
    to_f32: impl Fn(T) -> f32,
    out: &mut Vec<f32>,
) where
    T: Copy,
{
    out.clear();
    let ch = channels.max(1);
    if ch == 1 {
        out.extend(interleaved.iter().copied().map(to_f32));
        return;
    }
    let inv = 1.0 / ch as f32;
    for frame in interleaved.chunks_exact(ch) {
        let mut sum = 0.0_f32;
        for &sample in frame {
            sum += to_f32(sample);
        }
        out.push(sum * inv);
    }
}

/// Owns the active `cpal::Stream` capturing from the default Windows microphone.
pub struct MicCapture {
    _stream: Stream,
    pub device_name: String,
}

impl MicCapture {
    pub fn start_default(shared: Arc<SharedAudioBuffer>) -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "No default microphone input device found in Windows".to_string())?;
        let device_name = device
            .name()
            .unwrap_or_else(|_| "Default Microphone".to_string());

        let supported = device
            .default_input_config()
            .map_err(|e| format!("Failed to query microphone config: {e}"))?;

        let sample_format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let channels = config.channels as usize;
        let in_rate = config.sample_rate.0;

        let err_fn = |err| {
            eprintln!("Microphone stream error: {err}");
        };

        let stream = match sample_format {
            SampleFormat::F32 => {
                let mut mono_buf = Vec::with_capacity(2048);
                let mut resampled = Vec::with_capacity(1024);
                let mut resampler = StreamingResampler::new(in_rate, WHISPER_SAMPLE_RATE);
                device
                    .build_input_stream(
                        &config,
                        move |data: &[f32], _| {
                            if !shared.is_recording() {
                                return;
                            }
                            downmix_to_mono(data, channels, |s| s, &mut mono_buf);
                            resampler.process(&mono_buf, &mut resampled);
                            shared.push_mono_16k(&resampled);
                        },
                        err_fn,
                        None,
                    )
                    .map_err(|e| format!("Failed to open F32 mic stream: {e}"))?
            }
            SampleFormat::I16 => {
                let mut mono_buf = Vec::with_capacity(2048);
                let mut resampled = Vec::with_capacity(1024);
                let mut resampler = StreamingResampler::new(in_rate, WHISPER_SAMPLE_RATE);
                device
                    .build_input_stream(
                        &config,
                        move |data: &[i16], _| {
                            if !shared.is_recording() {
                                return;
                            }
                            downmix_to_mono(
                                data,
                                channels,
                                |s| s as f32 / i16::MAX as f32,
                                &mut mono_buf,
                            );
                            resampler.process(&mono_buf, &mut resampled);
                            shared.push_mono_16k(&resampled);
                        },
                        err_fn,
                        None,
                    )
                    .map_err(|e| format!("Failed to open I16 mic stream: {e}"))?
            }
            SampleFormat::U16 => {
                let mut mono_buf = Vec::with_capacity(2048);
                let mut resampled = Vec::with_capacity(1024);
                let mut resampler = StreamingResampler::new(in_rate, WHISPER_SAMPLE_RATE);
                device
                    .build_input_stream(
                        &config,
                        move |data: &[u16], _| {
                            if !shared.is_recording() {
                                return;
                            }
                            downmix_to_mono(
                                data,
                                channels,
                                |s| (s as f32 - 32768.0) / 32768.0,
                                &mut mono_buf,
                            );
                            resampler.process(&mono_buf, &mut resampled);
                            shared.push_mono_16k(&resampled);
                        },
                        err_fn,
                        None,
                    )
                    .map_err(|e| format!("Failed to open U16 mic stream: {e}"))?
            }
            other => {
                return Err(format!("Unsupported microphone sample format: {other:?}"));
            }
        };

        stream
            .play()
            .map_err(|e| format!("Failed to start microphone stream: {e}"))?;

        Ok(Self {
            _stream: stream,
            device_name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downmix_stereo_to_mono() {
        let stereo = vec![0.5_f32, -0.5, 1.0, 0.0, 0.2, 0.6];
        let mut mono = Vec::new();
        downmix_to_mono(&stereo, 2, |x| x, &mut mono);
        assert_eq!(mono.len(), 3);
        assert!((mono[0] - 0.0).abs() < 1e-6);
        assert!((mono[1] - 0.5).abs() < 1e-6);
        assert!((mono[2] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn resample_48k_to_16k_ratio() {
        let mut resampler = StreamingResampler::new(48_000, 16_000);
        let input = vec![0.25_f32; 4_800]; // 100 ms at 48 kHz
        let mut out = Vec::new();
        resampler.process(&input, &mut out);
        assert_eq!(out.len(), 1_600); // 100 ms at 16 kHz
        assert!((out[0] - 0.25).abs() < 1e-5);
    }

    #[test]
    fn resample_44100_to_16k_ratio() {
        let mut resampler = StreamingResampler::new(44_100, 16_000);
        let input = vec![0.1_f32; 44_100]; // 1.0 s
        let mut out = Vec::new();
        resampler.process(&input, &mut out);
        assert!((out.len() as isize - 16_000).abs() <= 2);
    }
}
