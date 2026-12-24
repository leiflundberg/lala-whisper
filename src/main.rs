#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
mod audio;
mod ffi;
mod transcriber;
mod tray;

use eframe::egui::{IconData, Vec2, ViewportBuilder, WindowLevel};
use lala_whisper::win32;
use std::sync::mpsc;

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let start_hidden = args
        .iter()
        .any(|a| a == "--background" || a == "--minimized");

    // Auto-enable/disable Windows Startup if requested via CLI flags.
    if args.iter().any(|a| a == "--install-startup") {
        let _ = win32::set_registered_in_startup(true);
    } else if args.iter().any(|a| a == "--uninstall-startup") {
        let _ = win32::set_registered_in_startup(false);
    }

    // Ensure only a single tray daemon instance runs (avoiding duplicate VRAM usage).
    // If already running, signal the existing daemon to pop up its window immediately.
    let (ext_tx, ext_rx) = mpsc::channel::<()>();
    let Some(_instance_guard) = win32::acquire_single_instance(move || {
        let _ = ext_tx.send(());
    }) else {
        return Ok(());
    };

    let (icon_rgba, icon_w, icon_h) = tray::build_rgba_icon_pixels();
    let viewport = ViewportBuilder::default()
        .with_title(win32::WINDOW_TITLE)
        .with_inner_size(Vec2::new(540.0, 210.0))
        .with_min_inner_size(Vec2::new(360.0, 140.0))
        .with_always_on_top()
        .with_window_level(WindowLevel::AlwaysOnTop)
        .with_icon(IconData {
            rgba: icon_rgba,
            width: icon_w,
            height: icon_h,
        });

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        win32::WINDOW_TITLE,
        options,
        Box::new(move |cc| Ok(Box::new(app::LalaWhisperApp::new(cc, start_hidden, ext_rx)))),
    )
}
