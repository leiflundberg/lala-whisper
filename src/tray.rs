//! Windows 11 System Tray icon and right-click context menu.

use crate::win32;
use std::sync::mpsc::{self, Receiver};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    TogglePopup,
    OpenSettings,
    ToggleStartup,
    Quit,
}

pub struct AppTray {
    _tray: TrayIcon,
    startup_item: CheckMenuItem,
    action_rx: Receiver<TrayAction>,
}

impl AppTray {
    pub fn new(
        startup_enabled: bool,
        wakeup: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, String> {
        let icon = build_procedural_mic_icon()?;

        let menu = Menu::new();
        let item_open = MenuItem::new("Open Dictation (Right Ctrl + Space)", true, None);
        let item_settings = MenuItem::new("Models & Settings...", true, None);
        let startup_item =
            CheckMenuItem::new("Launch on Windows Startup", true, startup_enabled, None);
        let item_quit = MenuItem::new("Quit Lala Whisper", true, None);

        let id_open = item_open.id().clone();
        let id_settings = item_settings.id().clone();
        let id_startup = startup_item.id().clone();
        let id_quit = item_quit.id().clone();

        let _ = menu.append(&item_open);
        let _ = menu.append(&item_settings);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&startup_item);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let tray = TrayIconBuilder::new()
            .with_tooltip("Lala Whisper — Press Right Ctrl + Space to dictate")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("Failed to create Windows system tray icon: {e}"))?;

        let (action_tx, action_rx) = mpsc::channel::<TrayAction>();
        let wakeup = std::sync::Arc::new(wakeup);

        let tx_click = action_tx.clone();
        let wake_click = std::sync::Arc::clone(&wakeup);
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let _ = tx_click.send(TrayAction::TogglePopup);
                win32::wake_app_window_if_hidden();
                wake_click();
            }
        }));

        let tx_menu = action_tx;
        let wake_menu = wakeup;
        MenuEvent::set_event_handler(Some(move |menu_evt: MenuEvent| {
            if menu_evt.id == id_open {
                let _ = tx_menu.send(TrayAction::TogglePopup);
                win32::wake_app_window_if_hidden();
                wake_menu();
            } else if menu_evt.id == id_settings {
                let _ = tx_menu.send(TrayAction::OpenSettings);
                win32::wake_app_window_if_hidden();
                wake_menu();
            } else if menu_evt.id == id_startup {
                // Apply Windows Startup toggle immediately even if window is hidden!
                let next = !win32::is_registered_in_startup();
                let _ = win32::set_registered_in_startup(next);
                let _ = tx_menu.send(TrayAction::ToggleStartup);
                win32::post_wakeup_message();
                wake_menu();
            } else if menu_evt.id == id_quit {
                let _ = tx_menu.send(TrayAction::Quit);
                std::process::exit(0);
            }
        }));

        Ok(Self {
            _tray: tray,
            startup_item,
            action_rx,
        })
    }

    pub fn set_startup_checked(&self, checked: bool) {
        self.startup_item.set_checked(checked);
    }

    pub fn poll_action(&self) -> Option<TrayAction> {
        self.action_rx.try_recv().ok()
    }
}

/// Generates a crisp 32x32 RGBA microphone badge icon in memory so no external `.ico` file is required.
pub fn build_rgba_icon_pixels() -> (Vec<u8>, u32, u32) {
    let w = 32u32;
    let h = 32u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];

    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let dx = fx - 16.0;
            let dy = fy - 16.0;
            let dist = (dx * dx + dy * dy).sqrt();

            let idx = ((y * w + x) * 4) as usize;
            if dist <= 15.0 {
                // Dark slate circular badge with subtle teal rim
                let rim = dist >= 13.4;
                let (mut r, mut g, mut b) = if rim {
                    (32u8, 201u8, 151u8)
                } else {
                    (20u8, 25u8, 35u8)
                };

                // Microphone capsule (rounded vertical pill x in 12.5..19.5, y in 6.5..18.5)
                let cap_dx = (fx - 16.0).abs();
                let cap_in = if (9.5..=15.5).contains(&fy) {
                    cap_dx <= 3.3
                } else if fy < 9.5 {
                    let cy = 9.5 - fy;
                    (cap_dx * cap_dx + cy * cy).sqrt() <= 3.3
                } else if fy <= 18.8 {
                    let cy = fy - 15.5;
                    (cap_dx * cap_dx + cy * cy).sqrt() <= 3.3
                } else {
                    false
                };

                // U-cradle arc around bottom of capsule + stem + base
                let arc_dy = fy - 15.2;
                let arc_r = (dx * dx + arc_dy * arc_dy).sqrt();
                let cradle = fy >= 14.5 && (5.3..=6.9).contains(&arc_r);
                let stem = (21.5..=25.0).contains(&fy) && cap_dx <= 1.1;
                let foot = (24.5..=26.2).contains(&fy) && cap_dx <= 4.2;

                if cap_in {
                    r = 46;
                    g = 229;
                    b = 173;
                } else if cradle || stem || foot {
                    r = 230;
                    g = 240;
                    b = 250;
                }

                rgba[idx] = r;
                rgba[idx + 1] = g;
                rgba[idx + 2] = b;
                rgba[idx + 3] = 255;
            }
        }
    }

    (rgba, w, h)
}

fn build_procedural_mic_icon() -> Result<Icon, String> {
    let (rgba, w, h) = build_rgba_icon_pixels();
    Icon::from_rgba(rgba, w, h).map_err(|e| format!("Invalid tray icon RGBA: {e}"))
}
