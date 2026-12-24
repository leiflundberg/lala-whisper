//! Safe dynamic FFI bindings to `whisper.dll` (`ggml-org/whisper.cpp` b5907 C ABI).
//!
//! Struct definitions match `vendor/whisper.h` byte-for-byte on x86_64 Windows.

use libloading::Library;
use std::ffi::{c_char, c_float, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};

pub const WHISPER_SAMPLE_RATE: u32 = 16_000;

#[repr(C)]
pub struct WhisperContext {
    _private: [u8; 0],
}

#[repr(C)]
pub struct WhisperState {
    _private: [u8; 0],
}

pub type WhisperToken = i32;

#[repr(C)]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum WhisperAlignmentHeadsPreset {
    None = 0,
    NTopMost = 1,
    Custom = 2,
    TinyEn = 3,
    Tiny = 4,
    BaseEn = 5,
    Base = 6,
    SmallEn = 7,
    Small = 8,
    MediumEn = 9,
    Medium = 10,
    LargeV1 = 11,
    LargeV2 = 12,
    LargeV3 = 13,
    LargeV3Turbo = 14,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct WhisperAhead {
    pub n_text_layer: c_int,
    pub n_head: c_int,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct WhisperAheads {
    pub n_heads: usize,
    pub heads: *const WhisperAhead,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct WhisperContextParams {
    pub use_gpu: bool,
    pub flash_attn: bool,
    pub gpu_device: c_int,

    pub dtw_token_timestamps: bool,
    pub dtw_aheads_preset: WhisperAlignmentHeadsPreset,
    pub dtw_n_top: c_int,
    pub dtw_aheads: WhisperAheads,
    pub dtw_mem_size: usize,
}

#[repr(C)]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum WhisperSamplingStrategy {
    Greedy = 0,
    BeamSearch = 1,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct WhisperGreedyParams {
    pub best_of: c_int,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct WhisperBeamSearchParams {
    pub beam_size: c_int,
    pub patience: c_float,
}

#[repr(C)]
#[derive(Debug, Copy, Clone)]
pub struct WhisperVadParams {
    pub threshold: c_float,
    pub min_speech_duration_ms: c_int,
    pub min_silence_duration_ms: c_int,
    pub max_speech_duration_s: c_float,
    pub speech_pad_ms: c_int,
    pub samples_overlap: c_float,
}

#[repr(C)]
#[derive(Copy, Clone)]
pub struct WhisperFullParams {
    pub strategy: WhisperSamplingStrategy,

    pub n_threads: c_int,
    pub n_max_text_ctx: c_int,
    pub offset_ms: c_int,
    pub duration_ms: c_int,

    pub translate: bool,
    pub no_context: bool,
    pub no_timestamps: bool,
    pub single_segment: bool,
    pub print_special: bool,
    pub print_progress: bool,
    pub print_realtime: bool,
    pub print_timestamps: bool,

    pub token_timestamps: bool,
    pub thold_pt: c_float,
    pub thold_ptsum: c_float,
    pub max_len: c_int,
    pub split_on_word: bool,
    pub max_tokens: c_int,

    pub debug_mode: bool,
    pub audio_ctx: c_int,

    pub tdrz_enable: bool,

    pub suppress_regex: *const c_char,

    pub initial_prompt: *const c_char,
    pub carry_initial_prompt: bool,
    pub prompt_tokens: *const WhisperToken,
    pub prompt_n_tokens: c_int,

    pub language: *const c_char,
    pub detect_language: bool,

    pub suppress_blank: bool,
    pub suppress_nst: bool,

    pub temperature: c_float,
    pub max_initial_ts: c_float,
    pub length_penalty: c_float,

    pub temperature_inc: c_float,
    pub entropy_thold: c_float,
    pub logprob_thold: c_float,
    pub no_speech_thold: c_float,

    pub greedy: WhisperGreedyParams,
    pub beam_search: WhisperBeamSearchParams,

    pub new_segment_callback:
        Option<unsafe extern "C" fn(*mut WhisperContext, *mut WhisperState, c_int, *mut c_void)>,
    pub new_segment_callback_user_data: *mut c_void,

    pub progress_callback:
        Option<unsafe extern "C" fn(*mut WhisperContext, *mut WhisperState, c_int, *mut c_void)>,
    pub progress_callback_user_data: *mut c_void,

    pub encoder_begin_callback:
        Option<unsafe extern "C" fn(*mut WhisperContext, *mut WhisperState, *mut c_void) -> bool>,
    pub encoder_begin_callback_user_data: *mut c_void,

    pub abort_callback: Option<unsafe extern "C" fn(*mut c_void) -> bool>,
    pub abort_callback_user_data: *mut c_void,

    pub logits_filter_callback: Option<
        unsafe extern "C" fn(
            *mut WhisperContext,
            *mut WhisperState,
            *const c_void,
            c_int,
            *mut c_float,
            *mut c_void,
        ),
    >,
    pub logits_filter_callback_user_data: *mut c_void,

    pub grammar_rules: *const *const c_void,
    pub n_grammar_rules: usize,
    pub i_start_rule: usize,
    pub grammar_penalty: c_float,

    pub vad: bool,
    pub vad_model_path: *const c_char,
    pub vad_params: WhisperVadParams,
}

type FnWhisperVersion = unsafe extern "C" fn() -> *const c_char;
type FnWhisperPrintSystemInfo = unsafe extern "C" fn() -> *const c_char;
type FnWhisperLogSet = unsafe extern "C" fn(
    Option<unsafe extern "C" fn(c_int, *const c_char, *mut c_void)>,
    *mut c_void,
);
type FnWhisperContextDefaultParamsByRef = unsafe extern "C" fn() -> *mut WhisperContextParams;
type FnWhisperFreeContextParams = unsafe extern "C" fn(*mut WhisperContextParams);
type FnWhisperInitFromFileWithParams =
    unsafe extern "C" fn(*const c_char, WhisperContextParams) -> *mut WhisperContext;
type FnWhisperFree = unsafe extern "C" fn(*mut WhisperContext);
type FnWhisperIsMultilingual = unsafe extern "C" fn(*mut WhisperContext) -> c_int;
type FnWhisperFullDefaultParamsByRef =
    unsafe extern "C" fn(WhisperSamplingStrategy) -> *mut WhisperFullParams;
type FnWhisperFreeParams = unsafe extern "C" fn(*mut WhisperFullParams);
type FnWhisperFull =
    unsafe extern "C" fn(*mut WhisperContext, WhisperFullParams, *const c_float, c_int) -> c_int;
type FnWhisperFullNSegments = unsafe extern "C" fn(*mut WhisperContext) -> c_int;
type FnWhisperFullGetSegmentText =
    unsafe extern "C" fn(*mut WhisperContext, c_int) -> *const c_char;
type FnWhisperFullGetSegmentT0 = unsafe extern "C" fn(*mut WhisperContext, c_int) -> i64;
type FnWhisperFullGetSegmentT1 = unsafe extern "C" fn(*mut WhisperContext, c_int) -> i64;
type FnWhisperFullGetSegmentNoSpeechProb =
    unsafe extern "C" fn(*mut WhisperContext, c_int) -> c_float;

type FnGgmlBackendLoadAllFromPath = unsafe extern "C" fn(*const c_char);
type FnGgmlBackendDevByType = unsafe extern "C" fn(c_int) -> *mut c_void;
type FnGgmlBackendDevDescription = unsafe extern "C" fn(*mut c_void) -> *const c_char;
type FnGgmlBackendDevName = unsafe extern "C" fn(*mut c_void) -> *const c_char;

const GGML_BACKEND_DEVICE_TYPE_GPU: c_int = 1;

unsafe extern "C" fn silent_log_callback(
    _level: c_int,
    _text: *const c_char,
    _user_data: *mut c_void,
) {
    // Suppress noisy ggml console spam in GUI daemon mode.
}

/// Dynamically loaded `whisper.dll` + `ggml.dll` API table.
pub struct WhisperLib {
    _ggml_base_lib: Option<Library>,
    _ggml_lib: Option<Library>,
    _lib: Library,
    gpu_device_desc: Option<String>,
    fn_version: FnWhisperVersion,
    fn_system_info: FnWhisperPrintSystemInfo,
    fn_context_default_params_by_ref: FnWhisperContextDefaultParamsByRef,
    fn_free_context_params: FnWhisperFreeContextParams,
    fn_init_from_file_with_params: FnWhisperInitFromFileWithParams,
    fn_free: FnWhisperFree,
    fn_is_multilingual: FnWhisperIsMultilingual,
    fn_full_default_params_by_ref: FnWhisperFullDefaultParamsByRef,
    fn_free_params: FnWhisperFreeParams,
    fn_full: FnWhisperFull,
    fn_full_n_segments: FnWhisperFullNSegments,
    fn_full_get_segment_text: FnWhisperFullGetSegmentText,
    fn_full_get_segment_t0: FnWhisperFullGetSegmentT0,
    fn_full_get_segment_t1: FnWhisperFullGetSegmentT1,
    fn_full_get_segment_no_speech_prob: FnWhisperFullGetSegmentNoSpeechProb,
}

impl WhisperLib {
    /// Loads `whisper.dll` from `runtime_dir` after configuring the Windows DLL search directory
    /// so sibling `ggml-cuda.dll`, `cublas64_12.dll`, and `cudart64_12.dll` load cleanly.
    pub fn load(runtime_dir: &Path) -> Result<Self, String> {
        lala_whisper::win32::set_dll_search_dir(runtime_dir);

        let dll_path: PathBuf = runtime_dir.join("whisper.dll");
        if !dll_path.exists() {
            return Err(format!("whisper.dll not found at {}", dll_path.display()));
        }

        unsafe {
            // Load `ggml.dll` first and dynamically register all backend plugins (`ggml-cuda.dll`
            // and `ggml-cpu-*.dll`) from `runtime_dir` regardless of process CWD.
            let ggml_base_path = runtime_dir.join("ggml-base.dll");
            let ggml_base_lib = if ggml_base_path.exists() {
                Some(
                    Library::new(&ggml_base_path)
                        .map_err(|e| format!("Failed to load {}: {e}", ggml_base_path.display()))?,
                )
            } else {
                None
            };

            let ggml_dll_path = runtime_dir.join("ggml.dll");
            let mut gpu_device_desc = None;
            let ggml_lib = if ggml_dll_path.exists() {
                let glib = Library::new(&ggml_dll_path)
                    .map_err(|e| format!("Failed to load {}: {e}", ggml_dll_path.display()))?;
                if let Ok(load_all) =
                    glib.get::<FnGgmlBackendLoadAllFromPath>(b"ggml_backend_load_all_from_path\0")
                {
                    if let Some(dir_str) = runtime_dir.to_str() {
                        if let Ok(c_dir) = CString::new(dir_str) {
                            load_all(c_dir.as_ptr());
                        }
                    }
                }
                if let (Ok(dev_by_type), Some(ref base_lib)) = (
                    glib.get::<FnGgmlBackendDevByType>(b"ggml_backend_dev_by_type\0"),
                    &ggml_base_lib,
                ) {
                    if let (Ok(dev_desc), Ok(dev_name)) = (
                        base_lib
                            .get::<FnGgmlBackendDevDescription>(b"ggml_backend_dev_description\0"),
                        base_lib.get::<FnGgmlBackendDevName>(b"ggml_backend_dev_name\0"),
                    ) {
                        let dev = dev_by_type(GGML_BACKEND_DEVICE_TYPE_GPU);
                        if !dev.is_null() {
                            let name_ptr = dev_name(dev);
                            let desc_ptr = dev_desc(dev);
                            let name = if name_ptr.is_null() {
                                String::new()
                            } else {
                                CStr::from_ptr(name_ptr).to_string_lossy().into_owned()
                            };
                            let desc = if desc_ptr.is_null() {
                                String::new()
                            } else {
                                CStr::from_ptr(desc_ptr).to_string_lossy().into_owned()
                            };
                            gpu_device_desc = Some(format!("{name}: {desc}").trim().to_string());
                        }
                    }
                }
                Some(glib)
            } else {
                None
            };

            let lib = Library::new(&dll_path)
                .map_err(|e| format!("Failed to load {}: {e}", dll_path.display()))?;

            if let Ok(log_set) = lib.get::<FnWhisperLogSet>(b"whisper_log_set\0") {
                log_set(Some(silent_log_callback), std::ptr::null_mut());
            }

            let fn_version = *lib
                .get::<FnWhisperVersion>(b"whisper_version\0")
                .map_err(|e| format!("Missing whisper_version: {e}"))?;
            let fn_system_info = *lib
                .get::<FnWhisperPrintSystemInfo>(b"whisper_print_system_info\0")
                .map_err(|e| format!("Missing whisper_print_system_info: {e}"))?;
            let fn_context_default_params_by_ref = *lib
                .get::<FnWhisperContextDefaultParamsByRef>(
                    b"whisper_context_default_params_by_ref\0",
                )
                .map_err(|e| format!("Missing whisper_context_default_params_by_ref: {e}"))?;
            let fn_free_context_params = *lib
                .get::<FnWhisperFreeContextParams>(b"whisper_free_context_params\0")
                .map_err(|e| format!("Missing whisper_free_context_params: {e}"))?;
            let fn_init_from_file_with_params = *lib
                .get::<FnWhisperInitFromFileWithParams>(b"whisper_init_from_file_with_params\0")
                .map_err(|e| format!("Missing whisper_init_from_file_with_params: {e}"))?;
            let fn_free = *lib
                .get::<FnWhisperFree>(b"whisper_free\0")
                .map_err(|e| format!("Missing whisper_free: {e}"))?;
            let fn_is_multilingual = *lib
                .get::<FnWhisperIsMultilingual>(b"whisper_is_multilingual\0")
                .map_err(|e| format!("Missing whisper_is_multilingual: {e}"))?;
            let fn_full_default_params_by_ref = *lib
                .get::<FnWhisperFullDefaultParamsByRef>(b"whisper_full_default_params_by_ref\0")
                .map_err(|e| format!("Missing whisper_full_default_params_by_ref: {e}"))?;
            let fn_free_params = *lib
                .get::<FnWhisperFreeParams>(b"whisper_free_params\0")
                .map_err(|e| format!("Missing whisper_free_params: {e}"))?;
            let fn_full = *lib
                .get::<FnWhisperFull>(b"whisper_full\0")
                .map_err(|e| format!("Missing whisper_full: {e}"))?;
            let fn_full_n_segments = *lib
                .get::<FnWhisperFullNSegments>(b"whisper_full_n_segments\0")
                .map_err(|e| format!("Missing whisper_full_n_segments: {e}"))?;
            let fn_full_get_segment_text = *lib
                .get::<FnWhisperFullGetSegmentText>(b"whisper_full_get_segment_text\0")
                .map_err(|e| format!("Missing whisper_full_get_segment_text: {e}"))?;
            let fn_full_get_segment_t0 = *lib
                .get::<FnWhisperFullGetSegmentT0>(b"whisper_full_get_segment_t0\0")
                .map_err(|e| format!("Missing whisper_full_get_segment_t0: {e}"))?;
            let fn_full_get_segment_t1 = *lib
                .get::<FnWhisperFullGetSegmentT1>(b"whisper_full_get_segment_t1\0")
                .map_err(|e| format!("Missing whisper_full_get_segment_t1: {e}"))?;
            let fn_full_get_segment_no_speech_prob = *lib
                .get::<FnWhisperFullGetSegmentNoSpeechProb>(
                    b"whisper_full_get_segment_no_speech_prob\0",
                )
                .map_err(|e| format!("Missing whisper_full_get_segment_no_speech_prob: {e}"))?;

            Ok(Self {
                _ggml_base_lib: ggml_base_lib,
                _ggml_lib: ggml_lib,
                _lib: lib,
                gpu_device_desc,
                fn_version,
                fn_system_info,
                fn_context_default_params_by_ref,
                fn_free_context_params,
                fn_init_from_file_with_params,
                fn_free,
                fn_is_multilingual,
                fn_full_default_params_by_ref,
                fn_free_params,
                fn_full,
                fn_full_n_segments,
                fn_full_get_segment_text,
                fn_full_get_segment_t0,
                fn_full_get_segment_t1,
                fn_full_get_segment_no_speech_prob,
            })
        }
    }

    pub fn version(&self) -> String {
        unsafe {
            let ptr = (self.fn_version)();
            if ptr.is_null() {
                "unknown".to_string()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn gpu_device_description(&self) -> Option<&str> {
        self.gpu_device_desc.as_deref()
    }

    pub fn system_info(&self) -> String {
        unsafe {
            let ptr = (self.fn_system_info)();
            if ptr.is_null() {
                String::new()
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn default_context_params(&self) -> WhisperContextParams {
        unsafe {
            let ptr = (self.fn_context_default_params_by_ref)();
            assert!(
                !ptr.is_null(),
                "whisper_context_default_params_by_ref returned null"
            );
            let params = *ptr;
            (self.fn_free_context_params)(ptr);
            params
        }
    }

    pub fn default_full_params(&self, strategy: WhisperSamplingStrategy) -> WhisperFullParams {
        unsafe {
            let ptr = (self.fn_full_default_params_by_ref)(strategy);
            assert!(
                !ptr.is_null(),
                "whisper_full_default_params_by_ref returned null"
            );
            let params = *ptr;
            (self.fn_free_params)(ptr);
            params
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedSegment {
    pub text: String,
    /// End timestamp in centiseconds (10 ms units).
    pub t1_cs: i64,
    pub no_speech_prob: f32,
}

/// Safe RAII wrapper around `whisper_context *`, keeping a Whisper model resident in VRAM.
pub struct LoadedWhisperModel<'a> {
    lib: &'a WhisperLib,
    ctx: *mut WhisperContext,
    pub is_multilingual: bool,
    #[cfg_attr(not(test), allow(dead_code))]
    pub using_gpu: bool,
}

// `whisper_context` is safe to own and invoke exclusively from the dedicated inference worker thread.
unsafe impl Send for LoadedWhisperModel<'_> {}

impl<'a> LoadedWhisperModel<'a> {
    pub fn load(lib: &'a WhisperLib, model_path: &Path, prefer_gpu: bool) -> Result<Self, String> {
        if !model_path.exists() {
            return Err(format!(
                "Model file does not exist: {}",
                model_path.display()
            ));
        }
        let path_str = model_path
            .to_str()
            .ok_or_else(|| "Model path contains non-UTF8 characters".to_string())?;
        let c_path = CString::new(path_str).map_err(|e| format!("Invalid model path: {e}"))?;

        let mut cparams = lib.default_context_params();
        cparams.use_gpu = prefer_gpu;
        cparams.flash_attn = prefer_gpu;
        cparams.gpu_device = 0;

        let mut using_gpu = prefer_gpu;
        let mut ctx = unsafe { (lib.fn_init_from_file_with_params)(c_path.as_ptr(), cparams) };

        if ctx.is_null() && prefer_gpu {
            // Automatic fallback to CPU if CUDA initialization fails for any reason.
            cparams.use_gpu = false;
            cparams.flash_attn = false;
            using_gpu = false;
            ctx = unsafe { (lib.fn_init_from_file_with_params)(c_path.as_ptr(), cparams) };
        }

        if ctx.is_null() {
            return Err(format!(
                "whisper.cpp failed to load model from {}",
                model_path.display()
            ));
        }

        let is_multilingual = unsafe { (lib.fn_is_multilingual)(ctx) != 0 };

        Ok(Self {
            lib,
            ctx,
            is_multilingual,
            using_gpu,
        })
    }

    pub fn transcribe(
        &mut self,
        samples_16k: &[f32],
        language: Option<&str>,
        n_threads: i32,
        initial_prompt: Option<&str>,
    ) -> Result<Vec<DecodedSegment>, String> {
        if samples_16k.is_empty() {
            return Ok(Vec::new());
        }

        let mut params = self
            .lib
            .default_full_params(WhisperSamplingStrategy::Greedy);
        params.n_threads = n_threads.max(1);
        params.translate = false;
        params.no_context = initial_prompt.is_none();
        params.no_timestamps = false;
        params.single_segment = false;
        params.print_special = false;
        params.print_progress = false;
        params.print_realtime = false;
        params.print_timestamps = false;
        params.suppress_blank = true;
        params.suppress_nst = true;
        params.temperature = 0.0;
        params.temperature_inc = 0.0;
        params.greedy.best_of = 1;

        let lang_cstr = match language {
            Some(l) if !l.is_empty() && l != "auto" => {
                Some(CString::new(l).map_err(|e| format!("Invalid language code: {e}"))?)
            }
            _ => None,
        };

        if !self.is_multilingual {
            // English-only models must always decode with "en".
            params.language = c"en".as_ptr();
            params.detect_language = false;
        } else if let Some(ref c_lang) = lang_cstr {
            params.language = c_lang.as_ptr();
            params.detect_language = false;
        } else {
            params.language = std::ptr::null();
            params.detect_language = false;
        }

        let prompt_cstr = match initial_prompt {
            Some(p) if !p.trim().is_empty() => CString::new(p.trim()).ok(),
            _ => None,
        };
        if let Some(ref c_prompt) = prompt_cstr {
            params.initial_prompt = c_prompt.as_ptr();
        }

        let rc = unsafe {
            (self.lib.fn_full)(
                self.ctx,
                params,
                samples_16k.as_ptr(),
                samples_16k.len() as c_int,
            )
        };
        if rc != 0 {
            return Err(format!("whisper_full returned error code {rc}"));
        }

        let n_segments = unsafe { (self.lib.fn_full_n_segments)(self.ctx) };
        let mut out = Vec::with_capacity(n_segments.max(0) as usize);

        for i in 0..n_segments {
            let text_ptr = unsafe { (self.lib.fn_full_get_segment_text)(self.ctx, i) };
            if text_ptr.is_null() {
                continue;
            }
            let text = unsafe { CStr::from_ptr(text_ptr).to_string_lossy().into_owned() };
            let _t0_cs = unsafe { (self.lib.fn_full_get_segment_t0)(self.ctx, i) };
            let t1_cs = unsafe { (self.lib.fn_full_get_segment_t1)(self.ctx, i) };
            let no_speech_prob =
                unsafe { (self.lib.fn_full_get_segment_no_speech_prob)(self.ctx, i) };

            out.push(DecodedSegment {
                text,
                t1_cs,
                no_speech_prob,
            });
        }

        Ok(out)
    }
}

impl Drop for LoadedWhisperModel<'_> {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe {
                (self.lib.fn_free)(self.ctx);
            }
            self.ctx = std::ptr::null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lala_whisper::config::{models_dir, runtime_dir};

    #[test]
    fn abi_layout_and_cuda_backend_smoke_test() {
        let r_dir = runtime_dir();
        let lib = WhisperLib::load(&r_dir).expect("load whisper.dll + ggml.dll");

        let ver = lib.version();
        assert!(!ver.is_empty(), "whisper_version should be non-empty");

        // Verify CUDA GPU device discovery on this machine's NVIDIA GPU
        let gpu_desc = lib
            .gpu_device_description()
            .expect("Expected ggml-cuda.dll to detect NVIDIA CUDA GPU");
        println!("Detected GPU backend: {gpu_desc} (whisper.cpp {ver})");
        assert!(
            gpu_desc.contains("CUDA") || gpu_desc.contains("NVIDIA"),
            "Unexpected GPU description: {gpu_desc}"
        );

        // Verify WhisperContextParams ABI alignment
        let cparams = lib.default_context_params();
        assert!(cparams.use_gpu);

        // Verify WhisperFullParams ABI alignment all the way through the final `vad_params` struct!
        let fparams = lib.default_full_params(WhisperSamplingStrategy::Greedy);
        assert_eq!(fparams.strategy, WhisperSamplingStrategy::Greedy);
        assert!((fparams.temperature - 0.0).abs() < 1e-5);
        assert!((fparams.entropy_thold - 2.4).abs() < 1e-3);
        assert!((fparams.logprob_thold - (-1.0)).abs() < 1e-3);
        assert!((fparams.no_speech_thold - 0.6).abs() < 1e-3);
        assert!(!fparams.vad);
        assert!(
            (fparams.vad_params.threshold - 0.5).abs() < 1e-3,
            "vad_params.threshold mismatch ({}) indicates struct offset drift!",
            fparams.vad_params.threshold
        );

        // Smoke-test loading ggml-base.en.bin onto CUDA VRAM and running 1s inference
        let model_path = models_dir().join("ggml-base.en.bin");
        let mut model =
            LoadedWhisperModel::load(&lib, &model_path, true).expect("load base.en on GPU");
        assert!(model.using_gpu, "Model should be active on CUDA GPU");
        assert!(!model.is_multilingual, "base.en is English-only");

        let dummy_audio = vec![0.0_f32; WHISPER_SAMPLE_RATE as usize];
        let segs = model
            .transcribe(&dummy_audio, Some("en"), 4, None)
            .expect("GPU transcribe 1s silence");
        println!("1s silence produced {} raw segments", segs.len());
    }
}
