# Lala Whisper — Agent Guidelines & Design Constraints

This document captures the architecture, Windows/egui invariants, and design constraints for `lala-whisper` so changes do not cause regressions.

## 1. Architecture & Binary Split
- `src/lib.rs` exports shared modules (`config`, `models`, `win32`) used by two binaries:
  - **`lala-whisper.exe`** (`src/main.rs`) — GUI popup and system-tray daemon. MUST keep `#![cfg_attr(not(test), windows_subsystem = "windows")]` so Windows boot and double-click launches never flash a console window.
  - **`lala-whisper-cli.exe`** (`src/bin/lala-whisper-cli.rs`) — console-subsystem CLI for `config`, `set`, `models`, `download`, `use`, `startup`, `status`, `start`, `stop`, and `restart`.
- Windows Startup registration (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `LalaWhisper`) MUST always point to `"<dir>\lala-whisper.exe" --background`, never `lala-whisper-cli.exe`.
- Repo layout:
  - `src/app.rs` — text-only `eframe` popup UI and hotkey/tray dispatch.
  - `src/tray.rs` — procedural monochrome 32×32 icon (shared by tray and window) and minimal tray menu.
  - `src/audio.rs` — `cpal` mic capture downmixed/resampled to 16 kHz mono `f32` PCM.
  - `src/ffi.rs` — dynamic FFI bindings (`libloading`) to `runtime/whisper.dll`.
  - `src/transcriber.rs` — background streaming Whisper inference thread.
  - `src/win32.rs` — single-instance mutex/event, `Right Ctrl + Space` watcher, DWM cloaking/styling, focus promotion, and startup registry.

## 2. Critical Win32 & `eframe` 0.31 Invariants (Prevent 100% CPU Spin)
- **NEVER hide the popup with plain `ShowWindow(SW_HIDE)` or `ViewportCommand::Visible(false)`.**
  - `eframe` 0.31 sets `ControlFlow::Poll` when requesting a redraw and only returns to `ControlFlow::Wait` after the frame paints. Windows suppresses `WM_PAINT` for `SW_HIDE` windows, which causes `winit` to busy-loop and pin one CPU core at 100% indefinitely.
- **Hidden state MUST use DWM cloaking (`DWMWA_CLOAK`) + `WS_EX_TOOLWINDOW`** (`win32::hide_app_window_win32`):
  - `WS_VISIBLE` stays set (via `SW_HIDE` → `SW_SHOWNA` to drop focus without staying hidden) so `WM_PAINT` completes and the event loop returns to `Wait` (~0% idle CPU).
  - `WS_EX_TOOLWINDOW` (with `WS_EX_APPWINDOW` cleared) removes the cloaked window from the taskbar and Alt-Tab.
  - Keep the per-frame `set_tool_window_style(hwnd, true)` re-check on hidden frames because `winit` overwrites `GWL_EXSTYLE` after startup `set_visible(true)`.
  - Every show path (hotkey, tray click, cross-instance wakeup, `bring_app_window_to_foreground`) MUST call `uncloak_app_window` before showing.
- **Do not rename `win32::WINDOW_TITLE` (`"Lala Whisper"`)** casually—HWND discovery matches by title.
- **Escape key priority:** check `Key::Escape` *before* rendering `TextEdit` in `app.rs` so `Esc` always closes immediately without modifying the clipboard, even while editing text.

## 3. UI & Aesthetic Constraints
- **Monochrome black & white only:** matte near-black background (`#0D0D0D`), crisp light text (`#ECECEC`), muted neutral grays (`#787878`). No color accents or emojis.
- **Text-only popup:** no buttons, no graphical settings drawer, no placeholder/instruction text, and no rounded corners (`DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND` on Windows 11 + `CornerRadius::ZERO` in egui).
- Match native Windows 11 title bar styling via `DWMWA_USE_IMMERSIVE_DARK_MODE`, `DWMWA_CAPTION_COLOR`, `DWMWA_TEXT_COLOR`, and `DWMWA_BORDER_COLOR`.
- All configuration and model management belongs in `config.toml` and `lala-whisper-cli`.

## 4. Native `whisper.cpp` FFI & Hardware Constraints
- `src/ffi.rs` matches the exact C ABI of **`whisper.cpp` b5907** (`runtime/whisper.dll`, Windows x64 CUDA 12.4). Do not swap `runtime/` DLLs without verifying struct offsets via `cargo test` (`abi_layout_and_cuda_backend_smoke_test`).
- Target GPU is a **4 GB VRAM** laptop GPU (NVIDIA T1200): keep curated catalog models well under 4 GB VRAM.

## 5. Build, Verification & Commit Workflow
- Stop any running `lala-whisper.exe` before `cargo build --release` (Windows locks running `.exe` files).
- Before finishing any Rust change, run:
  - `cargo fmt`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
  - `cargo check --all-targets`
- Use Conventional Commits (`feat(...)`, `fix(...)`, `docs(...)`, `refactor(...)`, `style(...)`, `test(...)`).
