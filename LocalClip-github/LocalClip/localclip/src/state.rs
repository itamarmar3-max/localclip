//! Process-wide shared state between the UI, capture and writer threads.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{LazyLock, OnceLock, RwLock};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::settings::Settings;

pub const WM_APP_DBCHANGED: u32 = WM_APP + 1;
pub const WM_APP_TRAY: u32 = WM_APP + 2;
pub const WM_APP_SHOW: u32 = WM_APP + 3;
pub const WM_APP_NOTICE: u32 = WM_APP + 4;
pub const WM_APP_CAPTURE_FAILED: u32 = WM_APP + 5;
pub const WM_APP_PAUSE: u32 = WM_APP + 6;
pub const WM_APP_SETTINGS: u32 = WM_APP + 7;
pub const WM_APP_HIDE: u32 = WM_APP + 8;
pub const WM_APP_PING: u32 = WM_APP + 9;
pub const WM_APP_TEST_HANG: u32 = WM_APP + 10;
pub const WM_APP_RELOAD_SETTINGS: u32 = WM_APP + 11;
pub const WM_APP_REREGISTER: u32 = WM_APP + 12;
/// Test hook: drop the hotkey registration (to test the health monitor's repair).
pub const WM_APP_TEST_DROP_HOTKEY: u32 = WM_APP + 13;
/// Test hook: put the newest item on the clipboard (exercises the write path).
pub const WM_APP_TEST_COPY: u32 = WM_APP + 14;

pub static PAUSED: AtomicBool = AtomicBool::new(false);
/// When we opened the clipboard (ms), 0 if closed. Holding it open blocks copying
/// in every program, so the watchdog restarts us if this lasts too long.
pub static CLIP_OPEN_SINCE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// Item to select the next time the history opens (it was just copied again or
/// pasted). 0 = none; any new item clears it, and opening the history consumes it.
pub static FOCUS_ID: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// Clipboard sequence number right after our own last write (to ignore it).
pub static OWN_SEQ: AtomicU32 = AtomicU32::new(0);
static HOST: AtomicIsize = AtomicIsize::new(0);
pub static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

pub static SETTINGS: LazyLock<RwLock<Settings>> = LazyLock::new(|| RwLock::new(Settings::default()));
pub static EXCLUSIONS: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(|| RwLock::new(HashSet::new()));

pub fn set_host(h: HWND) {
    HOST.store(h.0 as isize, Ordering::SeqCst);
}

pub fn host() -> HWND {
    HWND(HOST.load(Ordering::SeqCst) as *mut _)
}

pub fn post_host(msg: u32, wparam: usize, lparam: isize) {
    let h = host();
    if !h.is_invalid() {
        unsafe {
            let _ = PostMessageW(Some(h), msg, WPARAM(wparam), LPARAM(lparam));
        }
    }
}

pub fn settings() -> Settings {
    SETTINGS.read().unwrap().clone()
}

pub fn data_dir() -> PathBuf {
    DATA_DIR.get().cloned().unwrap_or_else(crate::util::default_data_dir)
}

pub fn is_excluded_exe(exe: &str) -> bool {
    EXCLUSIONS.read().unwrap().contains(exe)
}

pub fn set_exclusions(list: &[String]) {
    *EXCLUSIONS.write().unwrap() = list.iter().map(|s| s.to_lowercase()).collect();
}
