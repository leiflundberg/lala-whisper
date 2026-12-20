//! Foreground `eframe` / `egui` floating dictation popup window + Models & Settings drawer.

use crate::audio::{MicCapture, SharedAudioBuffer};
use crate::config::{models_dir, runtime_dir, AppConfig, SecondHotkeyAction};
use crate::models::{discover_models, spawn_model_download, AvailableModel, DownloadEvent};
use crate::transcriber::{
    merge_committed_and_provisional, spawn_transcriber_worker, TranscriberCommand,
    TranscriberEvent, TranscriberInitConfig,
};
use crate::tray::{AppTray, TrayAction};
use crate::win32;

use arboard::Clipboard;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Key, Layout, Margin, RichText, Stroke,
    TextEdit, Vec2, ViewportCommand, WindowLevel,
};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
enum EngineStatus {
    Loading(String),
    Ready {
        model_name: String,
        using_gpu: bool,
        is_multilingual: bool,
        whisper_version: String,
        gpu_device: Option<String>,
    },
    Error(String),
}

#[derive(Debug, Clone)]
struct ActiveDownload {
    filename: String,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
}

pub struct LalaWhisperApp {
    config: AppConfig,
    audio: Arc<SharedAudioBuffer>,
    _mic: Option<MicCapture>,
    mic_status: Result<String, String>,

    transcriber_tx: Sender<TranscriberCommand>,
    transcriber_rx: Receiver<TranscriberEvent>,
    hotkey_rx: Receiver<()>,
    external_show_rx: Receiver<()>,

    download_tx: Sender<DownloadEvent>,
    download_rx: Receiver<DownloadEvent>,
    active_download: Option<ActiveDownload>,
    available_models: Vec<AvailableModel>,

    tray: Option<AppTray>,
    startup_enabled: bool,

    engine_status: EngineStatus,
    window_visible: bool,
    allow_process_quit: bool,
    show_settings_drawer: bool,
    previous_foreground_hwnd: isize,
    needs_win32_focus_bump: u8,

    committed_text: String,
    provisional_text: String,
    last_latency_ms: u32,
    session_started_at: Option<Instant>,
    toast_message: Option<(String, Instant)>,
    clipboard: Option<Clipboard>,
}

impl LalaWhisperApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        start_hidden: bool,
        external_show_rx: Receiver<()>,
    ) -> Self {
        configure_dark_theme(&cc.egui_ctx);
        win32::register_current_thread_app_hwnd();

        let config = AppConfig::load();
        let startup_enabled = win32::is_registered_in_startup();
        let ctx_for_tray = cc.egui_ctx.clone();
        let tray = match AppTray::new(startup_enabled, move || {
            ctx_for_tray.request_repaint();
        }) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("Tray warning: {e}");
                None
            }
        };

        let audio = Arc::new(SharedAudioBuffer::new());
        let (mic, mic_status) = match MicCapture::start_default(Arc::clone(&audio)) {
            Ok(m) => {
                let name = m.device_name.clone();
                (Some(m), Ok(name))
            }
            Err(e) => (None, Err(e)),
        };

        let m_dir = models_dir();
        let r_dir = runtime_dir();
        let available_models = discover_models(&m_dir);
        let initial_model_path = m_dir.join(&config.active_model);

        let ctx_for_worker = cc.egui_ctx.clone();
        let (transcriber_tx, transcriber_rx) = spawn_transcriber_worker(
            TranscriberInitConfig {
                runtime_dir: r_dir,
                initial_model_path,
                initial_model_name: config.active_model.clone(),
                use_gpu: config.use_gpu,
                language: config.language.clone(),
                cpu_threads: config.cpu_threads,
                initial_prompt: config.initial_prompt.clone(),
            },
            Arc::clone(&audio),
            move || {
                ctx_for_worker.request_repaint();
            },
        );

        let (hotkey_tx, hotkey_rx) = mpsc::channel::<()>();
        let ctx_for_hotkey = cc.egui_ctx.clone();
        win32::spawn_right_ctrl_space_hook(hotkey_tx, move || {
            ctx_for_hotkey.request_repaint();
        });

        let (download_tx, download_rx) = mpsc::channel::<DownloadEvent>();

        let mut app = Self {
            config,
            audio,
            _mic: mic,
            mic_status,
            transcriber_tx,
            transcriber_rx,
            hotkey_rx,
            external_show_rx,
            download_tx,
            download_rx,
            active_download: None,
            available_models,
            tray,
            startup_enabled,
            engine_status: EngineStatus::Loading("Loading Whisper into VRAM...".to_string()),
            window_visible: !start_hidden,
            allow_process_quit: false,
            show_settings_drawer: false,
            previous_foreground_hwnd: 0,
            needs_win32_focus_bump: if start_hidden { 0 } else { 3 },
            committed_text: String::new(),
            provisional_text: String::new(),
            last_latency_ms: 0,
            session_started_at: None,
            toast_message: None,
            clipboard: Clipboard::new().ok(),
        };

        if start_hidden {
            win32::hide_app_window_win32();
        } else {
            app.begin_recording_session();
        }

        app
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast_message = Some((msg.into(), Instant::now()));
    }

    fn full_transcript(&self) -> String {
        merge_committed_and_provisional(&self.committed_text, &self.provisional_text)
    }

    fn begin_recording_session(&mut self) {
        if self.config.clear_on_open {
            self.committed_text.clear();
            self.provisional_text.clear();
        }
        let _ = self.transcriber_tx.send(TranscriberCommand::ResetSession);
        self.audio.set_recording(true);
        self.session_started_at = Some(Instant::now());
    }

    fn show_popup(&mut self, ctx: &egui::Context, open_settings: bool) {
        if let Some(saved) = win32::take_saved_foreground_hwnd() {
            self.previous_foreground_hwnd = saved;
        } else {
            let cur_fg = win32::current_foreground_hwnd();
            self.previous_foreground_hwnd = cur_fg;
        }
        self.window_visible = true;
        if open_settings {
            self.show_settings_drawer = true;
            self.resize_for_drawer(ctx);
        }
        self.begin_recording_session();

        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.needs_win32_focus_bump = 4;
        win32::bring_app_window_to_foreground();
    }

    fn hide_popup(&mut self, _ctx: &egui::Context, restore_prev_window: bool) {
        self.audio.set_recording(false);
        self.window_visible = false;
        self.needs_win32_focus_bump = 0;
        self.session_started_at = None;
        // Hide via Win32 `SW_HIDE` directly without sending `ViewportCommand::Visible(false)`
        // (which causes `egui-winit` 0.31 to suspend `App::update()` permanently).
        win32::hide_app_window_win32();

        if restore_prev_window && self.previous_foreground_hwnd != 0 {
            win32::restore_foreground_hwnd(self.previous_foreground_hwnd);
        }
    }

    fn copy_text_to_clipboard(&mut self, flush_audio_first: bool) -> bool {
        if flush_audio_first && self.audio.is_recording() {
            self.audio.set_recording(false);
            let snap = self.audio.snapshot_samples();
            let has_speech =
                snap.len() >= 5120 && crate::transcriber::has_speech_energy(&snap, 0.0055);
            let is_ready = matches!(self.engine_status, EngineStatus::Ready { .. });
            if has_speech && is_ready {
                let (tx, rx) = mpsc::channel();
                if self
                    .transcriber_tx
                    .send(TranscriberCommand::FlushFinal { reply: tx })
                    .is_ok()
                {
                    let _ = rx.recv_timeout(Duration::from_millis(800));
                    self.drain_transcriber_events();
                }
            } else {
                self.audio.clear_samples();
            }
        }

        let text = self.full_transcript();
        let trimmed = text.trim();
        if trimmed.is_empty() {
            self.set_toast("Nothing to copy yet");
            return false;
        }

        if self.clipboard.is_none() {
            self.clipboard = Clipboard::new().ok();
        }
        if let Some(ref mut cb) = self.clipboard {
            if cb.set_text(trimmed.to_string()).is_ok() {
                self.committed_text = trimmed.to_string();
                self.provisional_text.clear();
                self.set_toast("Copied to clipboard!");
                return true;
            }
        }
        self.set_toast("Failed to access Windows clipboard");
        false
    }

    fn copy_and_close(&mut self, ctx: &egui::Context) {
        let _ = self.copy_text_to_clipboard(true);
        self.hide_popup(ctx, true);
    }

    fn handle_hotkey_trigger(&mut self, ctx: &egui::Context) {
        if !self.window_visible {
            self.show_popup(ctx, false);
        } else {
            match self.config.second_hotkey_action {
                SecondHotkeyAction::CopyAndClose => {
                    self.copy_and_close(ctx);
                }
                SecondHotkeyAction::TogglePause => {
                    let next = !self.audio.is_recording();
                    self.audio.set_recording(next);
                    if !next && !self.provisional_text.is_empty() {
                        self.committed_text = self.full_transcript();
                        self.provisional_text.clear();
                    }
                }
                SecondHotkeyAction::HideWindow => {
                    self.hide_popup(ctx, true);
                }
            }
        }
    }

    fn drain_transcriber_events(&mut self) {
        while let Ok(evt) = self.transcriber_rx.try_recv() {
            match evt {
                TranscriberEvent::ModelLoading { model_name } => {
                    self.engine_status = EngineStatus::Loading(model_name);
                }
                TranscriberEvent::ModelReady {
                    model_name,
                    using_gpu,
                    is_multilingual,
                    whisper_version,
                    gpu_device,
                } => {
                    self.engine_status = EngineStatus::Ready {
                        model_name,
                        using_gpu,
                        is_multilingual,
                        whisper_version,
                        gpu_device,
                    };
                }
                TranscriberEvent::ModelError { error } => {
                    self.engine_status = EngineStatus::Error(error);
                }
                TranscriberEvent::TranscriptUpdate {
                    committed_delta,
                    provisional,
                    latency_ms,
                } => {
                    if let Some(delta) = committed_delta {
                        self.committed_text =
                            merge_committed_and_provisional(&self.committed_text, &delta);
                    }
                    self.provisional_text = provisional;
                    if latency_ms > 0 {
                        self.last_latency_ms = latency_ms;
                    }
                }
            }
        }
    }

    fn drain_download_events(&mut self) {
        while let Ok(evt) = self.download_rx.try_recv() {
            match evt {
                DownloadEvent::Progress {
                    filename,
                    downloaded_bytes,
                    total_bytes,
                } => {
                    self.active_download = Some(ActiveDownload {
                        filename,
                        downloaded_bytes,
                        total_bytes,
                    });
                }
                DownloadEvent::Finished { filename, path } => {
                    self.active_download = None;
                    self.available_models = discover_models(&models_dir());
                    self.set_toast(format!("Downloaded {filename} — loading into VRAM..."));
                    self.switch_to_model(filename, path);
                }
                DownloadEvent::Failed { filename, error } => {
                    self.active_download = None;
                    self.set_toast(format!("Download failed ({filename}): {error}"));
                }
            }
        }
    }

    fn switch_to_model(&mut self, filename: String, path: std::path::PathBuf) {
        self.config.active_model = filename.clone();
        let _ = self.config.save();
        let _ = self.transcriber_tx.send(TranscriberCommand::LoadModel {
            model_path: path,
            model_name: filename,
            use_gpu: self.config.use_gpu,
        });
    }

    fn toggle_startup_registration(&mut self) {
        let target = !self.startup_enabled;
        match win32::set_registered_in_startup(target) {
            Ok(()) => {
                self.startup_enabled = target;
                if let Some(ref tray) = self.tray {
                    tray.set_startup_checked(target);
                }
                self.set_toast(if target {
                    "Enabled Launch on Windows Startup"
                } else {
                    "Removed from Windows Startup"
                });
            }
            Err(e) => {
                self.set_toast(format!("Startup registry error: {e}"));
            }
        }
    }

    fn resize_for_drawer(&self, ctx: &egui::Context) {
        let target_h = if self.show_settings_drawer {
            540.0
        } else {
            310.0
        };
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(620.0, target_h)));
    }
}

impl eframe::App for LalaWhisperApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        win32::register_current_thread_app_hwnd();

        // Intercept window `X` close button: hide to system tray instead of killing the VRAM daemon!
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_process_quit {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_popup(ctx, false);
        }

        // Process global `Right Ctrl + Space` hotkey triggers
        while self.hotkey_rx.try_recv().is_ok() {
            self.handle_hotkey_trigger(ctx);
        }

        // Process cross-instance wakeup (if user launched `lala-whisper.exe` again)
        while self.external_show_rx.try_recv().is_ok() {
            self.show_popup(ctx, false);
        }

        // Process system tray clicks & menu items
        let tray_action = self.tray.as_ref().and_then(AppTray::poll_action);
        if let Some(action) = tray_action {
            match action {
                TrayAction::TogglePopup => {
                    if self.window_visible {
                        self.hide_popup(ctx, false);
                    } else {
                        self.show_popup(ctx, false);
                    }
                }
                TrayAction::OpenSettings => {
                    self.show_popup(ctx, true);
                }
                TrayAction::ToggleStartup => {
                    self.startup_enabled = win32::is_registered_in_startup();
                    if let Some(ref tray) = self.tray {
                        tray.set_startup_checked(self.startup_enabled);
                    }
                }
                TrayAction::Quit => {
                    self.allow_process_quit = true;
                    self.audio.set_recording(false);
                    let _ = self.transcriber_tx.send(TranscriberCommand::Shutdown);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }

        self.drain_transcriber_events();
        self.drain_download_events();

        if !self.window_visible {
            win32::hide_app_window_win32();
            return;
        }

        if self.needs_win32_focus_bump > 0 {
            self.needs_win32_focus_bump -= 1;
            win32::bring_app_window_to_foreground();
        }

        // Keyboard shortcuts inside popup:
        // - `Esc`: hide popup to tray
        // - `Ctrl + Enter`: copy & close (while plain `Enter` inserts newline if typing in editor,
        //   or copies & closes when editor isn't capturing plain Enter!)
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.hide_popup(ctx, true);
            return;
        }
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Enter)) {
            self.copy_and_close(ctx);
            return;
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(Color32::from_rgb(16, 19, 26))
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| {
                self.render_header(ui, ctx);
                ui.add_space(8.0);
                self.render_transcript_editor(ui);
                ui.add_space(10.0);
                self.render_action_bar(ui, ctx);

                if self.show_settings_drawer {
                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    self.render_settings_drawer(ui);
                }
            });

        // Smooth 30 FPS repaint while recording so the live mic meter & timer animate fluidly.
        if self.audio.is_recording() || self.active_download.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

impl LalaWhisperApp {
    fn render_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            let is_rec = self.audio.is_recording();
            let (dot_color, status_label) = if is_rec {
                (Color32::from_rgb(46, 229, 173), "LIVE")
            } else {
                (Color32::from_rgb(245, 176, 65), "PAUSED")
            };

            ui.colored_label(dot_color, RichText::new("●").size(16.0));
            ui.label(
                RichText::new(status_label)
                    .strong()
                    .color(dot_color)
                    .size(13.5),
            );

            // Live microphone level bar
            let level = self.audio.level();
            let desired = Vec2::new(86.0, 10.0);
            let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
            ui.painter()
                .rect_filled(rect, CornerRadius::same(5), Color32::from_rgb(32, 38, 52));
            let fill_w = (rect.width() * level).max(if is_rec { 3.0 } else { 0.0 });
            let fill_rect = egui::Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
            ui.painter()
                .rect_filled(fill_rect, CornerRadius::same(5), dot_color);

            if let Some(started) = self.session_started_at {
                let secs = started.elapsed().as_secs();
                ui.label(
                    RichText::new(format!("{:02}:{:02}", secs / 60, secs % 60))
                        .monospace()
                        .size(12.0)
                        .color(Color32::from_rgb(148, 163, 184)),
                );
            }

            // Engine & GPU badge
            match &self.engine_status {
                EngineStatus::Loading(name) => {
                    ui.spinner();
                    ui.label(
                        RichText::new(format!("Loading {name}..."))
                            .size(12.0)
                            .color(Color32::from_rgb(250, 204, 21)),
                    );
                }
                EngineStatus::Ready {
                    model_name,
                    using_gpu,
                    is_multilingual,
                    whisper_version,
                    gpu_device,
                } => {
                    let short_model = model_name
                        .trim_start_matches("ggml-")
                        .trim_end_matches(".bin");
                    let accel = if *using_gpu { "CUDA GPU" } else { "CPU" };
                    let badge_text = if self.last_latency_ms > 0 {
                        format!("{accel} • {short_model} • {}ms", self.last_latency_ms)
                    } else {
                        format!("{accel} • {short_model}")
                    };
                    let badge_color = if *using_gpu {
                        Color32::from_rgb(56, 189, 248)
                    } else {
                        Color32::from_rgb(251, 146, 60)
                    };
                    let hover_info = format!(
                        "whisper.cpp {} | {} | {}",
                        whisper_version,
                        gpu_device.as_deref().unwrap_or("CPU fallback"),
                        if *is_multilingual {
                            "Multilingual model"
                        } else {
                            "English-only model"
                        }
                    );
                    ui.label(RichText::new(badge_text).size(12.0).color(badge_color))
                        .on_hover_text(hover_info);
                }
                EngineStatus::Error(err) => {
                    ui.label(
                        RichText::new(format!("Engine Error: {err}"))
                            .size(12.0)
                            .color(Color32::from_rgb(248, 113, 113)),
                    );
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let drawer_label = if self.show_settings_drawer {
                    "▲ Hide Settings"
                } else {
                    "⚙ Models & Settings"
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(drawer_label).size(12.0))
                            .fill(Color32::from_rgb(30, 37, 52)),
                    )
                    .clicked()
                {
                    self.show_settings_drawer = !self.show_settings_drawer;
                    self.resize_for_drawer(ctx);
                }
            });
        });

        if let Err(ref mic_err) = self.mic_status {
            ui.colored_label(
                Color32::from_rgb(248, 113, 113),
                format!("Microphone error: {mic_err}"),
            );
        }
    }

    fn render_transcript_editor(&mut self, ui: &mut egui::Ui) {
        let editor_height = 175.0;

        egui::Frame::NONE
            .fill(Color32::from_rgb(23, 28, 38))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(45, 55, 72)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(editor_height)
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        if self.provisional_text.is_empty() {
                            let te = TextEdit::multiline(&mut self.committed_text)
                                .desired_width(f32::INFINITY)
                                .desired_rows(6)
                                .frame(false)
                                .font(FontId::new(15.5, FontFamily::Proportional))
                                .text_color(Color32::from_rgb(241, 245, 249))
                                .hint_text(
                                    "Start speaking... text streams here live on your GPU.\n\
                                     Press Right Ctrl + Space (or Ctrl + Enter) to copy & close.",
                                );
                            ui.add(te);
                        } else {
                            let mut live_combined = self.full_transcript();
                            let resp = ui.add(
                                TextEdit::multiline(&mut live_combined)
                                    .desired_width(f32::INFINITY)
                                    .desired_rows(6)
                                    .frame(false)
                                    .font(FontId::new(15.5, FontFamily::Proportional))
                                    .text_color(Color32::from_rgb(241, 245, 249)),
                            );
                            if resp.changed() {
                                // Preserve immediate user edits without losing a character!
                                self.committed_text = live_combined;
                                self.provisional_text.clear();
                            }
                        }
                    });
            });
    }

    fn render_action_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            let copy_close_btn = egui::Button::new(
                RichText::new("📋 Copy & Close  (Ctrl+Enter)")
                    .strong()
                    .color(Color32::from_rgb(10, 20, 18))
                    .size(13.5),
            )
            .fill(Color32::from_rgb(46, 229, 173))
            .min_size(Vec2::new(195.0, 34.0));

            if ui.add(copy_close_btn).clicked() {
                self.copy_and_close(ctx);
            }

            let copy_btn = egui::Button::new(RichText::new("Copy").size(13.0))
                .fill(Color32::from_rgb(34, 42, 58))
                .min_size(Vec2::new(62.0, 34.0));
            if ui.add(copy_btn).clicked() {
                let _ = self.copy_text_to_clipboard(false);
            }

            let is_rec = self.audio.is_recording();
            let pause_label = if is_rec { "⏸ Pause" } else { "▶ Resume" };
            let pause_btn = egui::Button::new(RichText::new(pause_label).size(13.0))
                .fill(Color32::from_rgb(34, 42, 58))
                .min_size(Vec2::new(82.0, 34.0));
            if ui.add(pause_btn).clicked() {
                let next = !is_rec;
                self.audio.set_recording(next);
                if !next && !self.provisional_text.is_empty() {
                    self.committed_text = self.full_transcript();
                    self.provisional_text.clear();
                }
            }

            let clear_btn = egui::Button::new(RichText::new("Clear").size(13.0))
                .fill(Color32::from_rgb(34, 42, 58))
                .min_size(Vec2::new(58.0, 34.0));
            if ui.add(clear_btn).clicked() {
                self.committed_text.clear();
                self.provisional_text.clear();
                let _ = self.transcriber_tx.send(TranscriberCommand::ResetSession);
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let close_btn = egui::Button::new(RichText::new("Hide (Esc)").size(12.5))
                    .fill(Color32::from_rgb(30, 35, 46))
                    .min_size(Vec2::new(78.0, 34.0));
                if ui.add(close_btn).clicked() {
                    self.hide_popup(ctx, true);
                }

                if let Some((ref msg, when)) = self.toast_message {
                    if when.elapsed() < Duration::from_secs(3) {
                        ui.label(
                            RichText::new(msg)
                                .size(12.0)
                                .color(Color32::from_rgb(46, 229, 173)),
                        );
                    }
                }
            });
        });
    }

    fn render_settings_drawer(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .max_height(205.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Whisper Model (stays loaded in VRAM for 0ms popup):")
                            .strong()
                            .size(12.5),
                    );
                    if ui.small_button("↻ Refresh folder").clicked() {
                        self.available_models = discover_models(&models_dir());
                    }
                });

                if let Some(ref dl) = self.active_download {
                    let mb = dl.downloaded_bytes as f64 / (1024.0 * 1024.0);
                    if let Some(total) = dl.total_bytes {
                        let total_mb = total as f64 / (1024.0 * 1024.0);
                        let frac =
                            (dl.downloaded_bytes as f32 / total.max(1) as f32).clamp(0.0, 1.0);
                        ui.add(egui::ProgressBar::new(frac).text(format!(
                            "Downloading {}: {:.1} / {:.1} MB",
                            dl.filename, mb, total_mb
                        )));
                    } else {
                        ui.label(format!("Downloading {}: {:.1} MB...", dl.filename, mb));
                    }
                }

                ui.add_space(4.0);
                let models_snapshot = self.available_models.clone();
                for m in models_snapshot {
                    let is_active = self.config.active_model.eq_ignore_ascii_case(&m.filename);
                    ui.horizontal(|ui| {
                        let prefix = if is_active { "● " } else { "○ " };
                        let lang_tag = if m.english_only { "EN" } else { "Multi" };
                        let title = format!(
                            "{}[{}] {} (~{} MB VRAM)",
                            prefix, lang_tag, m.label, m.approx_vram_mb
                        );
                        ui.label(RichText::new(title).size(12.5).color(if is_active {
                            Color32::from_rgb(46, 229, 173)
                        } else {
                            Color32::from_rgb(226, 232, 240)
                        }))
                        .on_hover_text(&m.description);

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if is_active {
                                ui.label(
                                    RichText::new("Active in VRAM")
                                        .size(11.5)
                                        .color(Color32::from_rgb(46, 229, 173)),
                                );
                            } else if m.installed {
                                if ui.small_button("Activate").clicked() {
                                    let path = models_dir().join(&m.filename);
                                    self.switch_to_model(m.filename.clone(), path);
                                }
                            } else if let Some(url) = m.download_url {
                                let busy = self.active_download.is_some();
                                if ui
                                    .add_enabled(
                                        !busy,
                                        egui::Button::new(
                                            RichText::new(format!(
                                                "⬇ Download ({} MB)",
                                                m.approx_size_mb
                                            ))
                                            .size(11.5),
                                        ),
                                    )
                                    .clicked()
                                {
                                    spawn_model_download(
                                        url,
                                        models_dir(),
                                        m.filename.clone(),
                                        self.download_tx.clone(),
                                    );
                                }
                            }
                        });
                    });
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                // Language, Hotkey repeat action, and Windows Startup toggle
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Language:").size(12.0));
                    let prev_lang = self.config.language.clone();
                    egui::ComboBox::from_id_salt("lang_combo")
                        .selected_text(&self.config.language)
                        .width(95.0)
                        .show_ui(ui, |ui| {
                            for (code, label) in [
                                ("en", "en (English)"),
                                ("auto", "auto (Detect)"),
                                ("sv", "sv (Swedish)"),
                                ("de", "de (German)"),
                                ("es", "es (Spanish)"),
                                ("fr", "fr (French)"),
                            ] {
                                ui.selectable_value(
                                    &mut self.config.language,
                                    code.to_string(),
                                    label,
                                );
                            }
                        });
                    if self.config.language != prev_lang {
                        let _ = self.config.save();
                        let _ = self.transcriber_tx.send(TranscriberCommand::UpdateOptions {
                            language: self.config.language.clone(),
                            cpu_threads: self.config.cpu_threads,
                            initial_prompt: self.config.initial_prompt.clone(),
                        });
                    }

                    ui.add_space(10.0);
                    ui.label(RichText::new("2nd Right Ctrl+Space:").size(12.0));
                    let prev_act = self.config.second_hotkey_action;
                    egui::ComboBox::from_id_salt("second_hk_combo")
                        .selected_text(match self.config.second_hotkey_action {
                            SecondHotkeyAction::CopyAndClose => "Copy & Close",
                            SecondHotkeyAction::TogglePause => "Pause / Resume",
                            SecondHotkeyAction::HideWindow => "Hide Window",
                        })
                        .width(125.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.config.second_hotkey_action,
                                SecondHotkeyAction::CopyAndClose,
                                "Copy & Close",
                            );
                            ui.selectable_value(
                                &mut self.config.second_hotkey_action,
                                SecondHotkeyAction::TogglePause,
                                "Pause / Resume",
                            );
                            ui.selectable_value(
                                &mut self.config.second_hotkey_action,
                                SecondHotkeyAction::HideWindow,
                                "Hide Window",
                            );
                        });
                    if self.config.second_hotkey_action != prev_act {
                        let _ = self.config.save();
                    }
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let mut startup_chk = self.startup_enabled;
                    if ui
                        .checkbox(&mut startup_chk, "Launch automatically on Windows Startup")
                        .changed()
                    {
                        self.toggle_startup_registration();
                    }

                    if ui
                        .checkbox(&mut self.config.clear_on_open, "Clear text on new popup")
                        .changed()
                    {
                        let _ = self.config.save();
                    }
                });
            });
    }
}

fn configure_dark_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = Color32::from_rgb(16, 19, 26);
    visuals.window_fill = Color32::from_rgb(16, 19, 26);
    visuals.widgets.noninteractive.bg_fill = Color32::from_rgb(24, 29, 40);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(30, 37, 52);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(42, 52, 72);
    visuals.widgets.active.bg_fill = Color32::from_rgb(46, 229, 173);
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(46, 229, 173, 70);
    ctx.set_visuals(visuals);
}
