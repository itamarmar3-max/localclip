//! The history popup: search box, filter tabs, horizontal card strip, footer.
//!
//! The window is created once and kept hidden between uses. Everything heavy —
//! Direct2D target, brushes, fonts, thumbnails, the read connection and the rows —
//! exists only while it is visible and is released (plus a working-set trim) on hide.

use std::collections::HashMap;
use std::sync::atomic::{AtomicPtr, Ordering};

use rusqlite::Connection;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::IWICImagingFactory;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::app::{self, app};
use crate::classify::is_rtl;
use crate::clip_write::{self, Mode, WriteError};
use crate::db::{self, Filter, Query, Stats};
use crate::imaging;
use crate::model::*;
use crate::paste::{self, PasteResult};
use crate::state;
use crate::strings::{self, S, t, tf};
use crate::tray;
use crate::ui::gfx::{self, Gfx, rect, rrect};
use crate::ui::theme::{self, Palette, color, color_a};
use crate::util::{self, WStr};
use crate::writer::WriterMsg;

const CLASS: &str = "LocalClipPopup";
const EDIT_ID: usize = 10;

// Layout, in DIPs.
const PAD: f32 = 14.0;
const TOP_H: f32 = 36.0;
const SEARCH_W: f32 = 300.0;
const CARDS_Y: f32 = PAD + TOP_H + 12.0;
const CARD_W: f32 = 214.0;
const CARD_H: f32 = 224.0;
const GAP: f32 = 12.0;
const FOOTER_H: f32 = 30.0;
const WIN_H: f32 = CARDS_Y + CARD_H + 10.0 + FOOTER_H;
const MAX_W: f32 = 1160.0;
const PAGE: i64 = 200;
const THUMB_CACHE: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Paste,
    PastePlain,
    CopyOnly,
}

struct Res {
    rt: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    f_text: IDWriteTextFormat,
    f_title: IDWriteTextFormat,
    f_small: IDWriteTextFormat,
    f_badge: IDWriteTextFormat,
    f_tab: IDWriteTextFormat,
    f_icon: IDWriteTextFormat,
    f_icon_small: IDWriteTextFormat,
    f_empty: IDWriteTextFormat,
}

#[derive(Clone, Copy, PartialEq)]
enum Hit {
    None,
    Card(usize),
    CardInfo(usize),
    Tab(usize),
    Plus,
}

pub struct Popup {
    hwnd: HWND,
    edit: HWND,
    prev: HWND,
    visible: bool,
    dpi: f32,
    w: f32,
    gfx: Option<Gfx>,
    res: Option<Res>,
    wic: Option<IWICImagingFactory>,
    reader: Option<Connection>,
    pal: Palette,
    rtl: bool,
    query: String,
    filter: Filter,
    rows: Vec<ClipRow>,
    all_loaded: bool,
    sel: usize,
    first: usize,
    hover: Hit,
    stats: Stats,
    show_help: bool,
    suppress_hide: bool,
    thumbs: Vec<(i64, ID2D1Bitmap)>,
    missing: HashMap<i64, bool>,
    tab_rects: Vec<D2D_RECT_F>,
    /// Default tabs followed by the user's folders.
    tabs: Vec<(Filter, String)>,
    plus_rect: Option<D2D_RECT_F>,
    /// Accumulated wheel / touchpad delta not yet turned into card moves.
    /// Accumulated mouse-wheel delta (whole notches move one card).
    wheel_acc: i32,
    /// Horizontal scroll offset of the card strip, in DIPs (0 = newest card at the start).
    scroll_px: f32,
    edit_brush: HBRUSH,
    edit_font: HFONT,
    swallow_char: bool,
    /// True while the current key event is an auto-repeat (key held down).
    key_repeat: bool,
    /// Items deleted while the window is open, newest last (Ctrl+Z restores).
    undo: Vec<i64>,
    shown_at: Option<std::time::Instant>,
}

static POPUP: AtomicPtr<Popup> = AtomicPtr::new(std::ptr::null_mut());

fn popup() -> Option<&'static mut Popup> {
    let p = POPUP.load(Ordering::SeqCst);
    if p.is_null() { None } else { Some(unsafe { &mut *p }) }
}

const DEFAULT_TABS: [Filter; 5] = [Filter::All, Filter::Text, Filter::Images, Filter::Files, Filter::Pinned];

/// Wheel units per card. A mouse notch is 120; touchpads send many small deltas,
/// so they need more travel per card to stay readable.
const WHEEL_STEP_MOUSE: i32 = 120;
/// Touchpad: DIPs of strip movement per wheel unit. The strip follows the finger
/// continuously (like Windows' own lists); the OS supplies the inertia after a swipe.
const TOUCHPAD_PX_PER_UNIT: f32 = 0.5;
const STRIDE: f32 = CARD_W + GAP;
const MAX_TAB_NAME: usize = 18;

fn default_label(f: Filter) -> &'static str {
    match f {
        Filter::All => t(S::TabAll),
        Filter::Text => t(S::TabText),
        Filter::Images => t(S::TabImages),
        Filter::Files => t(S::TabFiles),
        Filter::Pinned => t(S::TabPinned),
        Filter::Folder(_) => "",
    }
}

// ---------------------------------------------------------------- public API

pub fn is_visible() -> bool {
    popup().is_some_and(|p| p.visible)
}

pub fn owns(hwnd: HWND) -> bool {
    popup().is_some_and(|p| p.hwnd == hwnd || p.edit == hwnd)
}

pub fn toggle(prev: Option<HWND>) {
    if is_visible() { hide_restore() } else { show(prev) }
}

pub fn show(prev: Option<HWND>) {
    if popup().is_none() && !create() {
        return;
    }
    let p = popup().unwrap();
    if p.visible {
        unsafe {
            let _ = SetForegroundWindow(p.hwnd);
            let _ = SetFocus(Some(p.edit));
        }
        return;
    }
    p.shown_at = Some(std::time::Instant::now());
    let fg = prev.unwrap_or_else(|| unsafe { GetForegroundWindow() });
    p.prev = if owns(fg) || fg == app().host { HWND::default() } else { fg };
    let s = state::settings();
    p.pal = theme::palette(s.theme);
    p.rtl = strings::is_rtl_ui();
    p.query.clear();
    p.filter = Filter::All;
    p.sel = 0;
    p.first = 0;
    p.show_help = false;
    p.hover = Hit::None;
    p.reader = db::Db::open_reader(&state::data_dir()).ok();
    p.wheel_acc = 0;
    p.load_tabs();
    p.wic = imaging::factory();
    if p.gfx.is_none() {
        p.gfx = Gfx::new().ok();
    }
    p.reload(false);
    p.place();
    let focus = state::FOCUS_ID.swap(0, Ordering::SeqCst);
    if focus != 0 {
        p.focus_item(focus);
    }
    p.style_edit();
    unsafe {
        let _ = SetWindowTextW(p.edit, PCWSTR::null());
        let _ = SetWindowPos(p.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = ShowWindow(p.hwnd, SW_SHOW);
        let _ = SetForegroundWindow(p.hwnd);
        let _ = SetFocus(Some(p.edit));
    }
    p.visible = true;
}

/// Hides the popup and gives focus back to the window that was active before it
/// (used for Esc and the toggle hotkey, never when the user clicked elsewhere).
pub fn hide_restore() {
    let prev = popup().filter(|p| p.visible).map(|p| p.prev);
    hide();
    if let Some(prev) = prev {
        unsafe {
            if !prev.is_invalid() && IsWindow(Some(prev)).as_bool() {
                let _ = SetForegroundWindow(prev);
            }
        }
    }
}

pub fn hide() {
    let Some(p) = popup() else { return };
    if !p.visible {
        return;
    }
    p.visible = false;
    crate::log::event("popup.close", &format!("sel={}", p.sel));
    unsafe {
        let _ = ShowWindow(p.hwnd, SW_HIDE);
    }
    if !p.undo.is_empty() {
        p.undo.clear();
        let _ = app().writer.send(WriterMsg::PurgeTrash);
    }
    p.release();
    app::trim_memory();
}

/// Reloads rows (e.g. after the writer changed the database).
pub fn refresh(data_changed: bool) {
    let Some(p) = popup() else { return };
    if !p.visible {
        return;
    }
    if data_changed {
        p.load_tabs();
        let keep = p.rows.get(p.sel).map(|r| r.id);
        p.reload(true);
        if let Some(id) = keep {
            if let Some(i) = p.rows.iter().position(|r| r.id == id) {
                p.sel = i;
            }
        }
        p.clamp();
    }
    p.invalidate();
}

/// Pre-loads the drawing libraries and fonts shortly after startup so the first
/// open is as fast as later ones. Factories stay alive (a few MB) for the whole run.
pub fn warm_up() {
    if popup().is_none() && !create() {
        return;
    }
    let p = popup().unwrap();
    if p.gfx.is_none() {
        p.gfx = Gfx::new().ok();
    }
    if let Some(g) = &p.gfx {
        if let Ok(f) = g.format("Segoe UI", 13.0, DWRITE_FONT_WEIGHT_NORMAL) {
            let _ = g.layout("שלום Hello 123", &f, 200.0, 40.0, true, true);
        }
        if let Ok(f) = g.format(g.icon_family, 15.0, DWRITE_FONT_WEIGHT_NORMAL) {
            let _ = g.layout("\u{E721}", &f, 40.0, 40.0, false, false);
        }
        // One off-screen draw loads Direct3D and the GPU driver ahead of time.
        if let Ok(rt) = g.render_target(p.hwnd, 96.0) {
            unsafe {
                rt.BeginDraw();
                rt.Clear(None);
                let _ = rt.EndDraw(None, None);
            }
        }
    }
    drop(imaging::factory());
}

pub fn destroy() {
    let p = POPUP.swap(std::ptr::null_mut(), Ordering::SeqCst);
    if !p.is_null() {
        unsafe {
            let b = Box::from_raw(p);
            let _ = DestroyWindow(b.hwnd);
            let _ = DeleteObject(b.edit_brush.into());
            let _ = DeleteObject(b.edit_font.into());
        }
    }
}

// ---------------------------------------------------------------- creation

fn create() -> bool {
    unsafe {
        let Ok(hm) = GetModuleHandleW(None) else { return false };
        let hinst: HINSTANCE = hm.into();
        let class = WStr::new(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class.pcwstr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            class.pcwstr(),
            windows::core::w!("LocalClip"),
            WS_POPUP | WS_CLIPCHILDREN,
            0,
            0,
            100,
            100,
            None,
            None,
            Some(hinst),
            None,
        ) else {
            return false;
        };
        let Ok(edit) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            windows::core::w!("EDIT"),
            PCWSTR::null(),
            WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            0,
            0,
            10,
            10,
            Some(hwnd),
            Some(HMENU(EDIT_ID as *mut _)),
            Some(hinst),
            None,
        ) else {
            return false;
        };
        let _ = SetWindowSubclass(edit, Some(edit_proc), 1, 0);
        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as *const _, 4);
        let p = Box::new(Popup {
            hwnd,
            edit,
            prev: HWND::default(),
            visible: false,
            dpi: 96.0,
            w: 900.0,
            gfx: None,
            res: None,
            wic: None,
            reader: None,
            pal: theme::palette(crate::settings::Theme::System),
            rtl: true,
            query: String::new(),
            filter: Filter::All,
            rows: Vec::new(),
            all_loaded: false,
            sel: 0,
            first: 0,
            hover: Hit::None,
            stats: Stats::default(),
            show_help: false,
            suppress_hide: false,
            thumbs: Vec::new(),
            missing: HashMap::new(),
            tab_rects: Vec::new(),
            tabs: Vec::new(),
            plus_rect: None,
            wheel_acc: 0,
            scroll_px: 0.0,
            edit_brush: HBRUSH::default(),
            edit_font: HFONT::default(),
            swallow_char: false,
            key_repeat: false,
            undo: Vec::new(),
            shown_at: None,
        });
        POPUP.store(Box::into_raw(p), Ordering::SeqCst);
        true
    }
}

impl Popup {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    fn px(&self, dip: f32) -> i32 {
        (dip * self.scale()).round() as i32
    }

    /// Mirrors a start-based x coordinate in RTL layouts.
    fn mx(&self, x: f32, w: f32) -> f32 {
        if self.rtl { self.w - x - w } else { x }
    }

    fn place(&mut self) {
        unsafe {
            let mut mon = HMONITOR::default();
            if !self.prev.is_invalid() && IsWindowVisible(self.prev).as_bool() {
                mon = MonitorFromWindow(self.prev, MONITOR_DEFAULTTONEAREST);
            }
            if mon.is_invalid() {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            }
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.dpi = dx as f32;
            let work = mi.rcWork;
            let work_w = (work.right - work.left) as f32 / self.scale();
            self.w = (work_w - 40.0).clamp(480.0, MAX_W);
            let (w, h) = (self.px(self.w), self.px(WIN_H));
            let x = work.left + ((work.right - work.left) - w) / 2;
            let y = work.bottom - h - self.px(16.0);
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE);
            let border = theme::colorref(self.pal.border);
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_BORDER_COLOR, &border as *const _ as *const _, 4);
            // Search box (native EDIT) inside the drawn rounded field.
            let icon_room = 30.0;
            let ex = self.mx(PAD + if self.rtl { 10.0 } else { icon_room }, SEARCH_W - icon_room - 10.0);
            let font_px = self.px(14.0);
            let eh = font_px + self.px(6.0);
            let ey = self.px(PAD) + (self.px(TOP_H) - eh) / 2;
            let _ = MoveWindow(self.edit, self.px(ex), ey, self.px(SEARCH_W - icon_room - 10.0), eh, true);
        }
        self.res = None;
    }

    fn style_edit(&mut self) {
        unsafe {
            if !self.edit_font.is_invalid() {
                let _ = DeleteObject(self.edit_font.into());
            }
            if !self.edit_brush.is_invalid() {
                let _ = DeleteObject(self.edit_brush.into());
            }
            self.edit_font = CreateFontW(
                -self.px(14.0),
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
                windows::core::w!("Segoe UI"),
            );
            self.edit_brush = CreateSolidBrush(theme::colorref(self.pal.input));
            SendMessageW(self.edit, WM_SETFONT, Some(WPARAM(self.edit_font.0 as usize)), Some(LPARAM(1)));
            let mut ex = GetWindowLongW(self.edit, GWL_EXSTYLE) as u32;
            let rtl_bits = (WS_EX_RTLREADING | WS_EX_RIGHT).0;
            if self.rtl { ex |= rtl_bits } else { ex &= !rtl_bits }
            SetWindowLongW(self.edit, GWL_EXSTYLE, ex as i32);
            let cue = WStr::new(t(S::SearchPlaceholder));
            SendMessageW(self.edit, EM_SETCUEBANNER, Some(WPARAM(1)), Some(LPARAM(cue.pcwstr().0 as isize)));
        }
    }

    fn release(&mut self) {
        self.res = None;
        self.thumbs.clear();
        self.missing.clear();
        self.rows = Vec::new();
        self.reader = None;
        self.wic = None;
    }

    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    // ------------------------------------------------------------ data

    fn query_for(&self, offset: i64) -> Query {
        let s = state::settings();
        Query {
            text: self.query.clone(),
            filter: self.filter,
            pinned_first: s.pinned_first,
            sort_by_use: s.sort_by_use,
            limit: PAGE,
            offset,
        }
    }

    fn reload(&mut self, keep_count: bool) {
        let Some(conn) = &self.reader else {
            self.rows.clear();
            return;
        };
        let want = if keep_count { (self.rows.len() as i64).max(PAGE) } else { PAGE };
        let mut q = self.query_for(0);
        q.limit = want;
        self.rows = db::search(conn, &q).unwrap_or_default();
        self.all_loaded = (self.rows.len() as i64) < want;
        self.stats = db::stats(conn).unwrap_or_default();
        self.thumbs.retain(|(id, _)| self.rows.iter().any(|r| r.id == *id));
        if !keep_count {
            self.sel = 0;
            self.first = 0;
            self.scroll_px = 0.0;
        }
        self.clamp();
    }

    fn load_more(&mut self) {
        if self.all_loaded {
            return;
        }
        let Some(conn) = &self.reader else { return };
        let more = db::search(conn, &self.query_for(self.rows.len() as i64)).unwrap_or_default();
        self.all_loaded = (more.len() as i64) < PAGE;
        self.rows.extend(more);
    }

    fn visible_count(&self) -> usize {
        (((self.w - 2.0 * PAD + GAP) / (CARD_W + GAP)).floor() as usize).max(1)
    }

    fn clamp(&mut self) {
        if self.rows.is_empty() {
            self.sel = 0;
            self.first = 0;
            return;
        }
        self.sel = self.sel.min(self.rows.len() - 1);
        let view = self.view_w();
        let start = self.sel as f32 * STRIDE;
        if start < self.scroll_px {
            self.scroll_px = start;
        } else if start + CARD_W > self.scroll_px + view {
            self.scroll_px = start + CARD_W - view;
        }
        self.scroll_px = self.scroll_px.clamp(0.0, self.max_scroll());
        self.first = self.first_full();
    }

    /// Width of the card strip in DIPs.
    fn view_w(&self) -> f32 {
        self.w - 2.0 * PAD
    }

    fn max_scroll(&self) -> f32 {
        (self.rows.len() as f32 * STRIDE - GAP - self.view_w()).max(0.0)
    }

    /// Index of the first card that is fully visible at the current offset.
    fn first_full(&self) -> usize {
        ((self.scroll_px / STRIDE) - 0.001).ceil().max(0.0) as usize
    }

    /// Row indexes that are at least partly on screen.
    fn drawn_range(&self) -> std::ops::Range<usize> {
        let start = (self.scroll_px / STRIDE).floor().max(0.0) as usize;
        let end = (start + self.visible_count() + 2).min(self.rows.len());
        start.min(end)..end
    }

    /// Moves the strip by `dx` DIPs (positive = toward older items); the
    /// selection follows the first fully visible card.
    fn scroll_by(&mut self, dx: f32) {
        if self.rows.is_empty() {
            return;
        }
        self.scroll_px = (self.scroll_px + dx).clamp(0.0, self.max_scroll());
        if (self.scroll_px / STRIDE) as usize + self.visible_count() + 20 >= self.rows.len() {
            self.load_more();
        }
        self.first = self.first_full().min(self.rows.len() - 1);
        self.sel = self.first;
        self.invalidate();
    }

    fn move_sel(&mut self, delta: i64) {
        if self.rows.is_empty() {
            return;
        }
        let target = (self.sel as i64 + delta).max(0) as usize;
        if target + 20 >= self.rows.len() {
            self.load_more();
        }
        self.sel = target.min(self.rows.len() - 1);
        self.clamp();
        self.invalidate();
    }

    /// Selects (and scrolls to) an item by id, loading further pages if needed.
    fn focus_item(&mut self, id: i64) {
        for _ in 0..25 {
            if let Some(i) = self.rows.iter().position(|r| r.id == id) {
                self.sel = i;
                self.clamp();
                return;
            }
            if self.all_loaded {
                return;
            }
            self.load_more();
        }
    }

    fn load_tabs(&mut self) {
        let mut tabs: Vec<(Filter, String)> = DEFAULT_TABS.iter().map(|f| (*f, default_label(*f).to_string())).collect();
        if let Some(conn) = &self.reader {
            for (id, name) in db::folders(conn).unwrap_or_default() {
                tabs.push((Filter::Folder(id), name));
            }
        }
        // The current folder may have been deleted.
        if !tabs.iter().any(|(f, _)| *f == self.filter) {
            self.filter = Filter::All;
            self.reload(false);
        }
        self.tabs = tabs;
    }

    /// Asks for a name and creates a folder. Returns its id.
    fn new_folder(&mut self) -> Option<i64> {
        self.suppress_hide = true;
        let name = crate::ui::dialogs::input_box(self.hwnd, t(S::NewFolder).trim_end_matches('…'), t(S::FolderName), "");
        self.suppress_hide = false;
        self.refocus();
        let name = name?.trim().to_string();
        if name.is_empty() {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = app().writer.send(WriterMsg::CreateFolder(name, tx));
        let id = rx.recv_timeout(std::time::Duration::from_secs(3)).ok()?;
        self.load_tabs();
        Some(id)
    }

    fn refocus(&self) {
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.edit));
        }
    }

    fn folder_menu(&mut self, tab: usize, at: POINT) {
        let Some((Filter::Folder(id), name)) = self.tabs.get(tab).cloned() else { return };
        const F_RENAME: u32 = 1;
        const F_DELETE: u32 = 2;
        const F_EXCLUSIVE: u32 = 3;
        let exclusive = self.reader.as_ref().is_some_and(|c| db::folder_exclusive(c, id));
        let cmd = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let r = WStr::new(t(S::RenameFolder));
            let d = WStr::new(t(S::DeleteFolder));
            let x = WStr::new(t(S::FolderExclusive));
            let _ = AppendMenuW(menu, MF_STRING | if exclusive { MF_CHECKED } else { MF_UNCHECKED }, F_EXCLUSIVE as usize, x.pcwstr());
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, F_RENAME as usize, r.pcwstr());
            let _ = AppendMenuW(menu, MF_STRING, F_DELETE as usize, d.pcwstr());
            let mut flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
            if self.rtl {
                flags |= TPM_LAYOUTRTL | TPM_RIGHTALIGN;
            }
            self.suppress_hide = true;
            let c = TrackPopupMenu(menu, flags, at.x, at.y, Some(0), self.hwnd, None);
            self.suppress_hide = false;
            let _ = DestroyMenu(menu);
            c.0 as u32
        };
        match cmd {
            F_EXCLUSIVE => {
                let _ = app().writer.send(WriterMsg::SetFolderExclusive(id, !exclusive));
            }
            F_RENAME => {
                self.suppress_hide = true;
                let new = crate::ui::dialogs::input_box(self.hwnd, t(S::RenameFolder).trim_end_matches('…'), t(S::FolderName), &name);
                self.suppress_hide = false;
                self.refocus();
                if let Some(new) = new.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
                    let _ = app().writer.send(WriterMsg::RenameFolder(id, new.clone()));
                    if let Some(t) = self.tabs.get_mut(tab) {
                        t.1 = new;
                    }
                    self.invalidate();
                }
            }
            F_DELETE => {
                self.suppress_hide = true;
                let ok = crate::ui::confirm(self.hwnd, &tf(S::ConfirmDeleteFolder, &[&name]));
                self.suppress_hide = false;
                self.refocus();
                if ok {
                    let _ = app().writer.send(WriterMsg::DeleteFolder(id));
                    self.tabs.retain(|(f, _)| *f != Filter::Folder(id));
                    if self.filter == Filter::Folder(id) {
                        self.set_filter(Filter::All);
                    }
                    self.invalidate();
                }
            }
            _ => {}
        }
    }

    /// Turns wheel / touchpad deltas into card moves at a readable pace.
    fn on_wheel(&mut self, delta: i32, toward_older: bool) {
        let signed = if toward_older { delta.abs() } else { -delta.abs() };
        if delta % WHEEL_STEP_MOUSE != 0 {
            // Touchpad: move the strip continuously with the finger.
            self.wheel_acc = 0;
            self.scroll_by(signed as f32 * TOUCHPAD_PX_PER_UNIT);
            return;
        }
        // Mouse wheel: one card per notch.
        if (self.wheel_acc > 0) != (signed > 0) {
            self.wheel_acc = 0;
        }
        self.wheel_acc += signed;
        while self.wheel_acc.abs() >= WHEEL_STEP_MOUSE {
            let dir = self.wheel_acc.signum();
            self.move_sel(dir as i64);
            self.wheel_acc -= dir * WHEEL_STEP_MOUSE;
        }
    }

    fn set_filter(&mut self, f: Filter) {
        if self.filter != f {
            self.filter = f;
            self.reload(false);
            self.invalidate();
        }
    }

    fn on_query_changed(&mut self) {
        let len = unsafe { GetWindowTextLengthW(self.edit) };
        let mut buf = vec![0u16; len as usize + 1];
        let n = unsafe { GetWindowTextW(self.edit, &mut buf) };
        let query = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if query == self.query {
            return; // e.g. clearing an already empty box on open: keep the selection
        }
        self.query = query;
        self.show_help = false;
        self.reload(false);
        self.invalidate();
    }

    fn full(&self, idx: usize) -> Option<ClipFull> {
        let id = self.rows.get(idx)?.id;
        db::get_full(self.reader.as_ref()?, id).ok().flatten()
    }

    // ------------------------------------------------------------ actions

    fn perform(&mut self, idx: usize, action: Action) {
        let Some(full) = self.full(idx) else { return };
        let mode = if action == Action::PastePlain { Mode::PlainText } else { Mode::Normal };
        let host = app().host;
        let result = clip_write::put(host, &full, mode);
        let prev = self.prev;
        hide();
        match result {
            Ok(()) => {
                let _ = app().writer.send(WriterMsg::MarkUsed(full.row.id));
                state::FOCUS_ID.store(full.row.id, Ordering::SeqCst);
                if action == Action::CopyOnly {
                    return;
                }
                let pr = paste::paste_into(prev);
                crate::log::event("paste.result", &format!("{pr:?}"));
                match pr {
                    PasteResult::Pasted => {}
                    PasteResult::Elevated => tray::notice(host, "LocalClip", t(S::ElevatedTarget)),
                    PasteResult::NoTarget => {}
                    PasteResult::FocusFailed | PasteResult::SendFailed => {
                        tray::notice(host, "LocalClip", t(S::CopiedPasteManually))
                    }
                }
            }
            Err(WriteError::FilesMissing) => tray::notice(host, "LocalClip", t(S::FilesMissing)),
            Err(WriteError::Timeout) | Err(WriteError::Locked) => tray::notice(host, "LocalClip", t(S::ClipboardBusy)),
            Err(_) => tray::notice(host, "LocalClip", t(S::CaptureError)),
        }
    }

    fn toggle_pin(&mut self, idx: usize) {
        if let Some(r) = self.rows.get_mut(idx) {
            r.pinned = !r.pinned;
            let _ = app().writer.send(WriterMsg::Pin(r.id, r.pinned));
            self.invalidate();
        }
    }

    fn delete(&mut self, idx: usize) {
        if idx < self.rows.len() {
            let r = self.rows.remove(idx);
            self.undo.push(r.id);
            let _ = app().writer.send(WriterMsg::Trash(vec![r.id]));
            self.clamp();
            self.invalidate();
        }
    }

    fn rename(&mut self, idx: usize) {
        let Some(r) = self.rows.get(idx) else { return };
        let id = r.id;
        let initial = r.title.clone().unwrap_or_default();
        self.suppress_hide = true;
        let res = crate::ui::dialogs::input_box(self.hwnd, t(S::Rename).trim_end_matches('…'), t(S::RenamePrompt), &initial);
        self.suppress_hide = false;
        self.refocus();
        if let Some(title) = res {
            let title = title.trim().to_string();
            if let Some(r) = self.rows.get_mut(idx) {
                r.title = if title.is_empty() { None } else { Some(title.clone()) };
            }
            let _ = app().writer.send(WriterMsg::SetTitle(id, if title.is_empty() { None } else { Some(title) }));
            self.invalidate();
        }
    }

    fn details(&mut self, idx: usize) {
        if let Some(full) = self.full(idx) {
            hide();
            crate::ui::details::open(full);
        }
    }

    fn context_menu(&mut self, idx: usize, at: Option<POINT>) {
        let Some(row) = self.rows.get(idx).cloned() else { return };
        const C_PASTE: u32 = 1;
        const C_PLAIN: u32 = 2;
        const C_COPY: u32 = 3;
        const C_PIN: u32 = 4;
        const C_RENAME: u32 = 5;
        const C_DETAILS: u32 = 6;
        const C_OPEN: u32 = 7;
        const C_LOCATION: u32 = 8;
        const C_SAVEAS: u32 = 9;
        const C_DELETE: u32 = 10;
        const C_NEVER: u32 = 11;
        let mut items: Vec<(u32, String)> = vec![
            (C_PASTE, format!("{}\tEnter", t(S::Paste))),
            (C_PLAIN, format!("{}\tShift+Enter", t(S::PastePlain))),
            (C_COPY, format!("{}\tCtrl+Enter", t(S::CopyOnly))),
            (0, String::new()),
            (C_PIN, format!("{}\tCtrl+P", if row.pinned { t(S::Unpin) } else { t(S::Pin) })),
            (C_RENAME, format!("{}\tF2", t(S::Rename))),
            (C_DETAILS, format!("{}\tF3", t(S::Details))),
        ];
        match row.kind {
            Kind::Files => {
                items.push((C_OPEN, t(S::OpenFile).to_string()));
                items.push((C_LOCATION, t(S::OpenLocation).to_string()));
            }
            Kind::Image => {
                items.push((C_OPEN, t(S::OpenFile).to_string()));
                items.push((C_SAVEAS, t(S::SaveImageAs).to_string()));
            }
            Kind::Text => {
                if row.flags & F_URL != 0 {
                    items.push((C_OPEN, t(S::OpenFile).to_string()));
                }
            }
        }
        const C_FOLDER_NEW: u32 = 99;
        const C_FOLDER_BASE: u32 = 1000;
        let folders: Vec<(i64, String)> = self.tabs.iter().filter_map(|(f, n)| if let Filter::Folder(id) = f { Some((*id, n.clone())) } else { None }).collect();
        let member: Vec<i64> = self.reader.as_ref().and_then(|c| db::folders_of(c, row.id).ok()).unwrap_or_default();
        items.push((0, String::new()));
        if let Some(exe) = &row.source_exe {
            items.push((C_NEVER, tf(S::NeverFromApp, &[&util::pretty_app_name(exe)])));
        }
        items.push((C_DELETE, format!("{}\tShift+Del", t(S::Delete))));
        let cmd = unsafe {
            let Ok(menu) = CreatePopupMenu() else { return };
            let mut keep = Vec::new();
            for (id, label) in &items {
                if *id == 0 {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                } else {
                    let w = WStr::new(label);
                    let _ = AppendMenuW(menu, MF_STRING, *id as usize, w.pcwstr());
                    keep.push(w);
                }
                if *id == C_DETAILS {
                    // "Add to folder" submenu: one checkable entry per folder + "New folder…".
                    if let Ok(sub) = CreatePopupMenu() {
                        for (i, (fid, name)) in folders.iter().enumerate() {
                            let w = WStr::new(name);
                            let mut fl = MF_STRING;
                            if member.contains(fid) {
                                fl |= MF_CHECKED;
                            }
                            let _ = AppendMenuW(sub, fl, (C_FOLDER_BASE + i as u32) as usize, w.pcwstr());
                            keep.push(w);
                        }
                        if !folders.is_empty() {
                            let _ = AppendMenuW(sub, MF_SEPARATOR, 0, PCWSTR::null());
                        }
                        let w = WStr::new(t(S::NewFolder));
                        let _ = AppendMenuW(sub, MF_STRING, C_FOLDER_NEW as usize, w.pcwstr());
                        keep.push(w);
                        let w = WStr::new(t(S::AddToFolder));
                        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, w.pcwstr());
                        keep.push(w);
                    }
                }
            }
            let pt = at.unwrap_or_else(|| {
                let (x, y, _, _) = self.card_rect(idx);
                let mut p = POINT { x: self.px(x + CARD_W / 2.0), y: self.px(y + 40.0) };
                let _ = ClientToScreen(self.hwnd, &mut p);
                p
            });
            let mut flags = TPM_RETURNCMD | TPM_RIGHTBUTTON;
            if self.rtl {
                flags |= TPM_LAYOUTRTL | TPM_RIGHTALIGN;
            }
            self.suppress_hide = true;
            let c = TrackPopupMenu(menu, flags, pt.x, pt.y, Some(0), self.hwnd, None);
            self.suppress_hide = false;
            let _ = DestroyMenu(menu);
            c.0 as u32
        };
        match cmd {
            C_PASTE => self.perform(idx, Action::Paste),
            C_PLAIN => self.perform(idx, Action::PastePlain),
            C_COPY => self.perform(idx, Action::CopyOnly),
            C_PIN => self.toggle_pin(idx),
            C_RENAME => self.rename(idx),
            C_DETAILS => self.details(idx),
            C_OPEN => {
                if let Some(full) = self.full(idx) {
                    hide();
                    crate::ui::details::open_item(&full);
                }
            }
            C_LOCATION => {
                if let Some(full) = self.full(idx) {
                    hide();
                    crate::ui::details::open_location(&full);
                }
            }
            C_SAVEAS => {
                if let Some(full) = self.full(idx) {
                    self.suppress_hide = true;
                    crate::ui::details::save_image_as(self.hwnd, &full);
                    self.suppress_hide = false;
                }
            }
            C_NEVER => {
                if let Some(exe) = row.source_exe {
                    let _ = app().writer.send(WriterMsg::AddExclusion(exe));
                }
            }
            C_DELETE => self.delete(idx),
            C_FOLDER_NEW => {
                if let Some(fid) = self.new_folder() {
                    let _ = app().writer.send(WriterMsg::SetInFolder(row.id, fid, true));
                }
            }
            c if c >= C_FOLDER_BASE && ((c - C_FOLDER_BASE) as usize) < folders.len() => {
                let fid = folders[(c - C_FOLDER_BASE) as usize].0;
                let _ = app().writer.send(WriterMsg::SetInFolder(row.id, fid, !member.contains(&fid)));
            }
            _ => {}
        }
    }

    /// Handles a key pressed in the search box. Returns true if consumed.
    fn on_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let empty_query = self.query.is_empty();
        let (next, prev) = if self.rtl { (VK_LEFT, VK_RIGHT) } else { (VK_RIGHT, VK_LEFT) };
        match vk {
            VK_RETURN => {
                let action = if ctrl { Action::CopyOnly } else if shift { Action::PastePlain } else { Action::Paste };
                if !self.rows.is_empty() {
                    self.perform(self.sel, action);
                }
            }
            VK_ESCAPE => {
                if self.show_help {
                    self.show_help = false;
                    self.invalidate();
                } else {
                    hide_restore();
                }
            }
            v if v == next || v == VK_DOWN => self.move_sel(1),
            v if v == prev || v == VK_UP => self.move_sel(-1),
            VK_NEXT => self.move_sel(self.visible_count() as i64),
            VK_PRIOR => self.move_sel(-(self.visible_count() as i64)),
            VK_HOME if ctrl => self.move_sel(-(self.sel as i64)),
            VK_END if ctrl => {
                while !self.all_loaded {
                    self.load_more();
                }
                self.move_sel(self.rows.len() as i64)
            }
            VK_TAB => {
                let i = self.tabs.iter().position(|(f, _)| *f == self.filter).unwrap_or(0);
                let n = self.tabs.len().max(1);
                if let Some((f, _)) = self.tabs.get(if shift { (i + n - 1) % n } else { (i + 1) % n }) {
                    self.set_filter(*f);
                }
            }
            VK_P if ctrl => self.toggle_pin(self.sel),
            // Only Shift+Delete deletes, and holding the keys down never deletes a series.
            VK_DELETE if shift => {
                if !self.key_repeat {
                    self.delete(self.sel);
                }
            }
            VK_Z if ctrl && !self.undo.is_empty() => {
                if let Some(id) = self.undo.pop() {
                    let _ = app().writer.send(WriterMsg::Restore(id));
                }
            }
            VK_F1 => {
                self.show_help = !self.show_help;
                self.invalidate();
            }
            VK_F2 => self.rename(self.sel),
            VK_F3 => self.details(self.sel),
            VK_APPS => self.context_menu(self.sel, None),
            VK_F10 if shift => self.context_menu(self.sel, None),
            v if (0x31..=0x39).contains(&v.0) && (ctrl || (empty_query && state::settings().plain_digits)) => {
                let idx = self.first + (v.0 - 0x31) as usize;
                if idx < self.rows.len() {
                    self.perform(idx, Action::Paste);
                }
            }
            _ => return false,
        }
        true
    }

    // ------------------------------------------------------------ geometry

    /// Card rectangle (x, y, w, h) in DIPs for a row index.
    fn card_rect(&self, idx: usize) -> (f32, f32, f32, f32) {
        let x = self.mx(PAD + idx as f32 * STRIDE - self.scroll_px, CARD_W);
        (x, CARDS_Y, CARD_W, CARD_H)
    }

    fn hit(&self, x: f32, y: f32) -> Hit {
        for (i, r) in self.tab_rects.iter().enumerate() {
            if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
                return Hit::Tab(i);
            }
        }
        if let Some(r) = self.plus_rect {
            if x >= r.left && x <= r.right && y >= r.top && y <= r.bottom {
                return Hit::Plus;
            }
        }
        if self.show_help {
            return Hit::None;
        }
        if x < PAD || x > self.w - PAD {
            return Hit::None; // outside the strip (partly hidden cards)
        }
        for idx in self.drawn_range() {
            let (cx, cy, cw, ch) = self.card_rect(idx);
            if x >= cx && x <= cx + cw && y >= cy && y <= cy + ch {
                let ix = self.mx_in(cx, cw, cw - 12.0 - 22.0, 22.0);
                if y <= cy + 34.0 && x >= ix && x <= ix + 22.0 {
                    return Hit::CardInfo(idx);
                }
                return Hit::Card(idx);
            }
        }
        Hit::None
    }

    /// Mirrors an x offset inside a box (card) for RTL.
    fn mx_in(&self, box_x: f32, box_w: f32, off: f32, w: f32) -> f32 {
        if self.rtl { box_x + box_w - off - w } else { box_x + off }
    }

    // ------------------------------------------------------------ painting

    fn ensure_res(&mut self) -> bool {
        if self.res.is_some() {
            return true;
        }
        let Some(g) = &self.gfx else { return false };
        let build = || -> windows::core::Result<Res> {
            let rt = g.render_target(self.hwnd, self.dpi)?;
            let brush = unsafe { rt.CreateSolidColorBrush(&color(self.pal.text), None)? };
            let ui = "Segoe UI";
            Ok(Res {
                brush,
                f_text: g.format(ui, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                f_title: g.format(ui, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                f_small: g.format(ui, 11.5, DWRITE_FONT_WEIGHT_NORMAL)?,
                f_badge: g.format(ui, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
                f_tab: g.format(ui, 13.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                f_icon: g.format(g.icon_family, 15.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                f_icon_small: g.format(g.icon_family, 12.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                f_empty: g.format(ui, 15.0, DWRITE_FONT_WEIGHT_NORMAL)?,
                rt,
            })
        };
        match build() {
            Ok(r) => {
                self.res = Some(r);
                self.thumbs.clear();
                true
            }
            Err(_) => false,
        }
    }

    fn thumb(&mut self, row: &ClipRow) -> Option<ID2D1Bitmap> {
        if let Some(pos) = self.thumbs.iter().position(|(id, _)| *id == row.id) {
            let item = self.thumbs.remove(pos);
            let bmp = item.1.clone();
            self.thumbs.push(item);
            return Some(bmp);
        }
        let name = row.thumb.as_ref()?;
        let path = db::blobs_dir(&state::data_dir()).join(name);
        let conv = imaging::load_for_d2d(self.wic.as_ref()?, &path)?;
        let rt = &self.res.as_ref()?.rt;
        let bmp = unsafe { rt.CreateBitmapFromWicBitmap(&conv, None).ok()? };
        if self.thumbs.len() >= THUMB_CACHE {
            self.thumbs.remove(0);
        }
        self.thumbs.push((row.id, bmp.clone()));
        Some(bmp)
    }

    fn files_missing(&mut self, row: &ClipRow) -> bool {
        *self.missing.entry(row.id).or_insert_with(|| {
            let paths: Vec<&str> = row.preview.lines().filter(|l| !l.is_empty()).collect();
            !paths.is_empty() && paths.iter().all(|p| !p.starts_with("\\\\") && !std::path::Path::new(p).exists())
        })
    }

    fn paint(&mut self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(self.hwnd, &mut ps);
            if self.ensure_res() {
                self.draw();
                if let Some(t0) = self.shown_at.take() {
                    crate::log::event("popup.open", &format!("ms={:.1} rows={}", t0.elapsed().as_secs_f64() * 1000.0, self.rows.len()));
                }
            }
            let _ = EndPaint(self.hwnd, &ps);
        }
    }

    fn draw(&mut self) {
        let pal = self.pal;
        let res = self.res.as_ref().unwrap();
        let rt = res.rt.clone();
        let brush = res.brush.clone();
        let g_dw = self.gfx.as_ref().unwrap().dw.clone();
        let _ = g_dw;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&color(pal.bg)));
        }
        self.draw_top(&rt, &brush);
        if self.show_help {
            self.draw_help(&rt, &brush);
        } else if self.rows.is_empty() {
            let msg = if !self.query.is_empty() || self.filter != Filter::All { t(S::NoResults) } else { t(S::EmptyHistory) };
            let res = self.res.as_ref().unwrap();
            let g = self.gfx.as_ref().unwrap();
            if let Some(l) = g.layout(msg, &res.f_empty, self.w - 2.0 * PAD, 40.0, self.rtl, true) {
                unsafe {
                    let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    brush.SetColor(&color(pal.subtext));
                    rt.DrawTextLayout(gfx::pt(PAD, CARDS_Y + CARD_H / 2.0 - 20.0), &l, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
        } else {
            // Partly scrolled cards are cut at the strip edges.
            unsafe {
                rt.PushAxisAlignedClip(&rect(PAD - 2.0, CARDS_Y - 2.0, self.view_w() + 4.0, CARD_H + 4.0), D2D1_ANTIALIAS_MODE_ALIASED);
            }
            for idx in self.drawn_range() {
                let row = self.rows[idx].clone();
                self.draw_card(&rt, &brush, idx, &row);
            }
            unsafe {
                rt.PopAxisAlignedClip();
            }
        }
        self.draw_footer(&rt, &brush);
        unsafe {
            if let Err(e) = rt.EndDraw(None, None) {
                if e.code() == D2DERR_RECREATE_TARGET {
                    self.res = None;
                    self.thumbs.clear();
                }
            }
        }
    }

    fn draw_text(&self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, text: &str, fmt: &IDWriteTextFormat, x: f32, y: f32, w: f32, h: f32, rgb: u32, rtl: bool, wrap: bool) -> f32 {
        let g = self.gfx.as_ref().unwrap();
        let Some(l) = g.layout(text, fmt, w, h, rtl, wrap) else { return 0.0 };
        unsafe {
            brush.SetColor(&color(rgb));
            rt.DrawTextLayout(gfx::pt(x, y), &l, brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
        }
        gfx::text_width(&l)
    }

    fn draw_top(&mut self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        let pal = self.pal;
        let (f_tab, f_icon, f_badge) = {
            let r = self.res.as_ref().unwrap();
            (r.f_tab.clone(), r.f_icon.clone(), r.f_badge.clone())
        };
        let g = self.gfx.as_ref().unwrap();
        // search field
        let sx = self.mx(PAD, SEARCH_W);
        unsafe {
            brush.SetColor(&color(pal.input));
            rt.FillRoundedRectangle(&rrect(sx, PAD, SEARCH_W, TOP_H, 8.0), brush);
            brush.SetColor(&color(pal.accent));
            rt.DrawRoundedRectangle(&rrect(sx + 0.5, PAD + 0.5, SEARCH_W - 1.0, TOP_H - 1.0, 8.0), brush, 1.5, None);
        }
        let ix = self.mx_in(sx, SEARCH_W, 9.0, 18.0);
        self.draw_text(rt, brush, "\u{E721}", &f_icon, ix, PAD + 9.0, 20.0, 20.0, pal.subtext, false, false);
        // tabs
        let mut x = PAD + SEARCH_W + 16.0;
        let mut rects = Vec::new();
        // Leave room for the "+" button and the paused chip.
        let limit = self.w - PAD - 34.0 - if state::PAUSED.load(Ordering::SeqCst) { 170.0 } else { 0.0 };
        let tabs = self.tabs.clone();
        for (i, (f, name)) in tabs.iter().enumerate() {
            let label: String = if name.chars().count() > MAX_TAB_NAME {
                name.chars().take(MAX_TAB_NAME - 1).collect::<String>() + "…"
            } else {
                name.clone()
            };
            let Some(l) = g.layout(&label, &f_tab, 200.0, 30.0, is_rtl(&label) || (self.rtl && !label.is_ascii()), false) else { continue };
            let tw = gfx::text_width(&l) + 24.0;
            if x + tw > limit {
                break; // more tabs than fit: still reachable with the Tab key
            }
            let rx = self.mx(x, tw);
            let r = rect(rx, PAD + 4.0, tw, TOP_H - 8.0);
            let active = *f == self.filter;
            let hovered = self.hover == Hit::Tab(i);
            let is_folder = matches!(f, Filter::Folder(_));
            unsafe {
                if active {
                    brush.SetColor(&color(pal.accent));
                    rt.FillRoundedRectangle(&rrect(r.left, r.top, tw, r.bottom - r.top, 14.0), brush);
                } else if hovered {
                    brush.SetColor(&color(pal.chip));
                    rt.FillRoundedRectangle(&rrect(r.left, r.top, tw, r.bottom - r.top, 14.0), brush);
                } else if is_folder {
                    brush.SetColor(&color(pal.border));
                    rt.DrawRoundedRectangle(&rrect(r.left + 0.5, r.top + 0.5, tw - 1.0, r.bottom - r.top - 1.0, 14.0), brush, 1.0, None);
                }
                brush.SetColor(&color(if active { pal.accent_text } else { pal.text }));
                let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = l.SetMaxWidth(tw);
                rt.DrawTextLayout(gfx::pt(r.left, r.top + 5.0), &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            rects.push(r);
            x += tw + 6.0;
        }
        self.tab_rects = rects;
        // "+" (new folder) right after the last tab, like a browser's new-tab button.
        let pw = 28.0;
        let prx = self.mx(x, pw);
        let pr = rect(prx, PAD + 4.0, pw, TOP_H - 8.0);
        unsafe {
            if self.hover == Hit::Plus {
                brush.SetColor(&color(pal.chip));
                rt.FillRoundedRectangle(&rrect(pr.left, pr.top, pw, pr.bottom - pr.top, 14.0), brush);
            }
        }
        self.draw_text(rt, brush, "\u{E710}", &f_icon, prx + 7.0, PAD + 10.0, 18.0, 18.0, pal.subtext, false, false);
        self.plus_rect = Some(pr);
        // paused chip at the far end
        if state::PAUSED.load(Ordering::SeqCst) {
            let label = format!("\u{23F8}  {}", t(S::PausedBanner));
            if let Some(l) = g.layout(&label, &f_badge, 260.0, 24.0, self.rtl, false) {
                let w = gfx::text_width(&l) + 20.0;
                let cx = self.mx(self.w - PAD - w, w);
                unsafe {
                    brush.SetColor(&color_a(pal.warn, 0.18));
                    rt.FillRoundedRectangle(&rrect(cx, PAD + 6.0, w, TOP_H - 12.0, 12.0), brush);
                    brush.SetColor(&color(pal.warn));
                    rt.DrawTextLayout(gfx::pt(cx + 10.0, PAD + 11.0), &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
        }
    }

    fn badge(&self, row: &ClipRow) -> (&'static str, u32) {
        let p = &self.pal;
        match row.kind {
            Kind::Image => (t(S::BImage), p.badge_image),
            Kind::Files => (t(S::BFiles), p.badge_files),
            Kind::Text if row.flags & F_URL != 0 => (t(S::BUrl), p.badge_url),
            Kind::Text if row.flags & F_JSON != 0 => (t(S::BJson), p.badge_json),
            Kind::Text if row.flags & F_RICH != 0 => (t(S::BRich), p.badge_rich),
            Kind::Text => (t(S::BText), p.badge_text),
        }
    }

    fn draw_card(&mut self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, idx: usize, row: &ClipRow) {
        let pal = self.pal;
        let (x, y, w, h) = self.card_rect(idx);
        let selected = idx == self.sel;
        let hovered = matches!(self.hover, Hit::Card(i) | Hit::CardInfo(i) if i == idx);
        let r = self.res.as_ref().unwrap();
        let (f_text, f_title, f_small, f_badge, f_icon_small) =
            (r.f_text.clone(), r.f_title.clone(), r.f_small.clone(), r.f_badge.clone(), r.f_icon_small.clone());
        unsafe {
            brush.SetColor(&color(if hovered && !selected { pal.card_hover } else { pal.card }));
            rt.FillRoundedRectangle(&rrect(x, y, w, h, 10.0), brush);
            if selected {
                brush.SetColor(&color(pal.accent));
                rt.DrawRoundedRectangle(&rrect(x + 1.0, y + 1.0, w - 2.0, h - 2.0, 9.0), brush, 2.0, None);
            } else {
                brush.SetColor(&color(pal.border));
                rt.DrawRoundedRectangle(&rrect(x + 0.5, y + 0.5, w - 1.0, h - 1.0, 10.0), brush, 1.0, None);
            }
        }
        // --- header: number, type badge, pin / info
        let mut off = 10.0;
        let slot_i = idx as isize - self.first as isize;
        if (0..9).contains(&slot_i) {
            let slot = slot_i as usize;
            let nx = self.mx_in(x, w, off, 20.0);
            unsafe {
                brush.SetColor(&color(if selected { pal.accent } else { pal.chip }));
                rt.FillRoundedRectangle(&rrect(nx, y + 10.0, 20.0, 20.0, 6.0), brush);
            }
            let g = self.gfx.as_ref().unwrap();
            if let Some(l) = g.layout(&(slot + 1).to_string(), &f_badge, 20.0, 20.0, false, false) {
                unsafe {
                    let _ = l.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                    brush.SetColor(&color(if selected { pal.accent_text } else { pal.text }));
                    rt.DrawTextLayout(gfx::pt(nx, y + 12.0), &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                }
            }
            off += 26.0;
        }
        let (label, bcol) = self.badge(row);
        let g = self.gfx.as_ref().unwrap();
        if let Some(l) = g.layout(label, &f_badge, 120.0, 20.0, self.rtl, false) {
            let tw = gfx::text_width(&l);
            let bw = tw + 14.0;
            let bx = self.mx_in(x, w, off, bw);
            unsafe {
                let _ = l.SetMaxWidth(tw + 1.0);
                brush.SetColor(&color_a(bcol, if pal.dark { 0.28 } else { 0.14 }));
                rt.FillRoundedRectangle(&rrect(bx, y + 10.0, bw, 20.0, 10.0), brush);
                brush.SetColor(&color(if pal.dark { 0xFFFFFF } else { bcol }));
                rt.DrawTextLayout(gfx::pt(bx + 7.0, y + 12.0), &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        // end side: pin (if pinned) and info (on hover)
        let mut end_off = 12.0;
        if hovered {
            let ix = self.mx_in(x, w, w - end_off - 22.0, 22.0);
            let info_hot = self.hover == Hit::CardInfo(idx);
            unsafe {
                if info_hot {
                    brush.SetColor(&color(pal.chip));
                    rt.FillRoundedRectangle(&rrect(ix, y + 9.0, 22.0, 22.0, 6.0), brush);
                }
            }
            self.draw_text(rt, brush, "\u{E946}", &f_icon_small, ix + 5.0, y + 13.0, 16.0, 16.0, pal.subtext, false, false);
            end_off += 24.0;
        }
        if row.pinned {
            let px = self.mx_in(x, w, w - end_off - 18.0, 18.0);
            self.draw_text(rt, brush, "\u{E840}", &f_icon_small, px + 2.0, y + 13.0, 16.0, 16.0, pal.accent, false, false);
        }

        // --- body
        let bx = x + 12.0;
        let by = y + 40.0;
        let bw = w - 24.0;
        let bh = h - 40.0 - 34.0;
        let mut body_y = by;
        if let Some(title) = &row.title {
            let rtl = is_rtl(title);
            self.draw_text(rt, brush, title, &f_title, bx, body_y, bw, 20.0, pal.text, rtl, false);
            body_y += 22.0;
        }
        match row.kind {
            Kind::Text => {
                let preview = compact_preview(&row.preview);
                let rtl = is_rtl(&preview);
                let max_h = by + bh - body_y;
                self.draw_text(rt, brush, &preview, &f_text, bx, body_y, bw, max_h, pal.text, rtl, true);
            }
            Kind::Image => {
                let area = (bx, body_y, bw, by + bh - body_y);
                if let Some(bmp) = self.thumb(row) {
                    let sz = unsafe { bmp.GetSize() };
                    let s = (area.2 / sz.width).min(area.3 / sz.height).min(1.5);
                    let (dw, dh) = (sz.width * s, sz.height * s);
                    let dx = area.0 + (area.2 - dw) / 2.0;
                    let dy = area.1 + (area.3 - dh) / 2.0;
                    unsafe {
                        rt.DrawBitmap(&bmp, Some(&rect(dx, dy, dw, dh)), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                    }
                }
            }
            Kind::Files => {
                let missing = self.files_missing(row);
                let paths: Vec<String> = row.preview.lines().filter(|l| !l.is_empty()).map(String::from).collect();
                let shown = 5usize;
                let mut ly = body_y;
                for p in paths.iter().take(shown) {
                    let name = p.rsplit(['\\', '/']).next().unwrap_or(p);
                    let glyph = if std::path::Path::new(p).extension().is_none() { "\u{E8B7}" } else { "\u{E8A5}" };
                    let gx = self.mx_in(bx, bw, 0.0, 16.0);
                    self.draw_text(rt, brush, glyph, &f_icon_small, gx, ly + 2.0, 16.0, 16.0, pal.subtext, false, false);
                    let tx = self.mx_in(bx, bw, 20.0, bw - 20.0);
                    let col = if missing { pal.subtext } else { pal.text };
                    self.draw_text(rt, brush, name, &f_text, tx, ly, bw - 20.0, 20.0, col, is_rtl(name), false);
                    ly += 21.0;
                }
                if row.file_count as usize > shown {
                    let more = tf(S::MoreFiles, &[&(row.file_count as usize - shown).to_string()]);
                    self.draw_text(rt, brush, &more, &f_small, bx, ly, bw, 18.0, pal.subtext, self.rtl, false);
                }
                if missing {
                    let note = format!("\u{26A0} {}", t(S::FilesMissing));
                    self.draw_text(rt, brush, &note, &f_small, bx, by + bh - 18.0, bw, 18.0, pal.warn, self.rtl, false);
                }
            }
        }
        // --- footer: source and time
        let fy = y + h - 26.0;
        let source = row.source_exe.as_deref().map(util::pretty_app_name).unwrap_or_else(|| t(S::UnknownSource).to_string());
        let mut meta = source;
        if row.kind == Kind::Image && row.width > 0 {
            meta = format!("{meta} · {}×{}", row.width, row.height);
        }
        if row.flags & F_TRUNCATED != 0 {
            meta = format!("{meta} · {}", t(S::Truncated));
        }
        let when = relative_time(row.last_copied_at);
        let g = self.gfx.as_ref().unwrap();
        let when_w = g.layout(&when, &f_small, 120.0, 18.0, self.rtl, false).map(|l| gfx::text_width(&l)).unwrap_or(40.0);
        let sx = self.mx_in(x, w, 12.0, w - 24.0 - when_w - 8.0);
        self.draw_text(rt, brush, &meta, &f_small, sx, fy, w - 24.0 - when_w - 8.0, 18.0, pal.subtext, self.rtl, false);
        let tx = self.mx_in(x, w, w - 12.0 - when_w, when_w + 2.0);
        self.draw_text(rt, brush, &when, &f_small, tx, fy, when_w + 2.0, 18.0, pal.subtext, self.rtl, false);
    }

    fn draw_footer(&mut self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        let pal = self.pal;
        let f_small = self.res.as_ref().unwrap().f_small.clone();
        let y = WIN_H - FOOTER_H + 6.0;
        let recent_fail = crate::model::now_ms() - app().last_capture_fail < 15_000;
        let left = if recent_fail {
            format!("\u{26A0} {}", t(S::CaptureError))
        } else {
            tf(S::FooterCount, &[&self.stats.count.to_string(), &self.stats.pinned.to_string()])
        };
        let half = (self.w - 2.0 * PAD) / 2.0;
        let lx = self.mx(PAD, half);
        self.draw_text(rt, brush, &left, &f_small, lx, y, half, 18.0, if recent_fail { pal.warn } else { pal.subtext }, self.rtl, false);
        let g = self.gfx.as_ref().unwrap();
        if let Some(l) = g.layout(t(S::FooterHints), &f_small, half * 1.2, 18.0, self.rtl, false) {
            let hw = gfx::text_width(&l);
            let hx = self.mx(self.w - PAD - hw, hw);
            unsafe {
                brush.SetColor(&color(pal.subtext));
                rt.DrawTextLayout(gfx::pt(hx, y), &l, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
    }

    fn draw_help(&mut self, rt: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush) {
        let pal = self.pal;
        let f_text = self.res.as_ref().unwrap().f_text.clone();
        unsafe {
            brush.SetColor(&color(pal.card));
            rt.FillRoundedRectangle(&rrect(PAD, CARDS_Y, self.w - 2.0 * PAD, CARD_H, 10.0), brush);
        }
        let lines: Vec<&str> = t(S::Help).lines().collect();
        let half = lines.len().div_ceil(2);
        let col_w = (self.w - 2.0 * PAD - 48.0) / 2.0;
        for (c, chunk) in lines.chunks(half).enumerate() {
            let text = chunk.join("\n");
            let x = self.mx(PAD + 24.0 + c as f32 * (col_w + 0.0), col_w);
            self.draw_text(rt, brush, &text, &f_text, x, CARDS_Y + 18.0, col_w, CARD_H - 30.0, pal.text, self.rtl, true);
        }
    }
}

fn compact_preview(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(600));
    let mut blank = 0;
    for line in s.lines() {
        let l = line.trim_end();
        if l.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        out.push_str(&l.replace('\t', "    "));
        out.push('\n');
        if out.len() > 600 {
            break;
        }
    }
    out.trim().to_string()
}

pub fn relative_time(ts: i64) -> String {
    let secs = ((crate::model::now_ms() - ts) / 1000).max(0);
    if secs < 60 {
        t(S::Now).to_string()
    } else if secs < 3600 {
        tf(S::MinAgo, &[&(secs / 60).to_string()])
    } else if secs < 86_400 {
        tf(S::HourAgo, &[&(secs / 3600).to_string()])
    } else {
        tf(S::DayAgo, &[&(secs / 86_400).to_string()])
    }
}

fn lparam_point(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / scale, y / scale)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let Some(p) = popup() else { return DefWindowProcW(hwnd, msg, wparam, lparam) };
        if p.hwnd != hwnd {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        match msg {
            WM_PAINT => {
                p.paint();
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_SIZE => {
                if let Some(r) = &p.res {
                    let w = (lparam.0 & 0xFFFF) as u32;
                    let h = ((lparam.0 >> 16) & 0xFFFF) as u32;
                    let _ = r.rt.Resize(&D2D_SIZE_U { width: w.max(1), height: h.max(1) });
                }
                LRESULT(0)
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE && p.visible && !p.suppress_hide {
                    hide();
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if (wparam.0 & 0xFFFF) == EDIT_ID && code == EN_CHANGE {
                    p.on_query_changed();
                }
                LRESULT(0)
            }
            WM_CTLCOLOREDIT => {
                let hdc = HDC(wparam.0 as *mut _);
                SetTextColor(hdc, theme::colorref(p.pal.text));
                SetBkColor(hdc, theme::colorref(p.pal.input));
                LRESULT(p.edit_brush.0 as isize)
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_point(lparam, p.scale());
                let h = p.hit(x, y);
                if h != p.hover {
                    p.hover = h;
                    p.invalidate();
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                }
                let cursor = if matches!(h, Hit::None) { IDC_ARROW } else { IDC_HAND };
                SetCursor(LoadCursorW(None, cursor).ok());
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                p.hover = Hit::None;
                p.invalidate();
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_point(lparam, p.scale());
                match p.hit(x, y) {
                    Hit::Tab(i) => {
                        if let Some((f, _)) = p.tabs.get(i).cloned() {
                            p.set_filter(f);
                        }
                    }
                    Hit::Plus => {
                        if let Some(id) = p.new_folder() {
                            p.set_filter(Filter::Folder(id));
                        }
                    }
                    Hit::Card(i) => p.perform(i, Action::Paste),
                    Hit::CardInfo(i) => p.details(i),
                    Hit::None => {}
                }
                if p.visible {
                    let _ = SetFocus(Some(p.edit));
                }
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = lparam_point(lparam, p.scale());
                let mut pt = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ClientToScreen(hwnd, &mut pt);
                match p.hit(x, y) {
                    Hit::Card(i) | Hit::CardInfo(i) => {
                        p.sel = i;
                        p.invalidate();
                        p.context_menu(i, Some(pt));
                    }
                    Hit::Tab(i) => p.folder_menu(i, pt),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                // Wheel down / two-finger swipe down goes to older items.
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                p.on_wheel(delta, delta < 0);
                LRESULT(0)
            }
            WM_MOUSEHWHEEL => {
                // Horizontal swipe: follows the card direction (older items are on the left in RTL).
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32;
                let toward_older = if p.rtl { delta < 0 } else { delta > 0 };
                p.on_wheel(delta, toward_older);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                p.dpi = (wparam.0 & 0xFFFF) as f32;
                p.res = None;
                p.place();
                p.style_edit();
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                if p.visible {
                    p.pal = theme::palette(state::settings().theme);
                    p.res = None;
                    p.style_edit();
                    p.invalidate();
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                hide();
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn edit_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM, _id: usize, _data: usize) -> LRESULT {
    unsafe {
        if let Some(p) = popup() {
            match msg {
                WM_KEYDOWN | WM_SYSKEYDOWN => {
                    p.key_repeat = (lparam.0 >> 30) & 1 == 1;
                    if p.on_key(VIRTUAL_KEY(wparam.0 as u16)) {
                        p.swallow_char = true;
                        return LRESULT(0);
                    }
                    p.swallow_char = false;
                }
                WM_CHAR | WM_SYSCHAR => {
                    if p.swallow_char {
                        p.swallow_char = false;
                        return LRESULT(0);
                    }
                    // Ctrl+Backspace etc. produce control chars the EDIT would insert.
                    if wparam.0 < 0x20 && wparam.0 != 0x08 {
                        return LRESULT(0);
                    }
                }
                WM_GETDLGCODE => return LRESULT((DLGC_WANTALLKEYS | DLGC_WANTCHARS) as isize),
                _ => {}
            }
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}
