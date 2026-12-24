//! Minimal text-only monochrome (`eframe` / `egui`) dictation popup.
//!
//! Flow:
//! - `Right Ctrl + Space` (hidden): open window and start dictating
//! - `Right Ctrl + Space` (open): copy transcript to clipboard and close (configurable via CLI)
//! - `Esc` (open): immediately close without saving to clipboard
//! - All configuration and model management is handled via `lala-whisper-cli`.

use crate::audio::{MicCapture, SharedAudioBuffer};
use crate::transcriber::{
    merge_committed_and_provisional, spawn_transcriber_worker, TranscriberCommand,
    TranscriberEvent, TranscriberInitConfig,
};
use crate::tray::{AppTray, TrayAction};

use arboard::Clipboard;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Key, Margin, RichText, Stroke, TextEdit,
    ViewportCommand, WindowLevel,
};
use lala_whisper::config::{models_dir, runtime_dir, AppConfig, SecondHotkeyAction};
use lala_whisper::models::short_model_name;
use lala_whisper::win32;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

const BG_WINDOW: Color32 = Color32::from_rgb(13, 13, 13);
const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 236, 236);
const TEXT_MUTED: Color32 = Color32::from_rgb(120, 120, 120);
const ACCENT_WHITE: Color32 = Color32::from_rgb(228, 228, 228);

#[derive(Debug, Clone)]
enum EngineStatus {
    Loading(String),
    Ready,
    Error(String),
}

pub struct LalaWhisperApp {
    config: AppConfig,
    audio: Arc<SharedAudioBuffer>,
    /// Live microphone stream. Only `Some` while actively dictating so Windows does not
    /// report "Microphone in use" while the popup is hidden in the background.
    mic: Option<MicCapture>,
    mic_error: Option<String>,

    transcriber_tx: Sender<TranscriberCommand>,
    transcriber_rx: Receiver<TranscriberEvent>,
    hotkey_rx: Receiver<()>,
    external_show_rx: Receiver<()>,

    tray: Option<AppTray>,
    startup_enabled: bool,

    engine_status: EngineStatus,
    window_visible: bool,
    allow_process_quit: bool,
    previous_foreground_hwnd: isize,
    needs_win32_focus_bump: u8,

    committed_text: String,
    provisional_text: String,
    clipboard: Option<Clipboard>,
}

impl LalaWhisperApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        start_hidden: bool,
        external_show_rx: Receiver<()>,
    ) -> Self {
        configure_monochrome_theme(&cc.egui_ctx);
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

        let m_dir = models_dir();
        let r_dir = runtime_dir();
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

        let mut app = Self {
            config,
            audio,
            mic: None,
            mic_error: None,
            transcriber_tx,
            transcriber_rx,
            hotkey_rx,
            external_show_rx,
            tray,
            startup_enabled,
            engine_status: EngineStatus::Loading(String::new()),
            window_visible: !start_hidden,
            allow_process_quit: false,
            previous_foreground_hwnd: 0,
            needs_win32_focus_bump: if start_hidden { 0 } else { 3 },
            committed_text: String::new(),
            provisional_text: String::new(),
            clipboard: Clipboard::new().ok(),
        };

        if start_hidden {
            win32::hide_app_window_win32();
        } else {
            app.begin_recording_session();
        }

        app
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
        self.open_mic();
    }

    /// Opens the default microphone stream on demand (re-resolving the default device each time).
    fn open_mic(&mut self) {
        if self.mic.is_some() {
            return;
        }
        match MicCapture::start_default(Arc::clone(&self.audio)) {
            Ok(m) => {
                self.mic = Some(m);
                self.mic_error = None;
            }
            Err(e) => {
                self.mic_error = Some(e);
            }
        }
    }

    /// Drops the microphone stream, fully releasing the capture device.
    fn close_mic(&mut self) {
        self.mic = None;
    }

    fn show_popup(&mut self, ctx: &egui::Context) {
        if let Some(saved) = win32::take_saved_foreground_hwnd() {
            self.previous_foreground_hwnd = saved;
        } else {
            let cur_fg = win32::current_foreground_hwnd();
            self.previous_foreground_hwnd = cur_fg;
        }
        self.window_visible = true;
        self.begin_recording_session();

        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::WindowLevel(WindowLevel::AlwaysOnTop));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        self.needs_win32_focus_bump = 4;
        win32::bring_app_window_to_foreground();
    }

    fn hide_popup(&mut self, _ctx: &egui::Context, restore_prev_window: bool) {
        self.audio.set_recording(false);
        self.close_mic();
        self.audio.clear_samples();
        self.window_visible = false;
        self.needs_win32_focus_bump = 0;
        win32::hide_app_window_win32();

        if restore_prev_window && self.previous_foreground_hwnd != 0 {
            win32::restore_foreground_hwnd(self.previous_foreground_hwnd);
        }
    }

    fn copy_text_to_clipboard(&mut self, flush_audio_first: bool) {
        if flush_audio_first && self.audio.is_recording() {
            self.audio.set_recording(false);
            let snap = self.audio.snapshot_samples();
            let has_speech =
                snap.len() >= 5120 && crate::transcriber::has_speech_energy(&snap, 0.0055);
            let is_ready = matches!(self.engine_status, EngineStatus::Ready);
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
            return;
        }

        if self.clipboard.is_none() {
            self.clipboard = Clipboard::new().ok();
        }
        if let Some(ref mut cb) = self.clipboard {
            if cb.set_text(trimmed.to_string()).is_ok() {
                self.committed_text = trimmed.to_string();
                self.provisional_text.clear();
            }
        }
    }

    fn copy_and_close(&mut self, ctx: &egui::Context) {
        self.copy_text_to_clipboard(true);
        self.hide_popup(ctx, true);
    }

    fn handle_hotkey_trigger(&mut self, ctx: &egui::Context) {
        if !self.window_visible {
            self.show_popup(ctx);
        } else {
            match self.config.second_hotkey_action {
                SecondHotkeyAction::CopyAndClose => {
                    self.copy_and_close(ctx);
                }
                SecondHotkeyAction::TogglePause => {
                    let next = !self.audio.is_recording();
                    self.audio.set_recording(next);
                    if next {
                        self.open_mic();
                    } else {
                        self.close_mic();
                    }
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
                TranscriberEvent::ModelReady => {
                    self.engine_status = EngineStatus::Ready;
                }
                TranscriberEvent::ModelError { error } => {
                    self.engine_status = EngineStatus::Error(error);
                }
                TranscriberEvent::TranscriptUpdate {
                    committed_delta,
                    provisional,
                } => {
                    if let Some(delta) = committed_delta {
                        self.committed_text =
                            merge_committed_and_provisional(&self.committed_text, &delta);
                    }
                    self.provisional_text = provisional;
                }
            }
        }
    }
}

impl eframe::App for LalaWhisperApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        win32::register_current_thread_app_hwnd();

        // Intercept window `X` close button: hide to system tray without modifying clipboard.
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
            self.show_popup(ctx);
        }

        // Process system tray clicks & menu items
        let tray_action = self.tray.as_ref().and_then(AppTray::poll_action);
        if let Some(action) = tray_action {
            match action {
                TrayAction::TogglePopup => {
                    if self.window_visible {
                        self.hide_popup(ctx, false);
                    } else {
                        self.show_popup(ctx);
                    }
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
                    self.close_mic();
                    let _ = self.transcriber_tx.send(TranscriberCommand::Shutdown);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                    return;
                }
            }
        }

        self.drain_transcriber_events();

        if !self.window_visible {
            win32::hide_app_window_win32();
            return;
        }

        if self.needs_win32_focus_bump > 0 {
            self.needs_win32_focus_bump -= 1;
            win32::bring_app_window_to_foreground();
        }

        // Esc: close immediately without saving to clipboard.
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.hide_popup(ctx, true);
            return;
        }
        // Ctrl+Enter: optional keyboard equivalent of Copy & Close.
        if ctx.input(|i| i.modifiers.ctrl && i.key_pressed(Key::Enter)) {
            self.copy_and_close(ctx);
            return;
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::NONE
                    .fill(BG_WINDOW)
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(Margin::same(14)),
            )
            .show(ctx, |ui| {
                self.render_status_if_needed(ui);
                self.render_transcript_only(ui);
            });

        if self.audio.is_recording() {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }
}

impl LalaWhisperApp {
    /// Only displays a minimal muted line when the model is still loading or an error occurs.
    fn render_status_if_needed(&self, ui: &mut egui::Ui) {
        if let Some(ref mic_err) = self.mic_error {
            ui.label(
                RichText::new(format!("Microphone error: {mic_err}"))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
            ui.add_space(6.0);
        }

        match &self.engine_status {
            EngineStatus::Loading(name) => {
                let label = if name.is_empty() {
                    "Loading...".to_string()
                } else {
                    format!("Loading {}...", short_model_name(name))
                };
                ui.label(RichText::new(label).size(12.0).color(TEXT_MUTED));
                ui.add_space(6.0);
            }
            EngineStatus::Error(err) => {
                ui.label(
                    RichText::new(format!("Error: {err}"))
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(6.0);
            }
            EngineStatus::Ready => {}
        }
    }

    fn render_transcript_only(&mut self, ui: &mut egui::Ui) {
        let avail_h = ui.available_height().max(80.0);
        let avail_w = ui.available_width();

        egui::ScrollArea::vertical()
            .max_height(avail_h)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.provisional_text.is_empty() {
                    ui.add(
                        TextEdit::multiline(&mut self.committed_text)
                            .desired_width(avail_w)
                            .min_size(egui::vec2(avail_w, avail_h))
                            .frame(false)
                            .font(FontId::new(15.5, FontFamily::Proportional))
                            .text_color(TEXT_PRIMARY),
                    );
                } else {
                    let mut live_combined = self.full_transcript();
                    let resp = ui.add(
                        TextEdit::multiline(&mut live_combined)
                            .desired_width(avail_w)
                            .min_size(egui::vec2(avail_w, avail_h))
                            .frame(false)
                            .font(FontId::new(15.5, FontFamily::Proportional))
                            .text_color(TEXT_PRIMARY),
                    );
                    if resp.changed() {
                        self.committed_text = live_combined;
                        self.provisional_text.clear();
                    }
                }
            });
    }
}

fn configure_monochrome_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_WINDOW;
    visuals.window_fill = BG_WINDOW;
    visuals.extreme_bg_color = BG_WINDOW;
    visuals.faint_bg_color = BG_WINDOW;
    visuals.window_corner_radius = CornerRadius::ZERO;
    visuals.menu_corner_radius = CornerRadius::ZERO;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::ZERO;
    visuals.widgets.inactive.corner_radius = CornerRadius::ZERO;
    visuals.widgets.hovered.corner_radius = CornerRadius::ZERO;
    visuals.widgets.active.corner_radius = CornerRadius::ZERO;
    visuals.widgets.open.corner_radius = CornerRadius::ZERO;
    visuals.selection.bg_fill = Color32::from_rgba_unmultiplied(255, 255, 255, 42);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_WHITE);
    ctx.set_visuals(visuals);
}
