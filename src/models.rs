//! Whisper model catalog, local `models/` folder scanner, and CLI model downloader.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct ModelCatalogEntry {
    pub filename: &'static str,
    pub label: &'static str,
    pub approx_size_mb: u32,
    pub approx_vram_mb: u32,
    pub english_only: bool,
    pub description: &'static str,
    pub download_url: &'static str,
}

/// Curated models optimized for an NVIDIA 4 GB VRAM GPU (T1200) from fastest to highest quality.
pub const MODEL_CATALOG: &[ModelCatalogEntry] = &[
    ModelCatalogEntry {
        filename: "ggml-base.en.bin",
        label: "Base (English) — Default, Ultra-Fast",
        approx_size_mb: 142,
        approx_vram_mb: 210,
        english_only: true,
        description: "Lowest latency (~40ms on GPU), great for everyday English dictation.",
        download_url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.en.bin",
    },
    ModelCatalogEntry {
        filename: "ggml-small.en.bin",
        label: "Small (English) — High Accuracy",
        approx_size_mb: 466,
        approx_vram_mb: 580,
        english_only: true,
        description: "Sharper punctuation & technical jargon recognition for English.",
        download_url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en.bin",
    },
    ModelCatalogEntry {
        filename: "ggml-small.en-q8_0.bin",
        label: "Small Q8_0 (English) — Compact & Sharp",
        approx_size_mb: 252,
        approx_vram_mb: 340,
        english_only: true,
        description: "8-bit quantized Small English: near-identical quality at half the VRAM.",
        download_url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en-q8_0.bin",
    },
    ModelCatalogEntry {
        filename: "ggml-small-q8_0.bin",
        label: "Small Q8_0 (Multilingual)",
        approx_size_mb: 252,
        approx_vram_mb: 350,
        english_only: false,
        description: "Fast multilingual dictation (English, Swedish, German, Spanish, etc.).",
        download_url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small-q8_0.bin",
    },
    ModelCatalogEntry {
        filename: "ggml-medium-q5_0.bin",
        label: "Medium Q5_0 (Multilingual)",
        approx_size_mb: 515,
        approx_vram_mb: 680,
        english_only: false,
        description: "Strong multilingual accuracy while keeping VRAM under 700 MB.",
        download_url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-medium-q5_0.bin",
    },
    ModelCatalogEntry {
        filename: "ggml-large-v3-turbo-q5_0.bin",
        label: "Large-v3-Turbo Q5_0 (Multilingual Sweet Spot)",
        approx_size_mb: 547,
        approx_vram_mb: 750,
        english_only: false,
        description: "Best accuracy-to-speed ratio on 4 GB VRAM GPUs across 99 languages.",
        download_url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
    },
    ModelCatalogEntry {
        filename: "ggml-large-v3-turbo-q8_0.bin",
        label: "Large-v3-Turbo Q8_0 (Multilingual Max Quality)",
        approx_size_mb: 834,
        approx_vram_mb: 1050,
        english_only: false,
        description: "Near-lossless Large-v3-Turbo (~1 GB VRAM on your 4 GB T1200).",
        download_url:
            "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q8_0.bin",
    },
];

#[derive(Debug, Clone)]
pub struct AvailableModel {
    pub filename: String,
    pub label: String,
    pub description: String,
    pub approx_size_mb: u32,
    pub approx_vram_mb: u32,
    pub english_only: bool,
    pub installed: bool,
    pub download_url: Option<&'static str>,
}

/// Lists all curated catalog models (marking which ones exist on disk) plus any custom `.bin`
/// files the user manually dropped into `models/`.
pub fn discover_models(models_dir: &Path) -> Vec<AvailableModel> {
    let mut list = Vec::new();

    for entry in MODEL_CATALOG {
        let installed = models_dir.join(entry.filename).is_file();
        list.push(AvailableModel {
            filename: entry.filename.to_string(),
            label: entry.label.to_string(),
            description: entry.description.to_string(),
            approx_size_mb: entry.approx_size_mb,
            approx_vram_mb: entry.approx_vram_mb,
            english_only: entry.english_only,
            installed,
            download_url: Some(entry.download_url),
        });
    }

    if let Ok(read_dir) = fs::read_dir(models_dir) {
        for item in read_dir.flatten() {
            let path = item.path();
            if path.extension().and_then(|s| s.to_str()) != Some("bin") {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if list.iter().any(|m| m.filename.eq_ignore_ascii_case(fname)) {
                continue;
            }
            let size_mb = item
                .metadata()
                .map(|m| (m.len() / (1024 * 1024)) as u32)
                .unwrap_or(0);
            let english_only = fname.contains(".en");
            list.push(AvailableModel {
                filename: fname.to_string(),
                label: format!("Custom: {fname}"),
                description: "Custom local GGML Whisper model in models/ directory.".to_string(),
                approx_size_mb: size_mb,
                approx_vram_mb: size_mb.saturating_add(80),
                english_only,
                installed: true,
                download_url: None,
            });
        }
    }

    list
}

/// Returns the short CLI name of a model filename (e.g. `ggml-small.en.bin` -> `small.en`).
pub fn short_model_name(filename: &str) -> &str {
    filename
        .trim_start_matches("ggml-")
        .trim_end_matches(".bin")
}

/// Finds a curated catalog entry matching either its full filename or shorthand name
/// (e.g. `small.en`, `ggml-small.en.bin`, `large-v3-turbo-q5_0`).
pub fn find_catalog_entry(query: &str) -> Option<&'static ModelCatalogEntry> {
    let q = query.trim();
    MODEL_CATALOG.iter().find(|entry| {
        entry.filename.eq_ignore_ascii_case(q)
            || short_model_name(entry.filename).eq_ignore_ascii_case(q)
    })
}

/// Resolves a user-provided model name or shorthand to an installed filename in `models_dir`.
pub fn resolve_installed_model(models_dir: &Path, query: &str) -> Option<String> {
    let q = query.trim();
    discover_models(models_dir)
        .into_iter()
        .find(|m| {
            m.installed
                && (m.filename.eq_ignore_ascii_case(q)
                    || short_model_name(&m.filename).eq_ignore_ascii_case(q))
        })
        .map(|m| m.filename)
}

/// Downloads a catalog model synchronously to `<filename>.part` and renames atomically upon
/// completion, calling `on_progress(downloaded_bytes, total_bytes)` periodically.
pub fn download_model(
    entry: &ModelCatalogEntry,
    models_dir: &Path,
    mut on_progress: impl FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    fs::create_dir_all(models_dir).map_err(|e| format!("Cannot create models dir: {e}"))?;

    let part_path = models_dir.join(format!("{}.part", entry.filename));
    let final_path = models_dir.join(entry.filename);

    let resp = ureq::get(entry.download_url)
        .set("User-Agent", "lala-whisper/0.1")
        .call()
        .map_err(|e| format!("Download request failed: {e}"))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|h| h.parse::<u64>().ok());

    let mut reader = resp.into_reader();
    let mut file = File::create(&part_path)
        .map_err(|e| format!("Failed to open {}: {e}", part_path.display()))?;

    let mut buf = vec![0u8; 128 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_report: u64 = 0;

    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if let Err(e) = file.write_all(&buf[..n]) {
                    let _ = fs::remove_file(&part_path);
                    return Err(format!("Disk write error: {e}"));
                }
                downloaded += n as u64;
                if downloaded - last_report >= 512 * 1024 {
                    last_report = downloaded;
                    on_progress(downloaded, total_bytes);
                }
            }
            Err(e) => {
                let _ = fs::remove_file(&part_path);
                return Err(format!("Network read error: {e}"));
            }
        }
    }

    on_progress(downloaded, total_bytes);
    drop(file);
    fs::rename(&part_path, &final_path)
        .map_err(|e| format!("Failed to finalize model file: {e}"))?;

    Ok(final_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_have_valid_metadata() {
        assert!(!MODEL_CATALOG.is_empty());
        for entry in MODEL_CATALOG {
            assert!(entry.filename.ends_with(".bin"));
            assert!(entry.download_url.starts_with("https://huggingface.co/"));
            assert!(entry.approx_vram_mb < 4096);
        }
    }

    #[test]
    fn resolves_catalog_by_shorthand_and_filename() {
        let by_short = find_catalog_entry("small.en").expect("find by shorthand");
        assert_eq!(by_short.filename, "ggml-small.en.bin");

        let by_full = find_catalog_entry("ggml-large-v3-turbo-q5_0.bin").expect("find by filename");
        assert_eq!(short_model_name(by_full.filename), "large-v3-turbo-q5_0");
    }
}
