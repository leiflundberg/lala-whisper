//! Console CLI for configuring Lala Whisper, managing models, toggling Windows startup,
//! and starting/stopping the background dictation daemon.

use lala_whisper::config::{config_path, models_dir, AppConfig, SecondHotkeyAction};
use lala_whisper::models::{
    discover_models, download_model, find_catalog_entry, resolve_installed_model, short_model_name,
};
use lala_whisper::win32;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    if args.is_empty() || matches!(args[0].as_str(), "help" | "--help" | "-h") {
        print_help();
        return Ok(());
    }

    match args[0].as_str() {
        "status" => cmd_status(),
        "config" => cmd_config(),
        "set" => cmd_set(&args[1..]),
        "models" => cmd_models(),
        "download" => cmd_download(&args[1..]),
        "use" => cmd_use(&args[1..]),
        "startup" => cmd_startup(&args[1..]),
        "start" => cmd_start(&args[1..]),
        "stop" => cmd_stop(),
        "restart" => cmd_restart(&args[1..]),
        other => Err(format!(
            "Unknown command '{other}'. Run `lala-whisper-cli --help` for usage."
        )),
    }
}

fn print_help() {
    println!(
        "\
lala-whisper-cli — CLI configuration & model manager for Lala Whisper

USAGE:
  lala-whisper-cli <command> [args]

COMMANDS:
  status                              Show daemon running state, active model, and startup status
  config                              Show all current settings from config.toml
  set <key> <value> [--restart]       Update a setting in config.toml
  models                              List curated and local Whisper models
  download <model> [--use] [--restart]
                                      Download a catalog model into models/
  use <model> [--restart]             Switch active model (by shorthand or filename)
  startup [on|off|status]             Enable, disable, or inspect Windows boot startup
  start [--background]                Start lala-whisper.exe (in tray with --background)
  stop                                Stop running lala-whisper.exe
  restart [--show]                    Restart lala-whisper.exe (in tray unless --show)
  help                                Show this help message

SETTINGS KEYS (for `set <key> <value>`):
  model           Installed model shorthand or filename (e.g. base.en, small.en-q8_0)
  language        Whisper language code: en, auto, sv, de, es, fr, ...
  gpu             CUDA GPU acceleration: true | false
  threads         CPU worker threads: 1..32
  second-hotkey   2nd Right Ctrl+Space action: copy_and_close | toggle_pause | hide_window
  clear-on-open   Clear previous text when opening popup: true | false
  prompt          Optional initial vocabulary prompt (pass \"\" to clear)

EXAMPLES:
  lala-whisper-cli models
  lala-whisper-cli download small.en-q8_0 --use --restart
  lala-whisper-cli set language sv --restart
  lala-whisper-cli set second-hotkey toggle_pause --restart
  lala-whisper-cli startup on"
    );
}

fn daemon_exe_path() -> Result<PathBuf, String> {
    let cur = std::env::current_exe().map_err(|e| format!("Cannot resolve current_exe: {e}"))?;
    let sibling = cur.with_file_name("lala-whisper.exe");
    if sibling.is_file() {
        return Ok(sibling);
    }
    Err(format!(
        "Cannot find {} beside lala-whisper-cli.exe. Build the project with `cargo build --release`.",
        sibling.display()
    ))
}

fn is_daemon_running() -> bool {
    let Ok(output) = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq lala-whisper.exe", "/NH"])
        .output()
    else {
        return false;
    };
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.to_ascii_lowercase().contains("lala-whisper.exe")
}

fn cmd_status() -> Result<(), String> {
    let cfg = AppConfig::load();
    let running = is_daemon_running();
    let startup = win32::registered_startup_command();
    let installed = models_dir().join(&cfg.active_model).is_file();

    println!("daemon:   {}", if running { "running" } else { "stopped" });
    println!(
        "model:    {} ({}){}",
        short_model_name(&cfg.active_model),
        cfg.active_model,
        if installed { "" } else { " [MISSING]" }
    );
    println!("language: {}", cfg.language);
    println!("gpu:      {}", if cfg.use_gpu { "on" } else { "off" });
    println!(
        "startup:  {}",
        if startup.is_some() {
            "enabled"
        } else {
            "disabled"
        }
    );
    Ok(())
}

fn cmd_config() -> Result<(), String> {
    let cfg = AppConfig::load();
    let startup = win32::registered_startup_command();
    println!("config_file     = {}", config_path().display());
    println!("models_dir      = {}", models_dir().display());
    println!(
        "active_model    = {} ({})",
        cfg.active_model,
        short_model_name(&cfg.active_model)
    );
    println!("language        = {}", cfg.language);
    println!("use_gpu         = {}", cfg.use_gpu);
    println!("cpu_threads     = {}", cfg.cpu_threads);
    println!(
        "second_hotkey   = {}",
        format_second_hotkey(cfg.second_hotkey_action)
    );
    println!("clear_on_open   = {}", cfg.clear_on_open);
    println!("initial_prompt  = {:?}", cfg.initial_prompt);
    println!(
        "windows_startup = {}",
        startup.as_deref().unwrap_or("disabled")
    );
    Ok(())
}

fn cmd_set(args: &[String]) -> Result<(), String> {
    let restart = args.iter().any(|a| a == "--restart");
    let positional: Vec<&str> = args
        .iter()
        .filter(|a| *a != "--restart")
        .map(String::as_str)
        .collect();

    if positional.len() < 2 {
        return Err("Usage: lala-whisper-cli set <key> <value> [--restart]".to_string());
    }
    let key = positional[0];
    let value = positional[1..].join(" ");

    let mut cfg = AppConfig::load();
    apply_setting(&mut cfg, key, &value, &models_dir())?;
    cfg.save()?;

    println!("Updated {key} = {value:?}");
    finish_config_change(restart)
}

fn apply_setting(
    cfg: &mut AppConfig,
    key: &str,
    value: &str,
    m_dir: &std::path::Path,
) -> Result<(), String> {
    match key.to_ascii_lowercase().as_str() {
        "model" | "active_model" | "active-model" => {
            let resolved = resolve_installed_model(m_dir, value).ok_or_else(|| {
                format!(
                    "Model '{value}' is not installed in {}. Run `lala-whisper-cli models` or `lala-whisper-cli download {value}`.",
                    m_dir.display()
                )
            })?;
            cfg.active_model = resolved;
        }
        "language" | "lang" => {
            let lang = value.trim();
            if lang.is_empty() {
                return Err(
                    "Language cannot be empty (use e.g. 'en', 'sv', or 'auto').".to_string()
                );
            }
            cfg.language = lang.to_string();
        }
        "gpu" | "use_gpu" | "use-gpu" => {
            cfg.use_gpu = parse_bool(value)?;
        }
        "threads" | "cpu_threads" | "cpu-threads" => {
            let n: i32 = value
                .trim()
                .parse()
                .map_err(|_| format!("Invalid thread count '{value}' (expected integer 1..32)"))?;
            if !(1..=32).contains(&n) {
                return Err(format!("Thread count {n} out of range (expected 1..32)"));
            }
            cfg.cpu_threads = n;
        }
        "second-hotkey" | "second_hotkey" | "second_hotkey_action" => {
            cfg.second_hotkey_action = parse_second_hotkey(value)?;
        }
        "clear-on-open" | "clear_on_open" => {
            cfg.clear_on_open = parse_bool(value)?;
        }
        "prompt" | "initial_prompt" | "initial-prompt" => {
            cfg.initial_prompt = value.to_string();
        }
        other => {
            return Err(format!(
                "Unknown setting '{other}'. Valid keys: model, language, gpu, threads, second-hotkey, clear-on-open, prompt."
            ));
        }
    }
    Ok(())
}

fn cmd_models() -> Result<(), String> {
    let cfg = AppConfig::load();
    let models = discover_models(&models_dir());

    println!(
        "{:<10} {:<24} {:<6} {:>7} {:>7}  Description",
        "Status", "Name", "Lang", "Disk", "VRAM"
    );
    println!("{}", "-".repeat(88));
    for m in models {
        let status = if cfg.active_model.eq_ignore_ascii_case(&m.filename) {
            if m.installed {
                "active"
            } else {
                "missing!"
            }
        } else if m.installed {
            "installed"
        } else {
            "available"
        };
        let lang = if m.english_only { "EN" } else { "Multi" };
        println!(
            "{:<10} {:<24} {:<6} {:>5}MB {:>5}MB  {}",
            status,
            short_model_name(&m.filename),
            lang,
            m.approx_size_mb,
            m.approx_vram_mb,
            m.description
        );
    }
    Ok(())
}

fn cmd_download(args: &[String]) -> Result<(), String> {
    let use_after = args.iter().any(|a| a == "--use");
    let restart = args.iter().any(|a| a == "--restart");
    let target = args.iter().find(|a| !a.starts_with("--")).ok_or_else(|| {
        "Usage: lala-whisper-cli download <model> [--use] [--restart]".to_string()
    })?;

    let entry = find_catalog_entry(target).ok_or_else(|| {
        format!("Unknown catalog model '{target}'. Run `lala-whisper-cli models` to list options.")
    })?;

    let m_dir = models_dir();
    let dest = m_dir.join(entry.filename);
    if dest.is_file() {
        println!("Already installed: {}", dest.display());
    } else {
        println!(
            "Downloading {} (~{} MB)...",
            entry.filename, entry.approx_size_mb
        );
        let path = download_model(entry, &m_dir, |done, total| {
            let done_mb = done as f64 / (1024.0 * 1024.0);
            if let Some(t) = total {
                let total_mb = t as f64 / (1024.0 * 1024.0);
                let pct = (done as f64 / t.max(1) as f64 * 100.0).min(100.0);
                print!("\r  {done_mb:6.1} / {total_mb:.1} MB ({pct:5.1}%)");
            } else {
                print!("\r  {done_mb:6.1} MB");
            }
            let _ = io::stdout().flush();
        })?;
        println!("\nSaved to {}", path.display());
    }

    if use_after {
        let mut cfg = AppConfig::load();
        cfg.active_model = entry.filename.to_string();
        cfg.save()?;
        println!(
            "Active model set to {} ({})",
            short_model_name(entry.filename),
            entry.filename
        );
        finish_config_change(restart)?;
    }
    Ok(())
}

fn cmd_use(args: &[String]) -> Result<(), String> {
    let restart = args.iter().any(|a| a == "--restart");
    let target = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .ok_or_else(|| "Usage: lala-whisper-cli use <model> [--restart]".to_string())?;

    let m_dir = models_dir();
    let filename = resolve_installed_model(&m_dir, target).ok_or_else(|| {
        format!(
            "Model '{target}' is not installed in {}. Run `lala-whisper-cli download {target} --use`.",
            m_dir.display()
        )
    })?;

    let mut cfg = AppConfig::load();
    cfg.active_model = filename.clone();
    cfg.save()?;
    println!(
        "Active model set to {} ({filename})",
        short_model_name(&filename)
    );
    finish_config_change(restart)
}

fn cmd_startup(args: &[String]) -> Result<(), String> {
    let action = args.first().map(String::as_str).unwrap_or("status");
    match action {
        "status" => match win32::registered_startup_command() {
            Some(cmd) => println!("Windows startup: enabled ({cmd})"),
            None => println!("Windows startup: disabled"),
        },
        "on" | "enable" => {
            let exe = daemon_exe_path()?;
            win32::set_registered_in_startup_for_exe(true, &exe)?;
            println!(
                "Windows startup enabled: \"{}\" --background",
                exe.display()
            );
        }
        "off" | "disable" => {
            let exe = daemon_exe_path().unwrap_or_else(|_| PathBuf::from("lala-whisper.exe"));
            win32::set_registered_in_startup_for_exe(false, &exe)?;
            println!("Windows startup disabled.");
        }
        other => {
            return Err(format!(
                "Unknown startup action '{other}'. Expected: on | off | status"
            ));
        }
    }
    Ok(())
}

fn cmd_start(args: &[String]) -> Result<(), String> {
    let background = args
        .iter()
        .any(|a| a == "--background" || a == "--minimized");
    let exe = daemon_exe_path()?;
    let mut cmd = Command::new(&exe);
    if background {
        cmd.arg("--background");
    }
    cmd.spawn()
        .map_err(|e| format!("Failed to start {}: {e}", exe.display()))?;
    println!(
        "Started {}{}",
        exe.display(),
        if background { " --background" } else { "" }
    );
    Ok(())
}

fn cmd_stop() -> Result<(), String> {
    if !is_daemon_running() {
        println!("lala-whisper.exe is not running.");
        return Ok(());
    }
    let output = Command::new("taskkill")
        .args(["/IM", "lala-whisper.exe", "/F"])
        .output()
        .map_err(|e| format!("Failed to run taskkill: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Failed to stop lala-whisper.exe: {}",
            stderr.trim()
        ));
    }
    println!("Stopped lala-whisper.exe.");
    Ok(())
}

fn cmd_restart(args: &[String]) -> Result<(), String> {
    let show = args.iter().any(|a| a == "--show");
    if is_daemon_running() {
        cmd_stop()?;
        thread::sleep(Duration::from_millis(350));
    }
    if show {
        cmd_start(&[])
    } else {
        cmd_start(&["--background".to_string()])
    }
}

fn finish_config_change(restart: bool) -> Result<(), String> {
    if restart {
        cmd_restart(&[])
    } else if is_daemon_running() {
        println!("Note: run `lala-whisper-cli restart` to apply changes to the running daemon.");
        Ok(())
    } else {
        Ok(())
    }
}

fn parse_bool(s: &str) -> Result<bool, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        other => Err(format!(
            "Invalid boolean '{other}' (expected true/false or on/off)"
        )),
    }
}

fn parse_second_hotkey(s: &str) -> Result<SecondHotkeyAction, String> {
    match s.trim().to_ascii_lowercase().as_str() {
        "copy_and_close" | "copy-and-close" | "copy" => Ok(SecondHotkeyAction::CopyAndClose),
        "toggle_pause" | "toggle-pause" | "pause" => Ok(SecondHotkeyAction::TogglePause),
        "hide_window" | "hide-window" | "hide" => Ok(SecondHotkeyAction::HideWindow),
        other => Err(format!(
            "Invalid second-hotkey action '{other}' (expected copy_and_close, toggle_pause, or hide_window)"
        )),
    }
}

fn format_second_hotkey(action: SecondHotkeyAction) -> &'static str {
    match action {
        SecondHotkeyAction::CopyAndClose => "copy_and_close",
        SecondHotkeyAction::TogglePause => "toggle_pause",
        SecondHotkeyAction::HideWindow => "hide_window",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_booleans_and_hotkey_actions() {
        assert!(parse_bool("on").unwrap());
        assert!(!parse_bool("FALSE").unwrap());
        assert!(parse_bool("maybe").is_err());

        assert_eq!(
            parse_second_hotkey("copy-and-close").unwrap(),
            SecondHotkeyAction::CopyAndClose
        );
        assert_eq!(
            parse_second_hotkey("toggle_pause").unwrap(),
            SecondHotkeyAction::TogglePause
        );
        assert_eq!(
            parse_second_hotkey("hide").unwrap(),
            SecondHotkeyAction::HideWindow
        );
        assert!(parse_second_hotkey("bogus").is_err());
    }

    #[test]
    fn applies_settings_and_validates_ranges() {
        let mut cfg = AppConfig::default();
        let dummy_dir = PathBuf::from(".");

        apply_setting(&mut cfg, "language", "sv", &dummy_dir).unwrap();
        assert_eq!(cfg.language, "sv");

        apply_setting(&mut cfg, "gpu", "off", &dummy_dir).unwrap();
        assert!(!cfg.use_gpu);

        apply_setting(&mut cfg, "threads", "6", &dummy_dir).unwrap();
        assert_eq!(cfg.cpu_threads, 6);

        apply_setting(&mut cfg, "second-hotkey", "toggle_pause", &dummy_dir).unwrap();
        assert_eq!(cfg.second_hotkey_action, SecondHotkeyAction::TogglePause);

        apply_setting(&mut cfg, "clear-on-open", "false", &dummy_dir).unwrap();
        assert!(!cfg.clear_on_open);

        apply_setting(&mut cfg, "prompt", "Rust, whisper.cpp", &dummy_dir).unwrap();
        assert_eq!(cfg.initial_prompt, "Rust, whisper.cpp");

        assert!(apply_setting(&mut cfg, "threads", "0", &dummy_dir).is_err());
        assert!(apply_setting(&mut cfg, "unknown", "x", &dummy_dir).is_err());
    }
}
