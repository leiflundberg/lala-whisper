# Lala Whisper

Local voice dictation for Windows 11. Press **Right Ctrl + Space**, speak, then copy the text into any app.

Lala Whisper uses [whisper.cpp](https://github.com/ggml-org/whisper.cpp) to transcribe audio on your computer. An NVIDIA GPU speeds up transcription. Audio is processed locally; internet access is needed only to download tools, runtime files, and models.

## What it does

- Shows text as you speak in a small, always-on-top window.
- Keeps the model loaded between sessions for faster dictation.
- Lets you edit text, pause recording, and copy the result.
- Downloads and switches models from **Models & Settings**.
- Runs in the system tray, with an optional Windows startup setting.
- Leaves **Left Ctrl + Space** free for IDE autocomplete.

## Build from scratch

These steps start from a fresh checkout on **64-bit Windows 11**. Run commands in **PowerShell**, from the project folder unless noted otherwise.

### 1. Install the tools

Install:

- [Git for Windows](https://git-scm.com/download/win).
- [Visual Studio Build Tools 2022](https://visualstudio.microsoft.com/visual-cpp-build-tools/) with **Desktop development with C++**, including MSVC and a Windows SDK.
- [Rust](https://rustup.rs/) using the default **MSVC** toolchain for x64 Windows.
- A current [NVIDIA driver](https://www.nvidia.com/Download/index.aspx) compatible with CUDA 12.4, if using GPU acceleration.

Reopen PowerShell after installation, then check:

```powershell
git --version
rustc --version
cargo --version
```

You do not need the full CUDA Toolkit or CMake when using the prebuilt runtime below. The C++ build tools are still needed to build the Rust app and its dependencies.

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

Keep the DLLs together, directly inside `runtime/`, not in a nested folder. They include `whisper.dll`, `ggml.dll`, `ggml-base.dll`, CPU backend DLLs, `ggml-cuda.dll`, and NVIDIA runtime DLLs. Allow several GB of free disk space for downloads and build output.

### 4. Download the first model

The default is **base.en**, a small English-only model (about 142 MB):

```powershell
New-Item -ItemType Directory -Force .\models | Out-Null
Invoke-WebRequest `
    "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin" `
    -OutFile .\models\ggml-base.en.bin
```

After setup, use **Models & Settings** to download other models. For languages other than English, choose a multilingual model rather than one with `.en` in its name.

### 5. Build and run

```powershell
cargo build --release --locked
.\target\release\lala-whisper.exe
```

The first build takes longer because Cargo downloads and compiles dependencies. Allow microphone access in **Windows Settings → Privacy & security → Microphone** if prompted or if recording does not work.

To run the automated tests:

```powershell
cargo test --locked
```

## Use it

1. Press **Right Ctrl + Space** to show the window and start dictating.
2. Speak and check the text. Edit it if needed.
3. Press **Ctrl + Enter** to copy the text and return to your previous app.
4. Paste with **Ctrl + V**. Lala Whisper copies text; it does not paste automatically.

| Shortcut or button | Action |
| --- | --- |
| **Right Ctrl + Space**, window hidden | Open the window and start recording |
| **Right Ctrl + Space**, window open | Copy and close by default; change this in settings |
| **Ctrl + Enter** or **Copy & Close** | Copy text, hide the window, and return focus to the previous app |
| **Esc** or window **X** | Stop recording and hide the window without copying |
| **Tray icon → Quit Lala Whisper** | Exit and unload the model |

Closing the window leaves the app running in the system tray, with the model loaded.

### Start with Windows

Enable **Launch on Windows Startup** in settings or the tray menu. Or run:

```powershell
.\target\release\lala-whisper.exe --install-startup --background
```

This registers the current executable for your Windows account; administrator access is not required. Keep it at that path, or toggle the startup setting again after moving it. Disable the same setting to remove startup registration.

Use `--background` on its own to start in the tray without changing the startup setting.

## Files and settings

```text
lala-whisper/
├── src/           Rust source
├── Cargo.toml     App metadata and dependencies
├── Cargo.lock     Locked dependency versions
├── runtime/       Downloaded whisper.cpp and NVIDIA DLLs (not in Git)
├── models/        Downloaded GGML models (not in Git)
├── config.toml    Saved preferences, created on first run (not in Git)
└── target/        Cargo build output (not in Git)
```

When running from a checkout, the app uses `runtime/`, `models/`, and `config.toml` in the project root. For a standalone folder, place `lala-whisper.exe`, `runtime/`, and `models/` together. The app creates `config.toml` there.

Settings include model, language, GPU use, CPU thread count, and the action for a second hotkey press. Optional local `vendor/` headers are reference files for the native bindings; they are not needed to build the Rust app and are not tracked.

## Troubleshooting

- **`whisper.dll not found`:** Check that `runtime/whisper.dll` exists in the project root, or beside the executable in a standalone installation.
- **DLL loading fails:** Keep all DLLs from the same `b5907` archive together. Check that you used x64 files and installed a compatible NVIDIA driver. If Windows reports a missing MSVC runtime, install the [Microsoft Visual C++ x64 Redistributable](https://aka.ms/vs/17/release/vc_redist.x64.exe).
- **Model missing:** Download `models/ggml-base.en.bin` using the command above, or choose an installed model in settings.
- **No GPU available:** Disable GPU use in settings to try CPU transcription. It will be slower.
- **No microphone input:** Check the Windows default input device and microphone privacy settings.
- **Build cannot find `link.exe`:** Install the C++ workload and Windows SDK, then retry from **Developer PowerShell for VS 2022**.
