//! User interface: history popup, details, settings and small dialogs.

pub mod details;
pub mod dialogs;
pub mod form;
pub mod gfx;
pub mod popup;
pub mod settings_window;
pub mod theme;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::util::WStr;

pub fn message_box(owner: HWND, text: &str, error: bool) {
    let t = WStr::new(text);
    let flags = if error { MB_ICONERROR } else { MB_ICONINFORMATION } | MB_OK | MB_SETFOREGROUND | rtl_flags();
    unsafe {
        MessageBoxW(Some(owner), t.pcwstr(), windows::core::w!("LocalClip"), flags);
    }
}

pub fn confirm(owner: HWND, text: &str) -> bool {
    let t = WStr::new(text);
    let flags = MB_ICONQUESTION | MB_YESNO | MB_DEFBUTTON2 | MB_SETFOREGROUND | rtl_flags();
    unsafe { MessageBoxW(Some(owner), t.pcwstr(), windows::core::w!("LocalClip"), flags) == IDYES }
}

fn rtl_flags() -> MESSAGEBOX_STYLE {
    if crate::strings::is_rtl_ui() { MB_RTLREADING | MB_RIGHT } else { MESSAGEBOX_STYLE(0) }
}

/// Gives modeless windows (settings, details) keyboard navigation. Returns true if handled.
pub fn pre_translate(msg: &MSG) -> bool {
    form::pre_translate(msg) || settings_window::pre_translate(msg)
}
