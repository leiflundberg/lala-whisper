//! Persistent configuration (`config.toml` stored alongside the executable) and path resolution.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// What happens when the user presses `Right Ctrl + Space` while the dictation popup is already open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondHotkeyAction {
    /// Stop recording, copy text to clipboard, and hide window (hands-free flow).
    CopyAndClose,
    /// Just toggle recording pause/resume while keeping window visible.
    TogglePause,
    /// Hide the window without modifying the clipboard.
    HideWindow,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// File name inside `models/` (e.g. `ggml-base.en.bin`).
    pub active_model: String,
    /// Whisper language code (`"en"`, `"sv"`, `"auto"`, etc.). Ignored for `.en` models.
    pub language: String,
    /// Use NVIDIA CUDA GPU acceleration when available.
    pub use_gpu: bool,
    /// Number of CPU worker threads for mel/decoding steps.
    pub cpu_threads: i32,
    /// Action when pressing `Right Ctrl + Space` while the window is open.
    pub second_hotkey_action: SecondHotkeyAction,
    /// Automatically clear previous dictation text whenever a new popup session is opened.
    pub clear_on_open: bool,
    /// Optional domain vocabulary / prompt hint passed to Whisper (`initial_prompt`).
    pub initial_prompt: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() as i32).clamp(2, 8))
            .unwrap_or(4);
        Self {
            active_model: "ggml-base.en.bin".to_string(),
            language: "en".to_string(),
            use_gpu: true,
            cpu_threads: threads,
            second_hotkey_action: SecondHotkeyAction::CopyAndClose,
            clear_on_open: true,
            initial_prompt: String::new(),
        }
    }
}

/// Resolves the root application folder (works both under `cargo run` and as a standalone `.exe`
/// launched from `C:\Windows\System32` on Windows Startup).
pub fn app_root_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            for ancestor in exe_dir.ancestors().take(7) {
                if ancestor.join("runtime").is_dir() || ancestor.join("Cargo.toml").is_file() {
                    return ancestor.to_path_buf();
                }
            }
            return exe_dir.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

pub fn runtime_dir() -> PathBuf {
    app_root_dir().join("runtime")
}

pub fn models_dir() -> PathBuf {
    app_root_dir().join("models")
}

pub fn config_path() -> PathBuf {
    app_root_dir().join("config.toml")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(cfg) = toml::from_str::<Self>(&raw) {
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path();
        let serialized =
            toml::to_string_pretty(self).map_err(|e| format!("Failed to serialize config: {e}"))?;
        fs::write(&path, serialized).map_err(|e| format!("Failed to write {}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_toml() {
        let cfg = AppConfig {
            active_model: "ggml-large-v3-turbo-q5_0.bin".to_string(),
            language: "auto".to_string(),
            use_gpu: true,
            cpu_threads: 6,
            second_hotkey_action: SecondHotkeyAction::TogglePause,
            clear_on_open: false,
            initial_prompt: "Rust, whisper.cpp, CUDA".to_string(),
        };
        let encoded = toml::to_string_pretty(&cfg).expect("serialize");
        let decoded: AppConfig = toml::from_str(&encoded).expect("deserialize");
        assert_eq!(decoded.active_model, cfg.active_model);
        assert_eq!(decoded.language, "auto");
        assert_eq!(
            decoded.second_hotkey_action,
            SecondHotkeyAction::TogglePause
        );
        assert!(!decoded.clear_on_open);
        assert_eq!(decoded.initial_prompt, "Rust, whisper.cpp, CUDA");
    }
}
