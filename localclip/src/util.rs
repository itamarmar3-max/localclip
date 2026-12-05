//! Small Win32 helpers: wide strings, process names, paths.

use std::path::PathBuf;

use windows::Win32::Foundation::{CloseHandle, HWND, MAX_PATH};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, InternalGetWindowText};
use windows::core::{PCWSTR, PWSTR};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Keeps a NUL-terminated UTF-16 buffer alive while handing out a PCWSTR.
pub struct WStr(Vec<u16>);

impl WStr {
    pub fn new(s: &str) -> WStr {
        WStr(wide(s))
    }
    pub fn pcwstr(&self) -> PCWSTR {
        PCWSTR(self.0.as_ptr())
    }
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn window_pid(hwnd: HWND) -> u32 {
    if hwnd.is_invalid() {
        return 0;
    }
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

pub fn window_title(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return String::new();
    }
    // InternalGetWindowText never sends a message to the window, so a hung
    // program cannot block us (GetWindowText/GetWindowTextLength can).
    unsafe {
        let mut buf = vec![0u16; 512];
        let n = InternalGetWindowText(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

/// Full image path of a process, or None if it cannot be queried (e.g. protected).
pub fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; MAX_PATH as usize * 4];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok { Some(String::from_utf16_lossy(&buf[..len as usize])) } else { None }
    }
}

/// Lower-case executable file name (e.g. "chrome.exe").
pub fn process_exe_name(pid: u32) -> Option<String> {
    let p = process_path(pid)?;
    let name = p.rsplit(['\\', '/']).next()?.to_lowercase();
    if name.is_empty() { None } else { Some(name) }
}

pub fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir)
}

pub fn default_data_dir() -> PathBuf {
    local_app_data().join("LocalClip")
}

/// Friendly display name for common executables.
pub fn pretty_app_name(exe: &str) -> String {
    let base = exe.strip_suffix(".exe").unwrap_or(exe);
    let known = match base {
        "chrome" => "Chrome",
        "msedge" => "Edge",
        "firefox" => "Firefox",
        "brave" => "Brave",
        "opera" => "Opera",
        "winword" => "Word",
        "excel" => "Excel",
        "powerpnt" => "PowerPoint",
        "outlook" | "olk" => "Outlook",
        "onenote" => "OneNote",
        "explorer" => "Explorer",
        "code" => "VS Code",
        "notepad" => "Notepad",
        "notepad++" => "Notepad++",
        "windowsterminal" => "Terminal",
        "powershell" | "pwsh" => "PowerShell",
        "cmd" => "CMD",
        "slack" => "Slack",
        "teams" | "ms-teams" => "Teams",
        "whatsapp" | "whatsapp.root" => "WhatsApp",
        "telegram" => "Telegram",
        "discord" => "Discord",
        "acrobat" | "acrord32" => "Acrobat",
        "snippingtool" | "screenclippinghost" => "Snipping Tool",
        "mspaint" => "Paint",
        "claude" => "Claude",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_string();
    }
    let mut c = base.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}
