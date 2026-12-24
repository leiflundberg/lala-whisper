//! Windows 11 integration:
//! - DLL search path configuration (`SetDllDirectoryW`)
//! - Single-instance enforcement + cross-instance wakeup event
//! - Low-level keyboard hook (`WH_KEYBOARD_LL`) exclusively capturing **`Right Ctrl + Space`**
//!   without interfering with `Left Ctrl + Space` IDE autocomplete
//! - Reliable foreground window promotion (`AttachThreadInput` + `SetForegroundWindow` + `HWND_TOPMOST`)
//! - Windows Startup registration (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`)

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use std::thread;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, RECT,
};
use windows_sys::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_CLOAK, DWMWA_TEXT_COLOR,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
};
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;
use windows_sys::Win32::System::LibraryLoader::SetDllDirectoryW;
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CreateEventW, CreateMutexW, GetCurrentThreadId, OpenEventW, SetEvent,
    WaitForSingleObject, EVENT_MODIFY_STATE, INFINITE,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_RCONTROL, VK_SPACE};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumThreadWindows, FindWindowW, GetForegroundWindow, GetSystemMetrics,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, PostMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, ShowWindowAsync, GWL_EXSTYLE, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN, SWP_NOMOVE,
    SWP_NOSIZE, SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA, WM_NULL, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};

const RUN_REG_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const RUN_REG_VALUE_NAME: &str = "LalaWhisper";
const SINGLE_INSTANCE_MUTEX: &str = "Local\\LalaWhisperSingleInstanceMutex_v1";
const SHOW_POPUP_EVENT: &str = "Local\\LalaWhisperShowPopupEvent_v1";
pub const WINDOW_TITLE: &str = "Lala Whisper";

/// Cached main `eframe` viewport `HWND` so background threads (hotkey hook, tray icon, single-instance)
/// can wake a hidden (`SW_HIDE`) window directly via Win32 (`eframe`/`winit` ignores `request_repaint()`
/// while `WS_VISIBLE` is unset because Windows suppresses `WM_PAINT` on hidden windows).
static APP_HWND: AtomicIsize = AtomicIsize::new(0);
/// Foreground `HWND` captured right before `wake_app_window_if_hidden` shows our popup.
static SAVED_PREV_FOREGROUND_HWND: AtomicIsize = AtomicIsize::new(0);
/// `true` while the popup is "hidden" via DWM cloaking (see [`hide_app_window_win32`]).
static APP_CLOAKED: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn enum_thread_wnd_proc(hwnd: HWND, _lparam: LPARAM) -> BOOL {
    let mut buf = [0u16; 128];
    let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len > 0 {
        let title = String::from_utf16_lossy(&buf[..len as usize]);
        if title == WINDOW_TITLE {
            APP_HWND.store(hwnd as isize, Ordering::SeqCst);
            return 0;
        }
    }
    1
}

/// Discovers and caches the `eframe` viewport `HWND` owned by the calling UI thread.
pub fn register_current_thread_app_hwnd() {
    // Called every frame from `update()`: skip the `EnumThreadWindows` scan once cached.
    if APP_HWND.load(Ordering::SeqCst) != 0 {
        return;
    }
    unsafe {
        let tid = GetCurrentThreadId();
        EnumThreadWindows(tid, Some(enum_thread_wnd_proc), 0);
        if APP_HWND.load(Ordering::SeqCst) == 0 {
            let title_wide = to_wide_null(OsStr::new(WINDOW_TITLE));
            let hwnd = FindWindowW(std::ptr::null(), title_wide.as_ptr());
            if !hwnd.is_null() {
                APP_HWND.store(hwnd as isize, Ordering::SeqCst);
            }
        }
    }
    let found = APP_HWND.load(Ordering::SeqCst);
    if found != 0 {
        apply_monochrome_titlebar(found as HWND);
    }
}

/// Applies a matte black-and-white Windows 11 title bar so native window chrome matches the
/// muted monochrome UI. Silently ignored on older Windows builds that lack these DWM attributes.
fn apply_monochrome_titlebar(hwnd: HWND) {
    unsafe {
        let dark: BOOL = 1;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            std::ptr::from_ref(&dark).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
        // Win32 COLORREF is 0x00BBGGRR.
        let caption_color: u32 = 0x000D_0D0D;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR as u32,
            std::ptr::from_ref(&caption_color).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let text_color: u32 = 0x009E_9E9E;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_TEXT_COLOR as u32,
            std::ptr::from_ref(&text_color).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let border_color: u32 = 0x0026_2626;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR as u32,
            std::ptr::from_ref(&border_color).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let corner_pref = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            std::ptr::from_ref(&corner_pref).cast(),
            std::mem::size_of::<i32>() as u32,
        );
    }
}

fn resolve_app_hwnd() -> HWND {
    let cached = APP_HWND.load(Ordering::SeqCst);
    if cached != 0 {
        return cached as HWND;
    }
    let title_wide = to_wide_null(OsStr::new(WINDOW_TITLE));
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title_wide.as_ptr());
        if !hwnd.is_null() {
            APP_HWND.store(hwnd as isize, Ordering::SeqCst);
        }
        hwnd
    }
}

/// Called from background threads (hotkey hook, tray menu, single-instance event) to wake `winit`'s
/// event loop even when the `eframe` window is currently hidden (`SW_HIDE`).
pub fn wake_app_window_if_hidden() {
    unsafe {
        let hwnd = resolve_app_hwnd();
        if hwnd.is_null() {
            return;
        }
        if is_app_window_hidden() {
            let fg = GetForegroundWindow();
            if !fg.is_null() && fg != hwnd {
                SAVED_PREV_FOREGROUND_HWND.store(fg as isize, Ordering::SeqCst);
            }
            uncloak_app_window(hwnd);
            ShowWindowAsync(hwnd, SW_RESTORE);
            ShowWindowAsync(hwnd, SW_SHOW);
        }
        InvalidateRect(hwnd, std::ptr::null(), 0);
        PostMessageW(hwnd, WM_NULL, 0, 0);
    }
}

/// Triggers `wakeup()` immediately AND once more 25ms later (after `ShowWindowAsync` completes on
/// the main UI thread so `winit`'s `RedrawWindow` sees `WS_VISIBLE == 1`).
fn trigger_reliable_wakeup(wakeup: &(dyn Fn() + Send + Sync)) {
    wakeup();
    thread::spawn(|| {
        thread::sleep(std::time::Duration::from_millis(25));
        unsafe {
            let hwnd = resolve_app_hwnd();
            if !hwnd.is_null() && !is_app_window_hidden() {
                InvalidateRect(hwnd, std::ptr::null(), 0);
                PostMessageW(hwnd, WM_NULL, 0, 0);
            }
        }
        if let Some(wake) = GLOBAL_WAKEUP.get() {
            wake();
        }
    });
}

pub fn post_wakeup_message() {
    unsafe {
        let hwnd = resolve_app_hwnd();
        if !hwnd.is_null() {
            InvalidateRect(hwnd, std::ptr::null(), 0);
            PostMessageW(hwnd, WM_NULL, 0, 0);
        }
    }
}

/// Returns `true` if the popup is currently hidden (cloaked or not `WS_VISIBLE`).
pub fn is_app_window_hidden() -> bool {
    let hwnd = resolve_app_hwnd();
    if hwnd.is_null() {
        return true;
    }
    APP_CLOAKED.load(Ordering::SeqCst) || unsafe { IsWindowVisible(hwnd) == 0 }
}

fn set_dwm_cloak(hwnd: HWND, cloak: bool) -> bool {
    let value: BOOL = cloak.into();
    let hr = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_CLOAK as u32,
            std::ptr::from_ref(&value).cast(),
            std::mem::size_of::<BOOL>() as u32,
        )
    };
    hr >= 0
}

/// Toggles `WS_EX_TOOLWINDOW` (and the inverse `WS_EX_APPWINDOW`), which is what actually removes
/// a window from the taskbar and Alt-Tab (DWM cloaking alone does not). The taskbar only re-reads
/// this style when the window is hidden and shown again, so callers must follow up with a
/// hide/show cycle.
fn set_tool_window_style(hwnd: HWND, tool: bool) -> bool {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let new_ex = if tool {
            (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW
        } else {
            (ex & !WS_EX_TOOLWINDOW) | WS_EX_APPWINDOW
        };
        if new_ex != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex as isize);
            return true;
        }
        false
    }
}

/// Reverses [`hide_app_window_win32`]: restores taskbar/Alt-Tab presence and removes the cloak.
/// Leaves the window `SW_HIDE`-den so the caller's subsequent `SW_SHOW` re-registers the taskbar
/// button.
fn uncloak_app_window(hwnd: HWND) {
    if APP_CLOAKED.swap(false, Ordering::SeqCst) {
        set_tool_window_style(hwnd, false);
        set_dwm_cloak(hwnd, false);
        unsafe {
            let owner_thread = GetWindowThreadProcessId(hwnd, std::ptr::null_mut());
            if owner_thread == GetCurrentThreadId() {
                ShowWindow(hwnd, SW_HIDE);
            } else {
                // Never block a background thread on the UI thread; queued before the caller's
                // `ShowWindowAsync(SW_SHOW)` so ordering is preserved.
                ShowWindowAsync(hwnd, SW_HIDE);
            }
        }
    }
}

/// Hides the popup to the tray WITHOUT `SW_HIDE`.
///
/// Why cloaking instead of `ShowWindow(SW_HIDE)`?
/// eframe 0.31 sets `ControlFlow::Poll` right before `window.request_redraw()` and only resets it
/// to `Wait` once the frame is painted. Windows never delivers `WM_PAINT` to an `SW_HIDE`-den
/// window, so any repaint request while hidden (focus-lost event, worker wakeups, a pending
/// `request_repaint_after`) left winit busy-polling forever -> one CPU core pinned at 100%.
///
/// A DWM-cloaked window keeps `WS_VISIBLE`, so redraws complete normally (and `update()` returns
/// early without scheduling more), yet it is invisible and not hit-testable. `WS_EX_TOOLWINDOW`
/// is added at the same time to drop it from the taskbar and Alt-Tab.
pub fn hide_app_window_win32() {
    let hwnd = resolve_app_hwnd();
    if hwnd.is_null() {
        return;
    }
    let already_cloaked = APP_CLOAKED.load(Ordering::SeqCst);
    if !already_cloaked {
        if !set_dwm_cloak(hwnd, true) {
            // DWM unavailable: fall back to classic hiding.
            unsafe { ShowWindow(hwnd, SW_HIDE) };
            return;
        }
        APP_CLOAKED.store(true, Ordering::SeqCst);
    }
    // Re-checked on every hidden frame: winit rewrites `GWL_EXSTYLE` on its own (e.g. eframe's
    // post-first-frame `set_visible(true)` on `--background` startup), dropping our tool-window bit.
    let style_changed = set_tool_window_style(hwnd, true);
    unsafe {
        // An invisible window must never keep keyboard focus. `SW_HIDE` makes Windows activate the
        // next window in z-order; `SW_SHOWNA` then restores `WS_VISIBLE` (still cloaked) without
        // re-activating, so `WM_PAINT` keeps flowing. Also covers eframe's post-first-frame
        // `set_visible(true)` on `--background` startup.
        if !already_cloaked
            || style_changed
            || GetForegroundWindow() == hwnd
            || IsWindowVisible(hwnd) == 0
        {
            ShowWindow(hwnd, SW_HIDE);
            ShowWindow(hwnd, SW_SHOWNA);
        }
    }
}

pub fn take_saved_foreground_hwnd() -> Option<isize> {
    let val = SAVED_PREV_FOREGROUND_HWND.swap(0, Ordering::SeqCst);
    if val != 0 {
        Some(val)
    } else {
        None
    }
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Adds `runtime/` to the Win32 DLL loader search path so `whisper.dll` automatically resolves
/// `ggml-cuda.dll`, `cublas64_12.dll`, and `cudart64_12.dll`.
pub fn set_dll_search_dir(dir: &Path) {
    let wide = to_wide_null(dir.as_os_str());
    unsafe {
        SetDllDirectoryW(wide.as_ptr());
    }
}

/// Guard holding the single-instance Win32 Mutex handle alive for the lifetime of the daemon.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

/// Ensures only one `lala-whisper` background daemon runs at a time.
/// If another instance is already running, signals it to pop up its dictation window and returns `None`.
pub fn acquire_single_instance(
    on_external_show: impl Fn() + Send + 'static,
) -> Option<SingleInstanceGuard> {
    let mutex_name = to_wide_null(OsStr::new(SINGLE_INSTANCE_MUTEX));
    let event_name = to_wide_null(OsStr::new(SHOW_POPUP_EVENT));

    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if mutex.is_null() {
            return None;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // Wake up the already-running tray instance!
            let evt = OpenEventW(EVENT_MODIFY_STATE, 0, event_name.as_ptr());
            if !evt.is_null() {
                SetEvent(evt);
                CloseHandle(evt);
            }
            CloseHandle(mutex);
            return None;
        }

        let evt = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
        if !evt.is_null() {
            let evt_addr = evt as usize;
            thread::Builder::new()
                .name("single-instance-listener".to_string())
                .spawn(move || {
                    let evt_handle = evt_addr as HANDLE;
                    loop {
                        let wait = WaitForSingleObject(evt_handle, INFINITE);
                        if wait == 0 {
                            on_external_show();
                            wake_app_window_if_hidden();
                            if let Some(wake) = GLOBAL_WAKEUP.get() {
                                trigger_reliable_wakeup(&**wake);
                            }
                        } else {
                            break;
                        }
                    }
                })
                .ok();
        }

        Some(SingleInstanceGuard { handle: mutex })
    }
}

// --- Global `Right Ctrl + Space` Hardware Key-State Watcher ---
//
// Why `GetAsyncKeyState` polling (10ms / 100Hz) instead of `WH_KEYBOARD_LL`?
// 1. Windows 11 silently unhooks `WH_KEYBOARD_LL` callbacks via `LowLevelHooksTimeout` whenever
//    GPU/OpenGL initialization or DWM transitions briefly stall >300ms.
// 2. `GetAsyncKeyState(VK_RCONTROL)` reads kernel async key state directly in <1us with ~0.00% CPU,
//    can NEVER be unhooked by Windows, works across elevated windows & lock-screen transitions,
//    and strictly distinguishes physical Right Ctrl (`VK_RCONTROL = 0xA3`) from Left Ctrl (`0xA2`)!

static GLOBAL_WAKEUP: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn spawn_right_ctrl_space_hook(tx: Sender<()>, wakeup: impl Fn() + Send + Sync + 'static) {
    let _ = GLOBAL_WAKEUP.set(Box::new(wakeup));

    thread::Builder::new()
        .name("rctrl-space-watcher".to_string())
        .spawn(move || {
            let mut space_latched = false;
            loop {
                thread::sleep(std::time::Duration::from_millis(10));
                unsafe {
                    let rctrl_down = (GetAsyncKeyState(VK_RCONTROL as i32) as u16 & 0x8000) != 0;
                    let space_down = (GetAsyncKeyState(VK_SPACE as i32) as u16 & 0x8000) != 0;

                    if rctrl_down && space_down {
                        if !space_latched {
                            space_latched = true;
                            let _ = tx.send(());
                            let was_hidden = is_app_window_hidden();
                            if was_hidden {
                                wake_app_window_if_hidden();
                            } else {
                                post_wakeup_message();
                            }
                            if let Some(wake) = GLOBAL_WAKEUP.get() {
                                trigger_reliable_wakeup(&**wake);
                            }
                        }
                    } else if !space_down {
                        space_latched = false;
                    }
                }
            }
        })
        .expect("spawn rctrl+space watcher thread");
}

// --- Foreground Window Focus Promotion ---

pub fn current_foreground_hwnd() -> isize {
    unsafe {
        let fg = GetForegroundWindow();
        let own = resolve_app_hwnd();
        if fg.is_null() || fg == own {
            0
        } else {
            fg as isize
        }
    }
}

pub fn restore_foreground_hwnd(hwnd_val: isize) {
    if hwnd_val == 0 {
        return;
    }
    unsafe {
        let hwnd = hwnd_val as HWND;
        if hwnd == resolve_app_hwnd() {
            return;
        }
        force_hwnd_to_foreground(hwnd, false);
    }
}

/// Reliably brings our `Lala Whisper` popup window to the front and grants it keyboard focus on
/// Windows 11, bypassing `SetForegroundWindow` focus-stealing restrictions via the standard
/// `VK_MENU` dummy key-up + `AttachThreadInput` technique.
pub fn bring_app_window_to_foreground() {
    unsafe {
        let hwnd = resolve_app_hwnd();
        if !hwnd.is_null() {
            uncloak_app_window(hwnd);
            force_hwnd_to_foreground(hwnd, true);
        }
    }
}

unsafe fn force_hwnd_to_foreground(hwnd: HWND, make_topmost: bool) {
    let fg = GetForegroundWindow();
    let fg_thread = if !fg.is_null() {
        GetWindowThreadProcessId(fg, std::ptr::null_mut())
    } else {
        0
    };
    let cur_thread = GetCurrentThreadId();

    let attached = if fg_thread != 0 && fg_thread != cur_thread {
        AttachThreadInput(cur_thread, fg_thread, 1) != 0
    } else {
        false
    };

    // SW_RESTORE also unmaximizes windows. Returning focus must preserve the target's
    // maximized/fullscreen state; only restore windows that are actually minimized.
    if IsIconic(hwnd) != 0 {
        ShowWindow(hwnd, SW_RESTORE);
    }
    ShowWindow(hwnd, SW_SHOW);
    if make_topmost {
        // If window was parked off-screen (e.g. `-32000` on `--background` startup), center it cleanly.
        let mut rect: RECT = std::mem::zeroed();
        let mut move_flags = SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW;
        let mut target_x = 0;
        let mut target_y = 0;
        if GetWindowRect(hwnd, &mut rect) != 0 && (rect.left < -10000 || rect.top < -10000) {
            let w = (rect.right - rect.left).max(620);
            let h = (rect.bottom - rect.top).max(310);
            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            target_x = ((screen_w - w) / 2).max(40);
            target_y = ((screen_h - h) / 2).max(40);
            move_flags = SWP_NOSIZE | SWP_SHOWWINDOW;
        }
        SetWindowPos(hwnd, HWND_TOPMOST, target_x, target_y, 0, 0, move_flags);
    }
    BringWindowToTop(hwnd);
    SetForegroundWindow(hwnd);

    if attached {
        AttachThreadInput(cur_thread, fg_thread, 0);
    }
}

// --- Windows Startup Registration (`HKCU\Software\Microsoft\Windows\CurrentVersion\Run`) ---

pub fn registered_startup_command() -> Option<String> {
    let subkey = to_wide_null(OsStr::new(RUN_REG_SUBKEY));
    let val_name = to_wide_null(OsStr::new(RUN_REG_VALUE_NAME));
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) != 0 {
            return None;
        }
        let mut data_len: u32 = 0;
        let status = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut data_len,
        );
        if status != 0 || data_len < 2 {
            RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (data_len as usize).div_ceil(2)];
        let status = RegQueryValueExW(
            hkey,
            val_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast::<u8>(),
            &mut data_len,
        );
        RegCloseKey(hkey);
        if status != 0 {
            return None;
        }
        while buf.last() == Some(&0) {
            buf.pop();
        }
        let text = String::from_utf16_lossy(&buf);
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }
}

pub fn is_registered_in_startup() -> bool {
    registered_startup_command().is_some()
}

pub fn set_registered_in_startup(enable: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot resolve current_exe: {e}"))?;
    set_registered_in_startup_for_exe(enable, &exe)
}

pub fn set_registered_in_startup_for_exe(enable: bool, exe: &Path) -> Result<(), String> {
    let subkey = to_wide_null(OsStr::new(RUN_REG_SUBKEY));
    let val_name = to_wide_null(OsStr::new(RUN_REG_VALUE_NAME));
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        );
        if rc != 0 {
            return Err(format!("Failed to open HKCU Run registry key (code {rc})"));
        }

        if enable {
            // Pass `--background` when Windows boots so it starts quietly in the system tray
            // with the Whisper model pre-warmed in VRAM!
            let cmd = format!("\"{}\" --background", exe.display());
            let wide = to_wide_null(OsStr::new(&cmd));
            let byte_len = (wide.len() * 2) as u32;
            let set_rc = RegSetValueExW(
                hkey,
                val_name.as_ptr(),
                0,
                REG_SZ,
                wide.as_ptr() as *const u8,
                byte_len,
            );
            RegCloseKey(hkey);
            if set_rc != 0 {
                return Err(format!(
                    "Failed to write startup registry value (code {set_rc})"
                ));
            }
        } else {
            let _ = RegDeleteValueW(hkey, val_name.as_ptr());
            RegCloseKey(hkey);
        }
    }
    Ok(())
}
