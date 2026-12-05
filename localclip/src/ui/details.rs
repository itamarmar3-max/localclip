//! Details window: full text (JSON pretty-printed, HTML as plain text only), image
//! viewer with zoom/pan, file list, and metadata. Opening it never changes the
//! clipboard; only the "Copy" button does.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL};
use windows::Win32::UI::Controls::Dialogs::{GetSaveFileNameW, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::classify;
use crate::clip_write::{self, Mode};
use crate::db;
use crate::model::*;
use crate::state;
use crate::strings::{S, t};
use crate::ui::form::{self, Form};
use crate::ui::gfx::{self, Gfx};
use crate::ui::theme;
use crate::util::{self, WStr};

const CLASS: &str = "LocalClipDetails";
const ID_COPY: i32 = 101;
const ID_OPEN: i32 = 102;
const ID_EXTRA: i32 = 103;
const ID_CLOSE: i32 = 2; // IDCANCEL, so Esc closes

struct Details {
    full: ClipFull,
    form: Form,
    meta: HWND,
    edit: HWND,
    buttons: Vec<HWND>,
    gfx: Option<Gfx>,
    rt: Option<ID2D1HwndRenderTarget>,
    bitmap: Option<ID2D1Bitmap>,
    zoom: f32,
    fit: bool,
    offset: (f32, f32),
    drag: Option<(i32, i32, (f32, f32))>,
    mono_font: HFONT,
}

fn blob_path(full: &ClipFull) -> Option<std::path::PathBuf> {
    full.blob.as_ref().map(|b| db::blobs_dir(&state::data_dir()).join(b))
}

fn fmt_time(ts: i64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let ft_val = (ts as u64 * 10_000) + 116_444_736_000_000_000;
    let ft = FILETIME { dwLowDateTime: ft_val as u32, dwHighDateTime: (ft_val >> 32) as u32 };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    unsafe {
        if FileTimeToSystemTime(&ft, &mut utc).is_err() || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err() {
            return String::new();
        }
    }
    format!("{:02}/{:02}/{} {:02}:{:02}", local.wDay, local.wMonth, local.wYear, local.wHour, local.wMinute)
}

pub fn human_size(b: i64) -> String {
    let b = b as f64;
    if b < 1024.0 {
        format!("{b:.0} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{:.1} MB", b / 1024.0 / 1024.0)
    }
}

fn kind_label(r: &ClipRow) -> &'static str {
    match r.kind {
        Kind::Image => t(S::BImage),
        Kind::Files => t(S::BFiles),
        Kind::Text if r.flags & F_URL != 0 => t(S::BUrl),
        Kind::Text if r.flags & F_JSON != 0 => t(S::BJson),
        Kind::Text if r.flags & F_RICH != 0 => t(S::BRich),
        Kind::Text => t(S::BText),
    }
}

fn metadata(full: &ClipFull) -> String {
    let r = &full.row;
    let source = r.source_exe.as_deref().map(util::pretty_app_name).unwrap_or_else(|| t(S::UnknownSource).to_string());
    let source = match &full.source_title {
        Some(title) if !title.is_empty() => format!("{source} — {}", title.chars().take(80).collect::<String>()),
        _ => source,
    };
    let mut kind = kind_label(r).to_string();
    if r.kind == Kind::Image {
        kind = format!("{kind} {}×{}", r.width, r.height);
    }
    let mut s = format!(
        "{}: {}    {}: {}    {}: {}\r\n{}: {}    {}: {}    {}: {}    {}: {}",
        t(S::Kind),
        kind,
        t(S::Size),
        human_size(r.byte_size),
        t(S::Source),
        source,
        t(S::Created),
        fmt_time(r.created_at),
        t(S::LastCopied),
        fmt_time(r.last_copied_at),
        t(S::Copies),
        r.copy_count,
        t(S::Uses),
        r.use_count
    );
    if r.flags & F_RICH != 0 {
        s.push_str("\r\n");
        s.push_str(t(S::RichAsText));
    }
    s
}

fn body_text(full: &ClipFull) -> String {
    match full.row.kind {
        Kind::Text => {
            let text = full.text.clone().unwrap_or_default();
            let text = if full.row.flags & F_JSON != 0 { classify::pretty_json(&text) } else { text };
            text.replace("\r\n", "\n").replace('\n', "\r\n")
        }
        Kind::Files => full
            .files
            .iter()
            .map(|f| {
                let exists = std::path::Path::new(&f.path).exists();
                let size = f.size.map(human_size).unwrap_or_default();
                format!("{}{}{}", f.path, if size.is_empty() { String::new() } else { format!("    ({size})") }, if exists { "" } else { "    ⚠" })
            })
            .collect::<Vec<_>>()
            .join("\r\n"),
        Kind::Image => String::new(),
    }
}

pub fn open(full: ClipFull) {
    form::register_class(CLASS, Some(proc_));
    let title = WStr::new(t(S::DetailsTitle));
    let class = WStr::new(CLASS);
    let (x, y, w, h, dpi) = form::centered_rect(820.0, 600.0);
    unsafe {
        let Ok(hwnd) = CreateWindowExW(
            form::layout_ex(),
            class.pcwstr(),
            title.pcwstr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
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
        let meta = f.control(w!("EDIT"), &metadata(&full), WINDOW_STYLE((ES_MULTILINE | ES_READONLY) as u32), WINDOW_EX_STYLE(0), -1, 0.0, 0.0, 10.0, 10.0);
        let mut edit = HWND::default();
        let mut mono = HFONT::default();
        if full.row.kind != Kind::Image {
            let text = body_text(&full);
            let rtl = classify::is_rtl(&text);
            let mut ex = WINDOW_EX_STYLE(0);
            if rtl != crate::strings::is_rtl_ui() {
                // Content direction differs from the (mirrored) window layout.
                ex = if rtl { WS_EX_RTLREADING | WS_EX_RIGHT } else { WINDOW_EX_STYLE(0) };
            }
            edit = f.control(
                w!("EDIT"),
                "",
                WS_TABSTOP | WS_BORDER | WS_VSCROLL | WS_HSCROLL | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL | ES_AUTOHSCROLL) as u32),
                ex,
                -1,
                0.0,
                0.0,
                10.0,
                10.0,
            );
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(0)), None);
            form::set_text(edit, &text);
            if full.row.flags & F_JSON != 0 {
                mono = form::ui_font(dpi, 10.0, "Consolas");
                SendMessageW(edit, WM_SETFONT, Some(WPARAM(mono.0 as usize)), Some(LPARAM(1)));
            }
            let _ = SetWindowSubclass(edit, Some(edit_proc), 2, 0);
        }
        let mut buttons = vec![f.button(t(S::Copy), ID_COPY, 0.0, 0.0, 110.0, false)];
        match full.row.kind {
            Kind::Image => {
                buttons.push(f.button(t(S::OpenFile), ID_OPEN, 0.0, 0.0, 110.0, false));
                buttons.push(f.button(t(S::SaveImageAs), ID_EXTRA, 0.0, 0.0, 150.0, false));
            }
            Kind::Files => {
                buttons.push(f.button(t(S::OpenFile), ID_OPEN, 0.0, 0.0, 110.0, false));
                buttons.push(f.button(t(S::OpenLocation), ID_EXTRA, 0.0, 0.0, 150.0, false));
            }
            Kind::Text if full.row.flags & F_URL != 0 => buttons.push(f.button(t(S::OpenFile), ID_OPEN, 0.0, 0.0, 110.0, false)),
            Kind::Text => {}
        }
        buttons.push(f.button(t(S::Close), ID_CLOSE, 0.0, 0.0, 110.0, true));
        let is_image = full.row.kind == Kind::Image;
        let d = Box::new(Details {
            full,
            form: f,
            meta,
            edit,
            buttons,
            gfx: if is_image { Gfx::new().ok() } else { None },
            rt: None,
            bitmap: None,
            zoom: 1.0,
            fit: true,
            offset: (0.0, 0.0),
            drag: None,
            mono_font: mono,
        });
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(d) as isize);
        layout(hwnd);
        form::register_modeless(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if !edit.is_invalid() {
            let _ = SetFocus(Some(edit));
        }
    }
}

fn state_of(hwnd: HWND) -> Option<&'static mut Details> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Details;
    if p.is_null() { None } else { Some(unsafe { &mut *p }) }
}

fn layout(hwnd: HWND) {
    let Some(d) = state_of(hwnd) else { return };
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let s = |v: f32| d.form.s(v);
        let (cw, ch) = (rc.right, rc.bottom);
        let meta_h = s(if d.full.row.flags & F_RICH != 0 { 64.0 } else { 46.0 });
        let _ = MoveWindow(d.meta, s(14.0), s(10.0), cw - s(28.0), meta_h, true);
        let top = s(10.0) + meta_h + s(6.0);
        let bottom = ch - s(48.0);
        if !d.edit.is_invalid() {
            let _ = MoveWindow(d.edit, s(14.0), top, cw - s(28.0), bottom - top, true);
        }
        let mut x = s(14.0);
        for b in &d.buttons {
            let mut br = RECT::default();
            let _ = GetWindowRect(*b, &mut br);
            let bw = br.right - br.left;
            let _ = MoveWindow(*b, x, ch - s(40.0), bw, s(28.0), true);
            x += bw + s(8.0);
        }
        if let Some(rt) = &d.rt {
            let _ = rt.Resize(&D2D_SIZE_U { width: cw.max(1) as u32, height: ch.max(1) as u32 });
        }
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

/// Image area in DIPs (client minus metadata and buttons).
fn image_area(hwnd: HWND, d: &Details) -> (f32, f32, f32, f32) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut rc);
    }
    let sc = d.form.dpi / 96.0;
    let (cw, ch) = (rc.right as f32 / sc, rc.bottom as f32 / sc);
    let top = 10.0 + 46.0 + 6.0;
    (14.0, top, cw - 28.0, ch - 48.0 - top)
}

fn paint_image(hwnd: HWND) {
    let Some(d) = state_of(hwnd) else { return };
    let Some(g) = &d.gfx else { return };
    if d.rt.is_none() {
        d.rt = g.render_target(hwnd, d.form.dpi).ok();
        d.bitmap = None;
    }
    let Some(rt) = d.rt.clone() else { return };
    if d.bitmap.is_none() {
        if let (Some(path), Some(wic)) = (blob_path(&d.full), crate::imaging::factory()) {
            if let Some(conv) = crate::imaging::load_for_d2d(&wic, &path) {
                d.bitmap = unsafe { rt.CreateBitmapFromWicBitmap(&conv, None).ok() };
            }
        }
    }
    let (ax, ay, aw, ah) = image_area(hwnd, d);
    unsafe {
        rt.BeginDraw();
        let face = GetSysColor(COLOR_BTNFACE);
        let rgb = ((face & 0xFF) << 16) | (face & 0xFF00) | ((face >> 16) & 0xFF);
        rt.Clear(Some(&theme::color(rgb)));
        if let Ok(brush) = rt.CreateSolidColorBrush(&theme::color(0x202024), None) {
            rt.FillRectangle(&gfx::rect(ax, ay, aw, ah), &brush);
        }
        if let Some(bmp) = &d.bitmap {
            let sz = bmp.GetSize();
            let fit_zoom = (aw / sz.width).min(ah / sz.height).min(1.0);
            if d.fit {
                d.zoom = fit_zoom;
                d.offset = (0.0, 0.0);
            }
            let (w, h) = (sz.width * d.zoom, sz.height * d.zoom);
            let x = ax + (aw - w) / 2.0 + d.offset.0;
            let y = ay + (ah - h) / 2.0 + d.offset.1;
            rt.PushAxisAlignedClip(&gfx::rect(ax, ay, aw, ah), D2D1_ANTIALIAS_MODE_ALIASED);
            let mode = if d.zoom >= 2.0 { D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR } else { D2D1_BITMAP_INTERPOLATION_MODE_LINEAR };
            rt.DrawBitmap(bmp, Some(&gfx::rect(x, y, w, h)), 1.0, mode, None);
            rt.PopAxisAlignedClip();
        }
        if rt.EndDraw(None, None).is_err() {
            d.rt = None;
        }
    }
}

pub fn open_item(full: &ClipFull) {
    let target = match full.row.kind {
        Kind::Image => blob_path(full).map(|p| p.to_string_lossy().to_string()),
        Kind::Files => full.files.iter().find(|f| std::path::Path::new(&f.path).exists()).map(|f| f.path.clone()),
        Kind::Text => full.text.as_ref().map(|t| t.trim().to_string()).filter(|t| {
            let l = t.to_ascii_lowercase();
            l.starts_with("http://") || l.starts_with("https://") || l.starts_with("www.") || l.starts_with("mailto:")
        }).map(|t| if t.to_ascii_lowercase().starts_with("www.") { format!("https://{t}") } else { t }),
    };
    if let Some(target) = target {
        let w = WStr::new(&target);
        unsafe {
            ShellExecuteW(None, w!("open"), w.pcwstr(), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

pub fn open_location(full: &ClipFull) {
    let path = match full.row.kind {
        Kind::Files => full.files.iter().find(|f| std::path::Path::new(&f.path).exists()).map(|f| f.path.clone()),
        Kind::Image => blob_path(full).map(|p| p.to_string_lossy().to_string()),
        Kind::Text => None,
    };
    if let Some(p) = path {
        let args = WStr::new(&format!("/select,\"{p}\""));
        unsafe {
            ShellExecuteW(None, w!("open"), w!("explorer.exe"), args.pcwstr(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }
}

pub fn save_image_as(owner: HWND, full: &ClipFull) {
    let Some(src) = blob_path(full) else { return };
    let mut file = vec![0u16; 1024];
    let default_name: Vec<u16> = "image.png".encode_utf16().collect();
    file[..default_name.len()].copy_from_slice(&default_name);
    let filter: Vec<u16> = "PNG\0*.png\0\0".encode_utf16().collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: windows::core::PWSTR(file.as_mut_ptr()),
        nMaxFile: file.len() as u32,
        lpstrDefExt: w!("png"),
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    unsafe {
        if GetSaveFileNameW(&mut ofn).as_bool() {
            let dest = util::from_wide(&file);
            let _ = std::fs::copy(&src, dest);
        }
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        if msg == WM_KEYDOWN && wparam.0 == 'A' as usize && GetKeyState(VK_CONTROL.0 as i32) < 0 {
            SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            return LRESULT(0);
        }
        if msg == WM_CHAR && wparam.0 == 1 {
            return LRESULT(0); // swallow the Ctrl+A control character
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE => {
                layout(hwnd);
                LRESULT(0)
            }
            WM_PAINT => {
                let is_image = state_of(hwnd).is_some_and(|d| d.full.row.kind == Kind::Image);
                if is_image {
                    let mut ps = PAINTSTRUCT::default();
                    BeginPaint(hwnd, &mut ps);
                    paint_image(hwnd);
                    let _ = EndPaint(hwnd, &ps);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_ERASEBKGND if state_of(hwnd).is_some_and(|d| d.full.row.kind == Kind::Image) => LRESULT(1),
            WM_CTLCOLORSTATIC => {
                // Read-only edits use the dialog background.
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEWHEEL => {
                if let Some(d) = state_of(hwnd) {
                    if d.full.row.kind == Kind::Image {
                        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                        let factor = if delta > 0.0 { 1.15 } else { 1.0 / 1.15 };
                        d.fit = false;
                        d.zoom = (d.zoom * factor).clamp(0.05, 16.0);
                        d.offset = (d.offset.0 * factor, d.offset.1 * factor);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDBLCLK => {
                if let Some(d) = state_of(hwnd) {
                    d.fit = !d.fit;
                    if !d.fit {
                        d.zoom = 1.0;
                        d.offset = (0.0, 0.0);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if let Some(d) = state_of(hwnd) {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    d.drag = Some((x, y, d.offset));
                    SetCapture(hwnd);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if let Some(d) = state_of(hwnd) {
                    if let Some((sx, sy, start)) = d.drag {
                        let x = (lparam.0 & 0xFFFF) as i16 as i32;
                        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                        let sc = d.form.dpi / 96.0;
                        let mut dx = (x - sx) as f32 / sc;
                        if crate::strings::is_rtl_ui() {
                            dx = -dx; // mirrored client coordinates
                        }
                        d.fit = false;
                        d.offset = (start.0 + dx, start.1 + (y - sy) as f32 / sc);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(d) = state_of(hwnd) {
                    d.drag = None;
                }
                let _ = ReleaseCapture();
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                if let Some(d) = state_of(hwnd) {
                    match id {
                        ID_COPY => {
                            let _ = clip_write::put(crate::app::app().host, &d.full, Mode::Normal);
                        }
                        ID_OPEN => open_item(&d.full),
                        ID_EXTRA => {
                            if d.full.row.kind == Kind::Image {
                                save_image_as(hwnd, &d.full);
                            } else {
                                open_location(&d.full);
                            }
                        }
                        ID_CLOSE => {
                            let _ = DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                if let Some(d) = state_of(hwnd) {
                    d.form.dpi = (wparam.0 & 0xFFFF) as f32;
                    d.rt = None;
                    let r = &*(lparam.0 as *const RECT);
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                form::unregister_modeless(hwnd);
                let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Details;
                if !p.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let d = Box::from_raw(p);
                    let _ = DeleteObject(d.form.font.into());
                    if !d.mono_font.is_invalid() {
                        let _ = DeleteObject(d.mono_font.into());
                    }
                }
                crate::app::trim_memory();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
