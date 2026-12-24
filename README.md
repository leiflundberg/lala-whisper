# Lala Whisper

Minimal, local voice dictation for Windows 11. Press **Right Ctrl + Space**, speak, then copy the text into any app.

Lala Whisper uses [whisper.cpp](https://github.com/ggml-org/whisper.cpp) to transcribe audio locally on your NVIDIA GPU (or CPU). All configuration and model management is handled from the CLI (`lala-whisper-cli.exe`) and `config.toml`, keeping the popup interface minimal, muted, and distraction-free.

## What it does

- Text-only monochrome black-and-white popup window (no buttons, no rounded corners, no clutter) and monochrome tray icon.
- Streams transcribed text live as you speak while keeping the model warm in VRAM.
- Sits silently in the system tray when hidden (excluded from taskbar and Alt-Tab, near-0% idle CPU).
- Configures settings, downloads models, toggles Windows startup, and controls the daemon via `lala-whisper-cli.exe`.
- Leaves **Left Ctrl + Space** free for IDE autocomplete.

## Build from scratch

These steps start from a fresh checkout on **64-bit Windows 11**. Run commands in **PowerShell** from the project folder unless noted otherwise.

### 1. Install the tools

Install:

- [Git for Windows](https://git-scm.com/download/win).
- [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**, including MSVC and a Windows SDK.
- [Rust](https://rustup.rs/) using the default **MSVC** toolchain for x64 Windows.
- A current [NVIDIA driver](https://www.nvidia.com/Download/index.aspx) compatible with CUDA 12.4, if using GPU acceleration.

Reopen PowerShell after installation, then verify:

```powershell
git --version
rustc --version
cargo --version
```

You do not need the full CUDA Toolkit or CMake when using the prebuilt runtime below.

### 2. Get the source

```powershell
git clone https://github.com/leiflundberg/lala-whisper.git
cd lala-whisper
```

### 3. Download the whisper.cpp runtime

Use **b5907**, which matches the native bindings in `src/ffi.rs`. Do not replace it with an arbitrary newer release: its C interface may differ.

Download the official Windows x64 CUDA 12.4 archive and copy its DLLs into `runtime/`:

```powershell
$runtimeUrl = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-win-cuda-12.4.0-x64.zip"
$downloadDir = Join-Path $env:TEMP ("lala-whisper-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $downloadDir, .\runtime | Out-Null
Invoke-WebRequest $runtimeUrl -OutFile "$downloadDir\runtime.zip"
Expand-Archive "$downloadDir\runtime.zip" -DestinationPath "$downloadDir\unpacked"
Get-ChildItem "$downloadDir\unpacked" -Recurse -Filter *.dll |
    Copy-Item -Destination .\runtime
Remove-Item $downloadDir -Recurse -Force
```

Keep the DLLs directly inside `runtime/` (not in a nested folder).

### 4. Build both binaries

```powershell
cargo build --release --locked
```

This builds two executables in `target\release\`:

- `lala-whisper.exe` — the tray daemon and floating dictation popup.
- `lala-whisper-cli.exe` — the console CLI for managing models, settings, startup, and daemon lifecycle.

To run the automated tests:

```powershell
cargo test --locked
```

### 5. Download a model and start

Download the default English model (`base.en`, ~142 MB) and start in the tray:

```powershell
.\target\release\lala-whisper-cli.exe download base.en --use
.\target\release\lala-whisper-cli.exe start --background
```

Allow microphone access in **Windows Settings → Privacy & security → Microphone** if prompted.

## Daily usage

1. Press **Right Ctrl + Space** to open the text window and start recording.
2. Speak (and edit the text directly if needed).
3. Press **Right Ctrl + Space** again to copy the text to the clipboard, close the window, and return focus to your previous app.
4. Paste with **Ctrl + V**.
5. Press **Esc** at any time to immediately close without saving to the clipboard.

| Shortcut or action | Behavior |
| --- | --- |
| **Right Ctrl + Space** (hidden) | Open the window and start recording |
| **Right Ctrl + Space** (open) | Copy to clipboard, close window, and return focus (default) |
| **Esc** or window **X** | Immediately stop recording and close without saving to clipboard |
| **Ctrl + Enter** | Optional alias for copy & close |
| **Tray icon → Quit Lala Whisper** | Exit completely and unload the model from VRAM |

## CLI reference (`lala-whisper-cli.exe`)

All commands below assume you are in the project root (or have `target\release\` on your `PATH`).

### Check status and settings

```powershell
.\target\release\lala-whisper-cli.exe status
.\target\release\lala-whisper-cli.exe config
```

### Start, stop, and restart the daemon

```powershell
# Start silently in the system tray
.\target\release\lala-whisper-cli.exe start --background

# Start and open the popup immediately
.\target\release\lala-whisper-cli.exe start

# Stop the background daemon
.\target\release\lala-whisper-cli.exe stop

# Restart to apply config/model changes (stays in tray; add --show to pop up)
.\target\release\lala-whisper-cli.exe restart
```

### Manage Whisper models

```powershell
# List all curated models and any custom .bin files in models/
.\target\release\lala-whisper-cli.exe models

# Download a model, set it as active, and restart the daemon
.\target\release\lala-whisper-cli.exe download small.en-q8_0 --use --restart

# Download a multilingual model (for Swedish, German, Spanish, etc.)
.\target\release\lala-whisper-cli.exe download large-v3-turbo-q5_0 --use
.\target\release\lala-whisper-cli.exe set language auto --restart

# Switch between already-installed models
.\target\release\lala-whisper-cli.exe use base.en --restart
```

Available shorthand model names:

| Name | Language | Disk | Approx. VRAM |
| --- | --- | --- | --- |
| `base.en` | English | ~142 MB | ~210 MB |
| `small.en-q8_0` | English | ~252 MB | ~340 MB |
| `small.en` | English | ~466 MB | ~580 MB |
| `small-q8_0` | Multilingual | ~252 MB | ~350 MB |
| `medium-q5_0` | Multilingual | ~515 MB | ~680 MB |
| `large-v3-turbo-q5_0` | Multilingual | ~547 MB | ~750 MB |
| `large-v3-turbo-q8_0` | Multilingual | ~834 MB | ~1050 MB |

You can also drop any custom GGML `.bin` file into `models/` and activate it with `use <filename>`.

### Change settings

Use `set <key> <value>` (add `--restart` to reload the running daemon immediately):

```powershell
# Transcription language (ignored for .en models): en, auto, sv, de, es, fr, ...
.\target\release\lala-whisper-cli.exe set language sv --restart

# Action when pressing Right Ctrl + Space while the popup is already open:
# copy_and_close | toggle_pause | hide_window
.\target\release\lala-whisper-cli.exe set second-hotkey toggle_pause --restart

# Toggle CUDA GPU acceleration (true | false)
.\target\release\lala-whisper-cli.exe set gpu true --restart

# CPU worker threads (1..32)
.\target\release\lala-whisper-cli.exe set threads 8 --restart

# Clear previous text automatically on each new popup (true | false)
.\target\release\lala-whisper-cli.exe set clear-on-open true --restart

# Optional domain vocabulary / prompt hint passed to Whisper ("" to clear)
.\target\release\lala-whisper-cli.exe set prompt "Rust, Kubernetes, CUDA" --restart
```

### Start automatically with Windows

```powershell
.\target\release\lala-whisper-cli.exe startup on
.\target\release\lala-whisper-cli.exe startup status
.\target\release\lala-whisper-cli.exe startup off
```

`startup on` registers `"<path>\lala-whisper.exe" --background` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (no admin privileges required). You can also toggle it from the tray icon's right-click menu.

## Files and configuration

```text
lala-whisper/
├── src/
│   ├── lib.rs                 Shared config, model catalog, and Win32 helpers
│   ├── main.rs                lala-whisper.exe GUI / tray daemon entrypoint
│   ├── app.rs                 Minimal monochrome popup UI
│   ├── tray.rs                Monochrome icon & tray menu
│   ├── bin/lala-whisper-cli.rs  lala-whisper-cli.exe console CLI
│   └── ...                    Audio capture, whisper.cpp FFI, streaming worker
├── runtime/                   Downloaded whisper.cpp and NVIDIA DLLs (not in Git)
├── models/                    Downloaded GGML models (not in Git)
├── config.toml                Saved preferences, created on first run (not in Git)
└── target/release/            Built lala-whisper.exe and lala-whisper-cli.exe
```

You can also edit `config.toml` directly in any text editor and run `lala-whisper-cli.exe restart`.

## Troubleshooting

- **`whisper.dll not found`:** Ensure `runtime\whisper.dll` exists in the project root (or beside `lala-whisper.exe` in a standalone folder).
- **DLL loading fails:** Keep all DLLs from the same `b5907` archive together. Install the [Microsoft Visual C++ x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe) if Windows reports a missing MSVC runtime.
- **Model missing:** Run `lala-whisper-cli.exe models` and download a model with `lala-whisper-cli.exe download base.en --use --restart`.
- **No GPU available:** Run `lala-whisper-cli.exe set gpu false --restart` to fall back to CPU transcription.
- **No microphone input:** Check the Windows default input device and microphone privacy permissions.
- **Build cannot find `link.exe`:** Install the C++ workload and Windows SDK, then retry from **Developer PowerShell for VS 2022**.
