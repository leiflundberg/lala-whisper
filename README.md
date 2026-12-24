# Lala Whisper

Minimal, local voice dictation for Windows 11 powered by [whisper.cpp](https://github.com/ggml-org/whisper.cpp) (CUDA GPU or CPU).

- Text-only monochrome popup (no buttons, no rounded corners, no graphical settings) and monochrome tray icon.
- Keeps the model warm in VRAM while sitting silently in the system tray (~0% idle CPU, hidden from taskbar & Alt-Tab).
- Managed via `lala-whisper-cli.exe` and `config.toml`. Leaves **Left Ctrl + Space** free for IDEs.

## Daily usage

1. Press **Right Ctrl + Space** to open the window and start dictating.
2. Speak (edit text directly if needed).
3. Press **Right Ctrl + Space** again to copy to clipboard, close, and return focus to your previous app.
4. Paste with **Ctrl + V**.
5. Press **Esc** (or window **X**) to close immediately without saving to clipboard.

Right-click the system tray icon to toggle Windows startup or **Quit Lala Whisper**.

## Build & setup (Windows 11 x64)

**Prerequisites:** Git, [Visual Studio or Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (Desktop development with C++), [Rust (MSVC)](https://rustup.rs/), and a CUDA 12.4-compatible NVIDIA driver (optional for CPU mode).

Run in PowerShell:

```powershell
git clone https://github.com/leiflundberg/lala-whisper.git
cd lala-whisper

# Download whisper.cpp b5907 Windows CUDA 12.4 DLLs into runtime/
$url = "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-win-cuda-12.4.0-x64.zip"
$tmp = Join-Path $env:TEMP ("lala-whisper-" + [guid]::NewGuid())
New-Item -ItemType Directory -Force $tmp, .\runtime | Out-Null
Invoke-WebRequest $url -OutFile "$tmp\runtime.zip"
Expand-Archive "$tmp\runtime.zip" -DestinationPath "$tmp\unpacked"
Get-ChildItem "$tmp\unpacked" -Recurse -Filter *.dll | Copy-Item -Destination .\runtime
Remove-Item $tmp -Recurse -Force

# Build lala-whisper.exe and lala-whisper-cli.exe
cargo build --release --locked

# Download the default model (~142 MB) and start in the tray
.\target\release\lala-whisper-cli.exe download base.en --use
.\target\release\lala-whisper-cli.exe start --background
```

Allow microphone access in **Windows Settings → Privacy & security → Microphone** if prompted.

## CLI (`lala-whisper-cli.exe`)

Run `.\target\release\lala-whisper-cli.exe --help` for the full list of commands and keys. Common tasks:

```powershell
$cli = ".\target\release\lala-whisper-cli.exe"

& $cli status                                # Daemon state, active model, language, startup
& $cli config                                # Print all config.toml values
& $cli models                                # List curated & local models in models/
& $cli download small.en-q8_0 --use --restart
& $cli use base.en --restart                 # Switch to an already-installed model
& $cli set language sv --restart             # Keys: model, language, gpu, threads, second-hotkey, clear-on-open, prompt
& $cli startup on                            # Auto-start in tray on Windows sign-in (off | status)
& $cli start --background                    # Start in tray (omit --background to open popup)
& $cli stop                                  # Stop running daemon
& $cli restart                               # Reload config/model (add --show to open popup)
```

Custom Whisper GGML `.bin` files (such as `NbAiLab/nb-whisper-*` for Norwegian) can be dropped directly into `models\` and activated with `use <filename>`.

## Troubleshooting

- **`whisper.dll` missing / load failure:** Keep all `b5907` DLLs directly inside `runtime\`. Install the [MSVC x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe) if Windows reports missing runtime DLLs.
- **No NVIDIA GPU:** Run `lala-whisper-cli.exe set gpu false --restart`.
- **No audio captured:** Check your Windows default microphone and privacy permissions.
