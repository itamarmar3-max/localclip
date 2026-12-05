//! Returns focus to the window that was active before the popup and sends Ctrl+V.
//! Every step is checked; if any fails, no keys are sent and the caller tells the
//! user the item is on the clipboard.

use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor, GetForegroundWindow, IsWindow, SetForegroundWindow};

use crate::util;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum PasteResult {
    Pasted,
    NoTarget,
    Elevated,
    FocusFailed,
    SendFailed,
}

fn token_elevated(process: HANDLE) -> Option<bool> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()?;
        let mut elev = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let r = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        r.ok()?;
        Some(elev.TokenIsElevated != 0)
    }
}

pub fn self_elevated() -> bool {
    token_elevated(unsafe { GetCurrentProcess() }).unwrap_or(false)
}

/// True if we cannot send input to this window because it runs at a higher level.
pub fn target_blocked(hwnd: HWND) -> bool {
    if self_elevated() {
        return false;
    }
    let pid = util::window_pid(hwnd);
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        // Failing to read the token of a visible window almost always means it is elevated.
        let elevated = token_elevated(h).unwrap_or(true);
        let _ = CloseHandle(h);
        elevated
    }
}

fn same_root(a: HWND, b: HWND) -> bool {
    a == b || unsafe { GetAncestor(a, GA_ROOTOWNER) == GetAncestor(b, GA_ROOTOWNER) }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let scan = unsafe { MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) } as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

pub fn paste_into(target: HWND) -> PasteResult {
    if target.is_invalid() || !unsafe { IsWindow(Some(target)) }.as_bool() {
        return PasteResult::NoTarget;
    }
    if target_blocked(target) {
        return PasteResult::Elevated;
    }
    let _ = unsafe { SetForegroundWindow(target) };
    let start = Instant::now();
    while !same_root(unsafe { GetForegroundWindow() }, target) {
        if start.elapsed() > Duration::from_millis(300) {
            return PasteResult::FocusFailed;
        }
        thread::sleep(Duration::from_millis(10));
    }
    // Let the user release the keys used to choose the item (e.g. Ctrl+3, Shift+Enter).
    let mods = [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_CONTROL];
    let start = Instant::now();
    while mods.iter().any(|&m| down(m)) && start.elapsed() < Duration::from_millis(500) {
        thread::sleep(Duration::from_millis(10));
    }
    let mut inputs = Vec::new();
    for m in [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN] {
        if down(m) {
            inputs.push(key(m, true));
        }
    }
    inputs.extend([key(VK_CONTROL, false), key(VK_V, false), key(VK_V, true), key(VK_CONTROL, true)]);
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent as usize == inputs.len() { PasteResult::Pasted } else { PasteResult::SendFailed }
}
