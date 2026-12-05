//! Settings window built from native controls (mirrored automatically in Hebrew).

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{CreateFontW, DeleteObject, HFONT, *};
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::app::{self, app};
use crate::autostart;
use crate::settings::{Lang, MAX_ITEMS_LIMIT, Settings, Theme};
use crate::state;
use crate::strings::{self, S, t, tf};
use crate::ui::form::{self, Form};
use crate::util::WStr;
use crate::writer::WriterMsg;

const CLASS: &str = "LocalClipSettings";

const ID_AUTOSTART: i32 = 101;
const ID_HOTKEY: i32 = 102;
const ID_THEME: i32 = 103;
const ID_LANG: i32 = 104;
const ID_DIGITS: i32 = 105;
const ID_SORT: i32 = 106;
const ID_MAXITEMS: i32 = 107;
const ID_MAXAGE: i32 = 108;
const ID_MAXDISK: i32 = 109;
const ID_PINEXEMPT: i32 = 110;
const ID_PINFIRST: i32 = 111;
const ID_IMAGES: i32 = 112;
const ID_CLEARNOW: i32 = 113;
const ID_HONOR: i32 = 114;
const ID_CLEAREXIT: i32 = 115;
const ID_CLEARLOCK: i32 = 116;
const ID_LIST: i32 = 117;
const ID_NEWEXE: i32 = 118;
const ID_ADD: i32 = 119;
const ID_REMOVE: i32 = 120;
const ID_FOLDER: i32 = 121;

struct Ctl {
    form: Form,
    bold: HFONT,
    h: std::collections::HashMap<i32, HWND>,
}

thread_local! {
    static WIN: RefCell<Option<Ctl>> = const { RefCell::new(None) };
}

pub fn pre_translate(_msg: &MSG) -> bool {
    false
}

fn ctl(id: i32) -> HWND {
    WIN.with(|w| w.borrow().as_ref().and_then(|c| c.h.get(&id).copied()).unwrap_or_default())
}

// RegisterHotKey uses MOD_ALT=1, MOD_CONTROL=2, MOD_SHIFT=4; the hotkey control uses
// HOTKEYF_SHIFT=1, HOTKEYF_CONTROL=2, HOTKEYF_ALT=4.
fn mods_to_hkf(m: u32) -> u32 {
    (if m & 1 != 0 { 4 } else { 0 }) | (if m & 2 != 0 { 2 } else { 0 }) | (if m & 4 != 0 { 1 } else { 0 })
}

fn hkf_to_mods(h: u32) -> u32 {
    (if h & 4 != 0 { 1 } else { 0 }) | (if h & 2 != 0 { 2 } else { 0 }) | (if h & 1 != 0 { 4 } else { 0 })
}

pub fn open() {
    let existing = WIN.with(|w| w.borrow().as_ref().map(|c| c.form.hwnd));
    if let Some(h) = existing {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
        return;
    }
    form::register_class(CLASS, Some(proc_));
    let (x, y, w, h, dpi) = form::centered_rect(750.0, 770.0);
    let title = WStr::new(t(S::SettingsTitle));
    let class = WStr::new(CLASS);
    unsafe {
        let Ok(hwnd) = CreateWindowExW(
            form::layout_ex() | WS_EX_CONTROLPARENT,
            class.pcwstr(),
            title.pcwstr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(form::hinstance()),
            None,
        ) else {
            return;
        };
        let f = Form { hwnd, dpi, font: form::ui_font(dpi, 10.0, "Segoe UI") };
        let bold = CreateFontW(
            -((11.0 * dpi / 72.0) as i32),
            0,
            0,
            0,
            FW_SEMIBOLD.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        );
        let mut c = Ctl { form: f, bold, h: Default::default() };
        build(&mut c);
        WIN.with(|wn| *wn.borrow_mut() = Some(c));
        load();
        form::register_modeless(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(ctl(ID_AUTOSTART)));
    }
}

fn build(c: &mut Ctl) {
    let f = &c.form;
    let header = |text: &str, x: f32, y: f32| {
        let l = f.label(text, x, y, 330.0, 24.0);
        unsafe {
            SendMessageW(l, WM_SETFONT, Some(WPARAM(c.bold.0 as usize)), Some(LPARAM(1)));
        }
    };
    let mut h = std::collections::HashMap::new();
    // ---- left column: general + history
    let lx = 22.0;
    header(t(S::SecGeneral), lx, 14.0);
    h.insert(ID_AUTOSTART, f.checkbox(t(S::StartWithWindows), ID_AUTOSTART, lx, 44.0, 320.0, false));
    f.label(t(S::Hotkey), lx, 78.0, 320.0, 22.0);
    let hk = f.control(w!("msctls_hotkey32"), "", WS_TABSTOP | WS_BORDER, WINDOW_EX_STYLE(0), ID_HOTKEY, lx, 100.0, 220.0, 26.0);
    h.insert(ID_HOTKEY, hk);
    f.label(t(S::Theme), lx, 136.0, 320.0, 22.0);
    let theme = f.control(w!("COMBOBOX"), "", WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), ID_THEME, lx, 158.0, 220.0, 200.0);
    for s in [S::ThemeSystem, S::ThemeLight, S::ThemeDark] {
        let w = WStr::new(t(s));
        unsafe {
            SendMessageW(theme, CB_ADDSTRING, None, Some(LPARAM(w.pcwstr().0 as isize)));
        }
    }
    h.insert(ID_THEME, theme);
    f.label(t(S::Language), lx, 194.0, 320.0, 22.0);
    let lang = f.control(w!("COMBOBOX"), "", WS_TABSTOP | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), WINDOW_EX_STYLE(0), ID_LANG, lx, 216.0, 220.0, 200.0);
    for s in ["עברית", "English"] {
        let w = WStr::new(s);
        unsafe {
            SendMessageW(lang, CB_ADDSTRING, None, Some(LPARAM(w.pcwstr().0 as isize)));
        }
    }
    h.insert(ID_LANG, lang);
    h.insert(ID_DIGITS, f.checkbox(t(S::PlainDigits), ID_DIGITS, lx, 256.0, 330.0, false));
    h.insert(ID_SORT, f.checkbox(t(S::SortByUse), ID_SORT, lx, 284.0, 330.0, false));

    header(t(S::SecHistory), lx, 326.0);
    let num = |label: S, id: i32, y: f32, h: &mut std::collections::HashMap<i32, HWND>| {
        f.label(t(label), lx, y + 3.0, 230.0, 22.0);
        h.insert(id, f.edit("", id, lx + 236.0, y, 90.0, 26.0, WINDOW_STYLE(ES_NUMBER as u32)));
    };
    num(S::MaxItems, ID_MAXITEMS, 356.0, &mut h);
    num(S::MaxAgeDays, ID_MAXAGE, 390.0, &mut h);
    f.label(t(S::MaxAgeHint), lx, 418.0, 330.0, 20.0);
    num(S::MaxDiskMb, ID_MAXDISK, 442.0, &mut h);
    h.insert(ID_PINEXEMPT, f.checkbox(t(S::PinnedExempt), ID_PINEXEMPT, lx, 478.0, 330.0, false));
    h.insert(ID_PINFIRST, f.checkbox(t(S::PinnedFirst), ID_PINFIRST, lx, 506.0, 330.0, false));
    h.insert(ID_IMAGES, f.checkbox(t(S::SaveImages), ID_IMAGES, lx, 534.0, 330.0, false));
    f.button(t(S::ClearNow), ID_CLEARNOW, lx, 568.0, 210.0, false);

    // ---- right column: privacy
    let rx = 380.0;
    header(t(S::SecPrivacy), rx, 14.0);
    let honor = f.control(
        w!("BUTTON"),
        t(S::HonorFormats),
        WS_TABSTOP | WINDOW_STYLE((BS_AUTOCHECKBOX | BS_MULTILINE) as u32),
        WINDOW_EX_STYLE(0),
        ID_HONOR,
        rx,
        40.0,
        330.0,
        40.0,
    );
    h.insert(ID_HONOR, honor);
    h.insert(ID_CLEAREXIT, f.checkbox(t(S::ClearOnExit), ID_CLEAREXIT, rx, 84.0, 330.0, false));
    h.insert(ID_CLEARLOCK, f.checkbox(t(S::ClearOnLock), ID_CLEARLOCK, rx, 112.0, 330.0, false));
    f.label(t(S::ExcludedApps), rx, 148.0, 330.0, 40.0);
    let list = f.control(
        w!("LISTBOX"),
        "",
        WS_TABSTOP | WS_BORDER | WS_VSCROLL | WINDOW_STYLE((LBS_NOTIFY | LBS_SORT | LBS_NOINTEGRALHEIGHT) as u32),
        WINDOW_EX_STYLE(0),
        ID_LIST,
        rx,
        190.0,
        330.0,
        240.0,
    );
    h.insert(ID_LIST, list);
    h.insert(ID_NEWEXE, f.edit("", ID_NEWEXE, rx, 440.0, 230.0, 26.0, WINDOW_STYLE(0)));
    f.button(t(S::Add), ID_ADD, rx + 238.0, 439.0, 92.0, false);
    f.button(t(S::Remove), ID_REMOVE, rx, 474.0, 110.0, false);

    // ---- bottom
    let about = tf(S::AboutLine, &[&state::data_dir().to_string_lossy()]);
    f.label(&about, lx, 616.0, 690.0, 40.0);
    f.button(t(S::OpenDataFolder), ID_FOLDER, lx, 664.0, 190.0, false);
    f.button(t(S::Save), IDOK.0, 498.0, 664.0, 104.0, true);
    f.button(t(S::Cancel), IDCANCEL.0, 610.0, 664.0, 104.0, false);
    c.h = h;
}

fn load() {
    let s = state::settings();
    form::set_checked(ctl(ID_AUTOSTART), autostart::is_enabled());
    unsafe {
        let word = (s.hotkey_vk & 0xFF) | (mods_to_hkf(s.hotkey_mods) << 8);
        SendMessageW(ctl(ID_HOTKEY), HKM_SETHOTKEY, Some(WPARAM(word as usize)), None);
        let theme = match s.theme {
            Theme::System => 0,
            Theme::Light => 1,
            Theme::Dark => 2,
        };
        SendMessageW(ctl(ID_THEME), CB_SETCURSEL, Some(WPARAM(theme)), None);
        SendMessageW(ctl(ID_LANG), CB_SETCURSEL, Some(WPARAM(if s.lang == Lang::En { 1 } else { 0 })), None);
    }
    form::set_checked(ctl(ID_DIGITS), s.plain_digits);
    form::set_checked(ctl(ID_SORT), s.sort_by_use);
    form::set_text(ctl(ID_MAXITEMS), &s.max_items.to_string());
    form::set_text(ctl(ID_MAXAGE), &s.max_age_days.to_string());
    form::set_text(ctl(ID_MAXDISK), &s.max_disk_mb.to_string());
    form::set_checked(ctl(ID_PINEXEMPT), s.pinned_exempt);
    form::set_checked(ctl(ID_PINFIRST), s.pinned_first);
    form::set_checked(ctl(ID_IMAGES), s.save_images);
    form::set_checked(ctl(ID_HONOR), s.honor_exclusion_formats);
    form::set_checked(ctl(ID_CLEAREXIT), s.clear_on_exit);
    form::set_checked(ctl(ID_CLEARLOCK), s.clear_on_lock);
    let mut list: Vec<String> = state::EXCLUSIONS.read().unwrap().iter().cloned().collect();
    list.sort();
    for e in list {
        add_list_item(&e);
    }
}

fn add_list_item(s: &str) {
    let w = WStr::new(s);
    unsafe {
        let exists = SendMessageW(ctl(ID_LIST), LB_FINDSTRINGEXACT, Some(WPARAM(usize::MAX)), Some(LPARAM(w.pcwstr().0 as isize))).0;
        if exists < 0 {
            SendMessageW(ctl(ID_LIST), LB_ADDSTRING, None, Some(LPARAM(w.pcwstr().0 as isize)));
        }
    }
}

fn list_items() -> Vec<String> {
    let list = ctl(ID_LIST);
    let mut out = Vec::new();
    unsafe {
        let n = SendMessageW(list, LB_GETCOUNT, None, None).0;
        for i in 0..n.max(0) {
            let len = SendMessageW(list, LB_GETTEXTLEN, Some(WPARAM(i as usize)), None).0;
            let mut buf = vec![0u16; len.max(0) as usize + 1];
            SendMessageW(list, LB_GETTEXT, Some(WPARAM(i as usize)), Some(LPARAM(buf.as_mut_ptr() as isize)));
            out.push(crate::util::from_wide(&buf));
        }
    }
    out
}

fn parse(id: i32) -> Option<i64> {
    form::get_text(ctl(id)).trim().parse().ok()
}

/// Applies the dialog. Returns false (and keeps the window open) on invalid input.
fn save(hwnd: HWND) -> bool {
    let old = state::settings();
    let (Some(max_items), Some(max_age), Some(max_disk)) = (parse(ID_MAXITEMS), parse(ID_MAXAGE), parse(ID_MAXDISK)) else {
        crate::ui::message_box(hwnd, t(S::InvalidNumber), true);
        return false;
    };
    let word = unsafe { SendMessageW(ctl(ID_HOTKEY), HKM_GETHOTKEY, None, None).0 } as u32;
    let (vk, mods) = (word & 0xFF, hkf_to_mods((word >> 8) & 0xFF));
    let theme_idx = unsafe { SendMessageW(ctl(ID_THEME), CB_GETCURSEL, None, None).0 };
    let lang_idx = unsafe { SendMessageW(ctl(ID_LANG), CB_GETCURSEL, None, None).0 };
    let mut s = Settings {
        max_items: max_items.min(MAX_ITEMS_LIMIT),
        max_age_days: max_age,
        max_disk_mb: max_disk,
        pinned_exempt: form::is_checked(ctl(ID_PINEXEMPT)),
        pinned_first: form::is_checked(ctl(ID_PINFIRST)),
        save_images: form::is_checked(ctl(ID_IMAGES)),
        honor_exclusion_formats: form::is_checked(ctl(ID_HONOR)),
        clear_on_exit: form::is_checked(ctl(ID_CLEAREXIT)),
        clear_on_lock: form::is_checked(ctl(ID_CLEARLOCK)),
        plain_digits: form::is_checked(ctl(ID_DIGITS)),
        sort_by_use: form::is_checked(ctl(ID_SORT)),
        hotkey_mods: mods,
        hotkey_vk: vk,
        theme: match theme_idx {
            1 => Theme::Light,
            2 => Theme::Dark,
            _ => Theme::System,
        },
        lang: if lang_idx == 1 { Lang::En } else { Lang::He },
    };
    s.sanitize();

    // Hotkey: needs a modifier, and must be free.
    if (s.hotkey_mods, s.hotkey_vk) != (old.hotkey_mods, old.hotkey_vk) && !app().no_hotkey {
        let ok = s.hotkey_mods & 0b1011 != 0 && app::register_hotkey(app().host, s.hotkey_mods, s.hotkey_vk);
        if !ok {
            app().hotkey_ok = app::register_hotkey(app().host, old.hotkey_mods, old.hotkey_vk);
            crate::ui::message_box(hwnd, t(S::HotkeyInvalid), true);
            return false;
        }
        app().hotkey_ok = true;
    }
    if form::is_checked(ctl(ID_AUTOSTART)) != autostart::is_enabled() {
        autostart::set(form::is_checked(ctl(ID_AUTOSTART)));
    }
    strings::set_english(s.lang == Lang::En);
    *state::SETTINGS.write().unwrap() = s.clone();
    let list = list_items();
    state::set_exclusions(&list);
    let _ = app().writer.send(WriterMsg::SetExclusions(list));
    let _ = app().writer.send(WriterMsg::SaveSettings(s));
    crate::tray::update(app().host, state::PAUSED.load(std::sync::atomic::Ordering::SeqCst));
    true
}

fn close(hwnd: HWND) {
    let r = unsafe { DestroyWindow(hwnd) };
    crate::log::event("settings.close", &format!("{r:?}"));
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                match id {
                    x if x == IDOK.0 => {
                        let ok = save(hwnd);
                        crate::log::event("settings.save", if ok { "ok" } else { "rejected" });
                        if ok {
                            close(hwnd);
                        }
                    }
                    x if x == IDCANCEL.0 => close(hwnd),
                    ID_CLEARNOW if code == BN_CLICKED => app::confirm_clear(hwnd),
                    ID_FOLDER if code == BN_CLICKED => app::open_data_folder(),
                    ID_ADD if code == BN_CLICKED => {
                        let mut exe = form::get_text(ctl(ID_NEWEXE)).trim().to_lowercase();
                        if !exe.is_empty() {
                            if !exe.ends_with(".exe") {
                                exe.push_str(".exe");
                            }
                            add_list_item(&exe);
                            form::set_text(ctl(ID_NEWEXE), "");
                        }
                    }
                    ID_REMOVE if code == BN_CLICKED => {
                        let list = ctl(ID_LIST);
                        let sel = SendMessageW(list, LB_GETCURSEL, None, None).0;
                        if sel >= 0 {
                            SendMessageW(list, LB_DELETESTRING, Some(WPARAM(sel as usize)), None);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                close(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                form::unregister_modeless(hwnd);
                WIN.with(|w| {
                    if let Some(c) = w.borrow_mut().take() {
                        let _ = DeleteObject(c.form.font.into());
                        let _ = DeleteObject(c.bold.into());
                    }
                });
                app::trim_memory();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
