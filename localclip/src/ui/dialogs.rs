//! Small modal dialogs.

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::UI::Controls::EM_SETSEL;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::strings::{S, t};
use crate::ui::form::{self, Form};
use crate::util::WStr;

const CLASS: &str = "LocalClipInput";
const ID_EDIT: i32 = 100; // must not collide with IDOK (1) / IDCANCEL (2)

struct State {
    done: bool,
    result: Option<String>,
    edit: HWND,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State { done: false, result: None, edit: HWND(std::ptr::null_mut()) }) };
}

/// Modal single-line text prompt. Returns None if cancelled.
pub fn input_box(owner: HWND, title: &str, prompt: &str, initial: &str) -> Option<String> {
    form::register_class(CLASS, Some(proc_));
    let (x, y, w, h, dpi) = form::centered_rect(440.0, 170.0);
    let wt = WStr::new(title);
    let class = WStr::new(CLASS);
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME | WS_EX_TOPMOST | form::layout_ex(),
            class.pcwstr(),
            wt.pcwstr(),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            w,
            h,
            Some(owner),
            None,
            Some(form::hinstance()),
            None,
        )
        .ok()?;
        let f = Form { hwnd, dpi, font: form::ui_font(dpi, 10.0, "Segoe UI") };
        f.label(prompt, 16.0, 14.0, 400.0, 22.0);
        let edit = f.edit(initial, ID_EDIT, 16.0, 40.0, 400.0, 26.0, WINDOW_STYLE(0));
        f.button(t(S::Ok), IDOK.0, 230.0, 84.0, 90.0, true);
        f.button(t(S::Cancel), IDCANCEL.0, 326.0, 84.0, 90.0, false);
        STATE.with(|s| *s.borrow_mut() = State { done: false, result: None, edit });
        if !owner.is_invalid() {
            let _ = EnableWindow(owner, false);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(edit));
        SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let mut msg = MSG::default();
        while !STATE.with(|s| s.borrow().done) && GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if IsDialogMessageW(hwnd, &msg).as_bool() {
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if !owner.is_invalid() {
            let _ = EnableWindow(owner, true);
        }
        let _ = DestroyWindow(hwnd);
        let _ = DeleteObject(f.font.into());
        STATE.with(|s| s.borrow_mut().result.take())
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                if id == IDOK.0 {
                    STATE.with(|s| {
                        let mut s = s.borrow_mut();
                        s.result = Some(form::get_text(s.edit));
                        s.done = true;
                    });
                } else if id == IDCANCEL.0 {
                    STATE.with(|s| s.borrow_mut().done = true);
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                STATE.with(|s| s.borrow_mut().done = true);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
