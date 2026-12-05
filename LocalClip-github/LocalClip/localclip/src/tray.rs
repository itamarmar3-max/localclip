//! Notification-area icon, its context menu and balloon notices.
//!
//! Shell_NotifyIcon is a synchronous call into Explorer: if the taskbar is busy or
//! hung it blocks the caller. All icon changes therefore run on a small dedicated
//! thread, so the UI (and the Alt+V hotkey) never waits for Explorer.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{LIM_SMALL, LoadIconMetric};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_NOSOUND, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::state::WM_APP_TRAY;
use crate::strings::{S, t};
use crate::util::WStr;

pub const CMD_OPEN: u32 = 100;
pub const CMD_PAUSE: u32 = 101;
pub const CMD_SETTINGS: u32 = 102;
pub const CMD_CLEAR: u32 = 103;
pub const CMD_FOLDER: u32 = 104;
pub const CMD_EXIT: u32 = 105;

fn copy_wide(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

fn base(host: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: host,
        uID: 1,
        ..Default::default()
    }
}

fn icon(paused: bool) -> HICON {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let id = if paused { 2usize } else { 1usize };
        LoadIconMetric(Some(hinst.into()), PCWSTR(id as *const u16), LIM_SMALL).unwrap_or_default()
    }
}

fn fill(nid: &mut NOTIFYICONDATAW, paused: bool) {
    nid.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
    nid.uCallbackMessage = WM_APP_TRAY;
    nid.hIcon = icon(paused);
    let tip = if paused { format!("LocalClip — {}", t(S::Paused)) } else { "LocalClip".to_string() };
    copy_wide(&mut nid.szTip, &tip);
}

enum Cmd {
    Add(isize, bool),
    Update(isize, bool),
    Notice(isize, String, String),
    Remove(isize, Sender<()>),
}

static TX: OnceLock<Mutex<Sender<Cmd>>> = OnceLock::new();

fn h(v: isize) -> HWND {
    HWND(v as *mut _)
}

fn send(cmd: Cmd) {
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let _ = std::thread::Builder::new().name("tray".into()).spawn(move || {
            while let Ok(cmd) = rx.recv() {
                match cmd {
                    Cmd::Add(w, p) => {
                        add_now(h(w), p);
                    }
                    Cmd::Update(w, p) => update_now(h(w), p),
                    Cmd::Notice(w, title, text) => notice_now(h(w), &title, &text),
                    Cmd::Remove(w, done) => {
                        remove_now(h(w));
                        let _ = done.send(());
                    }
                }
            }
        });
        Mutex::new(tx)
    });
    let _ = tx.lock().unwrap().send(cmd);
}

pub fn add(host: HWND, paused: bool) {
    send(Cmd::Add(host.0 as isize, paused));
}

pub fn update(host: HWND, paused: bool) {
    send(Cmd::Update(host.0 as isize, paused));
}

pub fn notice(host: HWND, title: &str, text: &str) {
    send(Cmd::Notice(host.0 as isize, title.to_string(), text.to_string()));
}

/// Removes the icon, waiting at most a moment for Explorer (used at exit).
pub fn remove(host: HWND) {
    let (tx, rx) = mpsc::channel();
    send(Cmd::Remove(host.0 as isize, tx));
    let _ = rx.recv_timeout(Duration::from_millis(1500));
}

fn add_now(host: HWND, paused: bool) -> bool {
    let mut nid = base(host);
    fill(&mut nid, paused);
    unsafe {
        let ok = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
        let _ = DestroyIcon(nid.hIcon);
        ok
    }
}

fn update_now(host: HWND, paused: bool) {
    let mut nid = base(host);
    fill(&mut nid, paused);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        let _ = DestroyIcon(nid.hIcon);
    }
}

fn remove_now(host: HWND) {
    let nid = base(host);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn notice_now(host: HWND, title: &str, text: &str) {
    let mut nid = base(host);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
    copy_wide(&mut nid.szInfoTitle, title);
    copy_wide(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Shows the tray menu at the cursor and returns the chosen command (0 = none).
pub fn show_menu(host: HWND, paused: bool, hotkey_label: &str) -> u32 {
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return 0 };
        let items: [(u32, String, bool); 6] = [
            (CMD_OPEN, format!("{}\t{}", t(S::OpenHistory), hotkey_label), false),
            (CMD_PAUSE, t(S::PauseCapture).to_string(), paused),
            (CMD_SETTINGS, t(S::SettingsMenu).to_string(), false),
            (CMD_CLEAR, t(S::ClearHistoryMenu).to_string(), false),
            (CMD_FOLDER, t(S::OpenDataFolder).to_string(), false),
            (CMD_EXIT, t(S::Exit).to_string(), false),
        ];
        let mut keep = Vec::new();
        for (i, (id, label, checked)) in items.iter().enumerate() {
            if i == 2 || i == 5 {
                let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            }
            let w = WStr::new(label);
            let mut flags = MF_STRING;
            if *checked {
                flags |= MF_CHECKED;
            }
            let _ = AppendMenuW(menu, flags, *id as usize, w.pcwstr());
            keep.push(w);
        }
        let _ = SetMenuDefaultItem(menu, CMD_OPEN, 0);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(host);
        let mut flags = TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY;
        if crate::strings::is_rtl_ui() {
            flags |= TPM_LAYOUTRTL | TPM_RIGHTALIGN;
        }
        let cmd = TrackPopupMenu(menu, flags, pt.x, pt.y, Some(0), host, None);
        let _ = PostMessageW(Some(host), WM_NULL, Default::default(), Default::default());
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    }
}
