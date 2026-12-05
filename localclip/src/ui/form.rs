//! Helpers for classic Win32 windows built from native controls (dialogs, settings,
//! details): DPI-scaled creation, fonts, modeless keyboard navigation.

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::util::WStr;

thread_local! {
    static MODELESS: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

pub fn register_modeless(h: HWND) {
    MODELESS.with(|m| m.borrow_mut().push(h));
}

pub fn unregister_modeless(h: HWND) {
    MODELESS.with(|m| m.borrow_mut().retain(|x| *x != h));
}

/// Routes Tab/Esc/Enter for modeless windows. Returns true if the message was handled.
pub fn pre_translate(msg: &MSG) -> bool {
    // Copy the list: IsDialogMessage can close a window, which unregisters it.
    let windows: Vec<HWND> = MODELESS.with(|m| m.borrow().clone());
    for w in windows {
        unsafe {
            if (msg.hwnd == w || IsChild(w, msg.hwnd).as_bool()) && IsDialogMessageW(w, msg).as_bool() {
                return true;
            }
        }
    }
    false
}

pub fn hinstance() -> HINSTANCE {
    unsafe { GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default() }
}

pub fn dpi_of(hwnd: HWND) -> f32 {
    let d = unsafe { GetDpiForWindow(hwnd) };
    if d == 0 { 96.0 } else { d as f32 }
}

pub fn ui_font(dpi: f32, pt: f32, family: &str) -> HFONT {
    let fam = WStr::new(family);
    unsafe {
        CreateFontW(
            -((pt * dpi / 72.0).round() as i32),
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            fam.pcwstr(),
        )
    }
}

pub struct Form {
    pub hwnd: HWND,
    pub dpi: f32,
    pub font: HFONT,
}

impl Form {
    pub fn s(&self, v: f32) -> i32 {
        (v * self.dpi / 96.0).round() as i32
    }

    /// Creates a child control at DIP coordinates.
    pub fn control(&self, class: PCWSTR, text: &str, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, id: i32, x: f32, y: f32, w: f32, h: f32) -> HWND {
        let t = WStr::new(text);
        unsafe {
            let c = CreateWindowExW(
                ex,
                class,
                t.pcwstr(),
                WS_CHILD | WS_VISIBLE | style,
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                Some(self.hwnd),
                Some(HMENU(id as isize as *mut _)),
                Some(hinstance()),
                None,
            )
            .unwrap_or_default();
            SendMessageW(c, WM_SETFONT, Some(WPARAM(self.font.0 as usize)), Some(LPARAM(1)));
            c
        }
    }

    pub fn label(&self, text: &str, x: f32, y: f32, w: f32, h: f32) -> HWND {
        self.control(windows::core::w!("STATIC"), text, WINDOW_STYLE(0), WINDOW_EX_STYLE(0), -1, x, y, w, h)
    }

    pub fn button(&self, text: &str, id: i32, x: f32, y: f32, w: f32, default: bool) -> HWND {
        let style = WS_TABSTOP | WINDOW_STYLE(if default { BS_DEFPUSHBUTTON as u32 } else { BS_PUSHBUTTON as u32 });
        self.control(windows::core::w!("BUTTON"), text, style, WINDOW_EX_STYLE(0), id, x, y, w, 28.0)
    }

    pub fn checkbox(&self, text: &str, id: i32, x: f32, y: f32, w: f32, checked: bool) -> HWND {
        let c = self.control(
            windows::core::w!("BUTTON"),
            text,
            WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32),
            WINDOW_EX_STYLE(0),
            id,
            x,
            y,
            w,
            24.0,
        );
        set_checked(c, checked);
        c
    }

    pub fn edit(&self, text: &str, id: i32, x: f32, y: f32, w: f32, h: f32, extra: WINDOW_STYLE) -> HWND {
        self.control(
            windows::core::w!("EDIT"),
            text,
            WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32) | extra,
            WINDOW_EX_STYLE(0),
            id,
            x,
            y,
            w,
            h,
        )
    }
}

pub fn set_checked(h: HWND, on: bool) {
    unsafe {
        SendMessageW(h, BM_SETCHECK, Some(WPARAM(if on { 1 } else { 0 })), None);
    }
}

pub fn is_checked(h: HWND) -> bool {
    unsafe { SendMessageW(h, BM_GETCHECK, None, None).0 == 1 }
}

pub fn get_text(h: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(h);
        let mut buf = vec![0u16; len as usize + 1];
        let n = GetWindowTextW(h, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize])
    }
}

pub fn set_text(h: HWND, s: &str) {
    let w = WStr::new(s);
    unsafe {
        let _ = SetWindowTextW(h, w.pcwstr());
    }
}

/// Window rectangle of `w`x`h` DIPs centered on the monitor under the cursor.
pub fn centered_rect(w: f32, h: f32) -> (i32, i32, i32, i32, f32) {
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let (pw, ph) = ((w * s) as i32, (h * s) as i32);
        let wr = mi.rcWork;
        let x = wr.left + ((wr.right - wr.left) - pw) / 2;
        let y = wr.top + ((wr.bottom - wr.top) - ph) / 2;
        (x, y, pw, ph, dx as f32)
    }
}

pub fn layout_ex() -> WINDOW_EX_STYLE {
    if crate::strings::is_rtl_ui() { WS_EX_LAYOUTRTL } else { WINDOW_EX_STYLE(0) }
}

pub fn register_class(name: &str, proc_: WNDPROC) {
    let class = WStr::new(name);
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: proc_,
            hInstance: hinstance(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut _),
            hIcon: LoadIconW(Some(hinstance()), PCWSTR(1 as *const u16)).unwrap_or_default(),
            lpszClassName: class.pcwstr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}
