//! UI-thread application core: hidden host window, clipboard listener, hotkey,
//! tray, session notifications and the main message loop.

use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, GetClipboardOwner, GetClipboardSequenceNumber, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::capture::{self, Request};
use crate::db::Db;
use crate::log;
use crate::settings::Settings;
use crate::state::{self, *};
use crate::strings::{self, S, t, tf};
use crate::tray;
use crate::ui;
use crate::util::{self, WStr};
use crate::writer::{self, WriterMsg};

pub const HOST_CLASS: &str = "LocalClipHost";
const HOTKEY_ID: i32 = 1;
const TIMER_RETENTION: usize = 1;
const TIMER_WARMUP: usize = 2;
const WTS_SESSION_LOCK: u32 = 7;

pub struct App {
    pub host: HWND,
    pub writer: Sender<WriterMsg>,
    capture: Sender<Request>,
    writer_thread: Option<JoinHandle<()>>,
    taskbar_created: u32,
    pub hotkey_ok: bool,
    pub last_capture_fail: i64,
    pub no_hotkey: bool,
}

static APP: AtomicPtr<App> = AtomicPtr::new(std::ptr::null_mut());

// ---- hang watchdog -------------------------------------------------------
// The watchdog posts a ping every WATCHDOG_EVERY; the UI thread answers it from
// its normal message loop. Posted messages are not processed while the UI thread
// is blocked inside a call (even one that still answers sent messages), so two
// missed pings in a row mean the UI is stuck: the watchdog logs where, starts a
// fresh instance and ends this one.
const WATCHDOG_EVERY: std::time::Duration = std::time::Duration::from_secs(10);
const WATCHDOG_MISSES: u32 = 2;
static PING_SENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PING_SEEN: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// What the UI thread is doing: a startup step, or the message being dispatched.
pub static UI_STEP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Arguments to restart this instance with (data folder, flags).
pub static RESTART_ARGS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

fn step(code: u32) {
    UI_STEP.store(code, Ordering::SeqCst);
}

/// Health checks run every HEALTH_TICKS watchdog rounds (about once a minute).
const HEALTH_TICKS: u32 = 6;
/// Settings could not be read at startup: running without the user's hotkey
/// until the health monitor manages to read them.
pub static SETTINGS_DEGRADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How many automatic restarts led to this instance (from --restart-count).
pub static RESTART_COUNT: AtomicU32 = AtomicU32::new(0);
/// After this many automatic restarts in a row, health problems are reported but
/// no longer trigger restarts (avoids a restart loop on a permanent problem).
const MAX_AUTO_RESTARTS: u32 = 5;

fn start_watchdog(host: HWND, writer: Sender<WriterMsg>, no_hotkey: bool) {
    let host_raw = host.0 as isize;
    let _ = std::thread::Builder::new().name("watchdog".into()).spawn(move || {
        let host = HWND(host_raw as *mut _);
        let mut misses = 0;
        let mut seq = 0u32;
        let mut tick = 0u32;
        let mut health = Health::default();
        loop {
            seq = seq.wrapping_add(1);
            PING_SENT.store(seq, Ordering::SeqCst);
            unsafe {
                let _ = PostMessageW(Some(host), WM_APP_PING, WPARAM(seq as usize), LPARAM(0));
            }
            std::thread::sleep(WATCHDOG_EVERY);
            if PING_SEEN.load(Ordering::SeqCst) == seq {
                misses = 0;
            } else {
                misses += 1;
                if misses >= WATCHDOG_MISSES {
                    let s = UI_STEP.load(Ordering::SeqCst);
                    let stack = crate::diag::thread_stack(crate::diag::MAIN_TID.load(Ordering::SeqCst));
                    fail_and_restart("ui.hang", &format!("step=0x{s:x} stack: {stack}"), true);
                }
            }
            // A thread stuck while holding the clipboard open blocks copy/paste in
            // every program; restarting releases it immediately.
            let since = state::CLIP_OPEN_SINCE.load(Ordering::SeqCst);
            if since != 0 && crate::model::now_ms() - since > 15_000 {
                fail_and_restart("clipboard.stuck", "clipboard held open > 15s (another program did not answer)", true);
            }
            tick += 1;
            if tick % HEALTH_TICKS == 0 {
                health.check(host, &writer, no_hotkey);
            }
        }
    });
}

#[derive(Default)]
struct Health {
    db_failures: u32,
    hotkey_lost: u32,
}

impl Health {
    /// Verifies the parts the user relies on; repairs or restarts when one is broken.
    fn check(&mut self, host: HWND, writer: &Sender<WriterMsg>, no_hotkey: bool) {
        // 1. The writer thread must answer (it stores every copy).
        let (tx, rx) = mpsc::channel();
        if writer.send(WriterMsg::Flush(tx)).is_err() || rx.recv_timeout(std::time::Duration::from_secs(20)).is_err() {
            fail_and_restart("health.writer", "writer thread not responding", false);
        }
        // 2. The database must be readable (settings, history).
        match Db::open_reader(&state::data_dir()).and_then(|c| Settings::try_load(&c)) {
            Ok(_) => {
                self.db_failures = 0;
                if SETTINGS_DEGRADED.load(Ordering::SeqCst) {
                    unsafe {
                        let _ = PostMessageW(Some(host), WM_APP_RELOAD_SETTINGS, WPARAM(0), LPARAM(0));
                    }
                }
            }
            Err(e) => {
                self.db_failures += 1;
                log::fallback("health.db", &format!("database not readable ({}x): {e}", self.db_failures));
                if self.db_failures >= 2 {
                    fail_and_restart("health.db", &format!("database not readable: {e}"), false);
                }
            }
        }
        // 3. The hotkey must still be ours: if we can register it here, nobody holds it.
        if !no_hotkey && !SETTINGS_DEGRADED.load(Ordering::SeqCst) {
            let s = state::settings();
            let free = unsafe { RegisterHotKey(None, 0xBFFF, HOT_KEY_MODIFIERS(s.hotkey_mods) | MOD_NOREPEAT, s.hotkey_vk).is_ok() };
            if free {
                unsafe {
                    let _ = UnregisterHotKey(None, 0xBFFF);
                    let _ = PostMessageW(Some(host), WM_APP_REREGISTER, WPARAM(0), LPARAM(0));
                }
                self.hotkey_lost += 1;
                log::event("health.hotkey", &format!("hotkey was not registered ({}x), re-registering", self.hotkey_lost));
                if self.hotkey_lost >= 2 {
                    fail_and_restart("health.hotkey", "hotkey could not be re-registered", false);
                }
            } else {
                self.hotkey_lost = 0;
            }
        }
        // 4. The log must be writable (otherwise problems become invisible).
        if log::FAILURES.load(Ordering::SeqCst) >= 3 && !log::writable() {
            fail_and_restart("health.log", "main log not writable", false);
        }
    }
}

/// Records the problem (fallback log first, it cannot block on our data folder),
/// starts a fresh instance and ends this one without running any shutdown code.
fn fail_and_restart(code: &str, detail: &str, always: bool) {
    let n = RESTART_COUNT.load(Ordering::SeqCst);
    log::fallback(code, &format!("{detail} (restart #{n})"));
    if !always && n >= MAX_AUTO_RESTARTS {
        log::fallback(code, "too many automatic restarts; staying up");
        return;
    }
    log::event(code, &format!("{detail} -> restarting"));
    restart_self();
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 3);
    }
}

/// Starts a new instance that waits for this process to end before taking over.
pub fn restart_self() {
    let Ok(exe) = std::env::current_exe() else { return };
    let mut args: Vec<String> = RESTART_ARGS.get().cloned().unwrap_or_default();
    args.push("--background".into());
    args.push("--wait-pid".into());
    args.push(std::process::id().to_string());
    args.push("--restart-count".into());
    args.push((RESTART_COUNT.load(Ordering::SeqCst) + 1).to_string());
    let _ = std::process::Command::new(exe).args(args).spawn();
}

/// Reads settings, retrying for a while; None if the database stays unreadable.
fn load_settings_with_retry(conn: &rusqlite::Connection) -> Option<Settings> {
    for attempt in 0..20 {
        match Settings::try_load(conn) {
            Ok(s) => return Some(s),
            Err(e) => {
                log::fallback("startup.settings", &format!("attempt {attempt}: {e}"));
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }
    }
    None
}

fn apply_settings_from_db(host: HWND) {
    let Ok(conn) = Db::open_reader(&state::data_dir()) else { return };
    let Ok(s) = Settings::try_load(&conn) else { return };
    strings::set_english(s.lang == crate::settings::Lang::En);
    *state::SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = s.clone();
    SETTINGS_DEGRADED.store(false, Ordering::SeqCst);
    if !app().no_hotkey {
        app().hotkey_ok = register_hotkey(host, s.hotkey_mods, s.hotkey_vk);
    }
    log::event("settings.reloaded", &format!("hotkey_ok={}", app().hotkey_ok));
}

/// The UI-thread singleton. Only call from the UI thread after `run` started.
pub fn app() -> &'static mut App {
    unsafe { &mut *APP.load(Ordering::SeqCst) }
}

pub fn instance_tag(data_dir: &std::path::Path) -> String {
    let key = data_dir.to_string_lossy().to_lowercase();
    crate::model::hex(&xxhash_rust::xxh3::xxh3_64(key.as_bytes()).to_le_bytes())
}

pub fn host_title(data_dir: &std::path::Path) -> String {
    format!("LocalClipHost-{}", instance_tag(data_dir))
}

pub fn find_instance(data_dir: &std::path::Path) -> Option<HWND> {
    let class = WStr::new(HOST_CLASS);
    let title = WStr::new(&host_title(data_dir));
    unsafe { FindWindowW(class.pcwstr(), title.pcwstr()).ok().filter(|h| !h.is_invalid()) }
}

pub fn hotkey_label(mods: u32, vk: u32) -> String {
    let mut s = String::new();
    if mods & MOD_CONTROL.0 != 0 {
        s.push_str("Ctrl+");
    }
    if mods & MOD_ALT.0 != 0 {
        s.push_str("Alt+");
    }
    if mods & MOD_SHIFT.0 != 0 {
        s.push_str("Shift+");
    }
    if mods & MOD_WIN.0 != 0 {
        s.push_str("Win+");
    }
    let key = match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_string()).unwrap_or_default(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x20 => "Space".into(),
        0xC0 => "`".into(),
        _ => unsafe {
            let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
            let mut buf = [0u16; 32];
            let n = GetKeyNameTextW((sc << 16) as i32, &mut buf);
            String::from_utf16_lossy(&buf[..n.max(0) as usize])
        },
    };
    s + &key
}

pub fn register_hotkey(host: HWND, mods: u32, vk: u32) -> bool {
    unsafe {
        let _ = UnregisterHotKey(Some(host), HOTKEY_ID);
        RegisterHotKey(Some(host), HOTKEY_ID, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk).is_ok()
    }
}

pub struct RunOptions {
    pub no_hotkey: bool,
    pub show_on_start: bool,
    pub quiet: bool,
}

pub fn run(opts: RunOptions) -> i32 {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let data_dir = state::data_dir();
    let _ = std::fs::create_dir_all(&data_dir);
    log::init(&data_dir);
    crate::diag::set_main_thread();
    step(1);

    // Opening can fail briefly (e.g. a previous instance is still shutting down).
    let mut opened = Db::open(&data_dir);
    for _ in 0..10 {
        if opened.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
        opened = Db::open(&data_dir);
    }
    let db = match opened {
        Ok(db) => db,
        Err(e) => {
            log::event("db.open.fail", &e.to_string());
            log::fallback("db.open.fail", &e.to_string());
            ui::message_box(HWND::default(), &format!("LocalClip: cannot open database\n{e}"), true);
            return 1;
        }
    };
    // Guard against an unexpectedly recreated (empty) database: restore the backup
    // instead of starting over with no history and default settings.
    let mut db = db;
    if db.looks_fresh() && crate::db::backup_usable(&data_dir) {
        drop(db);
        match crate::db::restore_backup(&data_dir) {
            Ok(aside) => {
                let msg = format!("database was empty unexpectedly; restored from backup (suspect file kept: {})", aside.display());
                log::event("db.restored", &msg);
                log::fallback("db.restored", &msg);
            }
            Err(e) => log::fallback("db.restore.fail", &e.to_string()),
        }
        db = match Db::open(&data_dir) {
            Ok(db) => db,
            Err(e) => {
                log::fallback("db.open.fail", &e.to_string());
                ui::message_box(HWND::default(), &format!("LocalClip: cannot open database\n{e}"), true);
                return 1;
            }
        };
    }
    let _ = db.ensure_epoch();
    // Never run silently with default settings: that would replace the user's hotkey.
    let settings = match load_settings_with_retry(&db.conn) {
        Some(s) => s,
        None => {
            SETTINGS_DEGRADED.store(true, Ordering::SeqCst);
            log::event("startup.settings", "unreadable; waiting for the health monitor to reload them");
            Settings::default()
        }
    };
    strings::set_english(settings.lang == crate::settings::Lang::En);
    *state::SETTINGS.write().unwrap() = settings.clone();
    state::set_exclusions(&db.exclusions().unwrap_or_default());
    let first_run = db.conn.query_row("SELECT count(*) FROM clips", [], |r| r.get::<_, i64>(0)).unwrap_or(0) == 0;

    let (wtx, wrx) = mpsc::channel();
    let (ctx, crx) = mpsc::channel();
    let writer_thread = writer::spawn(db, wrx);
    capture::spawn(crx, wtx.clone());

    let host = match create_host(&data_dir) {
        Some(h) => h,
        None => return 1,
    };
    state::set_host(host);
    start_watchdog(host, wtx.clone(), opts.no_hotkey);

    let boxed = Box::new(App {
        host,
        writer: wtx,
        capture: ctx,
        writer_thread: Some(writer_thread),
        taskbar_created: unsafe { RegisterWindowMessageW(windows::core::w!("TaskbarCreated")) },
        hotkey_ok: false,
        last_capture_fail: 0,
        no_hotkey: opts.no_hotkey,
    });
    APP.store(Box::into_raw(boxed), Ordering::SeqCst);

    // The hotkey first: it must work even if anything below is slow.
    step(2);
    if !opts.no_hotkey && !SETTINGS_DEGRADED.load(Ordering::SeqCst) {
        app().hotkey_ok = register_hotkey(host, settings.hotkey_mods, settings.hotkey_vk);
    }
    step(3);
    unsafe {
        let _ = AddClipboardFormatListener(host);
        step(4);
        let _ = WTSRegisterSessionNotification(host, NOTIFY_FOR_THIS_SESSION);
        SetTimer(Some(host), TIMER_RETENTION, 60 * 60 * 1000, None);
        SetTimer(Some(host), TIMER_WARMUP, 2000, None);
    }
    step(5);
    tray::add(host, false);
    if !opts.no_hotkey {
        if !app().hotkey_ok {
            tray::notice(host, "LocalClip", &tf(S::HotkeyBusy, &[&hotkey_label(settings.hotkey_mods, settings.hotkey_vk)]));
        }
    }
    if first_run && !opts.quiet && app().hotkey_ok {
        tray::notice(host, "LocalClip", &tf(S::Running, &[&hotkey_label(settings.hotkey_mods, settings.hotkey_vk)]));
    }
    log::event(
        "app.start",
        &format!("pid={} hotkey_ok={} restart={}", std::process::id(), app().hotkey_ok, RESTART_COUNT.load(Ordering::SeqCst)),
    );
    if opts.show_on_start {
        ui::popup::toggle(None);
    }
    trim_memory();

    unsafe {
        let mut msg = MSG::default();
        step(0);
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            UI_STEP.store(0x1_0000 | msg.message, Ordering::Relaxed);
            if ui::pre_translate(&msg) {
                UI_STEP.store(0, Ordering::Relaxed);
                continue;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            UI_STEP.store(0, Ordering::Relaxed);
        }
    }
    shutdown();
    0
}

fn create_host(data_dir: &std::path::Path) -> Option<HWND> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        let class = WStr::new(HOST_CLASS);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(host_proc),
            hInstance: hinst,
            lpszClassName: class.pcwstr(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let title = WStr::new(&host_title(data_dir));
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.pcwstr(),
            title.pcwstr(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        )
        .ok()
    }
}

fn shutdown() {
    let a = app();
    let s = state::settings();
    if s.clear_on_exit {
        let _ = a.writer.send(WriterMsg::Clear { keep_pinned: true });
    }
    let _ = a.writer.send(WriterMsg::Shutdown);
    if let Some(t) = a.writer_thread.take() {
        let _ = t.join();
    }
    log::event("app.exit", "");
}

/// Returns idle memory to the OS (called after the popup closes and at start).
pub fn trim_memory() {
    unsafe {
        use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
        use windows::Win32::System::Threading::GetCurrentProcess;
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

pub fn set_paused(paused: bool) {
    state::PAUSED.store(paused, Ordering::SeqCst);
    tray::update(app().host, paused);
    ui::popup::refresh(false);
    log::event("capture.pause", if paused { "on" } else { "off" });
}

pub fn confirm_clear(owner: HWND) {
    if ui::confirm(owner, t(S::ConfirmClear)) {
        let _ = app().writer.send(WriterMsg::Clear { keep_pinned: true });
    }
}

pub fn open_data_folder() {
    let dir = WStr::new(&state::data_dir().to_string_lossy());
    unsafe {
        ShellExecuteW(None, windows::core::w!("open"), dir.pcwstr(), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
    }
}

fn on_clipboard_update() {
    if state::PAUSED.load(Ordering::SeqCst) {
        return;
    }
    unsafe {
        let seq = GetClipboardSequenceNumber();
        let owner = GetClipboardOwner().unwrap_or_default();
        let fg = GetForegroundWindow();
        let fg_pid = util::window_pid(fg);
        let owner_pid = util::window_pid(owner);
        let fg_title = if owner_pid == 0 || owner_pid == fg_pid { util::window_title(fg) } else { String::new() };
        let _ = app().capture.send(Request { seq, owner_pid, fg_pid, fg_title });
    }
}

fn on_tray(lparam: LPARAM) {
    let event = (lparam.0 & 0xFFFF) as u32;
    match event {
        WM_LBUTTONUP | NIN_SELECT_ | NIN_KEYSELECT_ => ui::popup::toggle(None),
        WM_RBUTTONUP | WM_CONTEXTMENU => {
            let s = state::settings();
            let paused = state::PAUSED.load(Ordering::SeqCst);
            let cmd = tray::show_menu(app().host, paused, &hotkey_label(s.hotkey_mods, s.hotkey_vk));
            on_command(cmd);
        }
        _ => {}
    }
}

const NIN_SELECT_: u32 = WM_USER;
const NIN_KEYSELECT_: u32 = WM_USER + 1;

fn on_command(cmd: u32) {
    match cmd {
        tray::CMD_OPEN => ui::popup::toggle(None),
        tray::CMD_PAUSE => set_paused(!state::PAUSED.load(Ordering::SeqCst)),
        tray::CMD_SETTINGS => ui::settings_window::open(),
        tray::CMD_CLEAR => confirm_clear(app().host),
        tray::CMD_FOLDER => open_data_folder(),
        tray::CMD_EXIT => unsafe {
            let _ = DestroyWindow(app().host);
        },
        _ => {}
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let ready = !APP.load(Ordering::SeqCst).is_null();
        if !ready {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        match msg {
            WM_CLIPBOARDUPDATE => {
                on_clipboard_update();
                LRESULT(0)
            }
            WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
                ui::popup::toggle(None);
                LRESULT(0)
            }
            WM_APP_TRAY => {
                on_tray(lparam);
                LRESULT(0)
            }
            WM_APP_SHOW => {
                ui::popup::show(None);
                LRESULT(0)
            }
            WM_APP_DBCHANGED => {
                ui::popup::refresh(true);
                LRESULT(0)
            }
            WM_APP_CAPTURE_FAILED => {
                app().last_capture_fail = crate::model::now_ms();
                LRESULT(0)
            }
            WM_APP_NOTICE => LRESULT(0),
            WM_APP_RELOAD_SETTINGS => {
                apply_settings_from_db(hwnd);
                LRESULT(0)
            }
            WM_APP_TEST_COPY => {
                let t0 = std::time::Instant::now();
                let first = Db::open_reader(&state::data_dir()).ok().and_then(|c| {
                    let row = crate::db::search(&c, &crate::db::Query { limit: 1, ..Default::default() }).ok()?.into_iter().next()?;
                    crate::db::get_full(&c, row.id).ok().flatten()
                });
                let r = first.map(|f| crate::clip_write::put(hwnd, &f, crate::clip_write::Mode::Normal));
                log::event("test.copy", &format!("result={r:?} ms={}", t0.elapsed().as_millis()));
                LRESULT(0)
            }
            WM_APP_TEST_DROP_HOTKEY => {
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                LRESULT(0)
            }
            WM_APP_REREGISTER => {
                let s = state::settings();
                if !app().no_hotkey {
                    app().hotkey_ok = register_hotkey(hwnd, s.hotkey_mods, s.hotkey_vk);
                }
                LRESULT(0)
            }
            WM_APP_PING => {
                PING_SEEN.store(wparam.0 as u32, Ordering::SeqCst);
                LRESULT(0)
            }
            WM_APP_TEST_HANG => {
                // Test hook (only reachable from the local --test-hang command).
                std::thread::sleep(std::time::Duration::from_secs(120));
                LRESULT(0)
            }
            WM_APP_HIDE => {
                ui::popup::hide();
                LRESULT(0)
            }
            WM_APP_SETTINGS => {
                ui::settings_window::open();
                LRESULT(0)
            }
            WM_APP_PAUSE => {
                set_paused(wparam.0 != 0);
                LRESULT(0)
            }
            WM_WTSSESSION_CHANGE => {
                if wparam.0 as u32 == WTS_SESSION_LOCK {
                    ui::popup::hide();
                    if state::settings().clear_on_lock {
                        let _ = app().writer.send(WriterMsg::Clear { keep_pinned: true });
                    }
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_WARMUP => {
                let _ = KillTimer(Some(hwnd), TIMER_WARMUP);
                if !ui::popup::is_visible() {
                    ui::popup::warm_up();
                    trim_memory();
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_RETENTION => {
                let _ = app().writer.send(WriterMsg::ApplyRetention);
                LRESULT(0)
            }
            WM_ENDSESSION if wparam.0 != 0 => {
                shutdown();
                LRESULT(0)
            }
            WM_DESTROY => {
                let _ = RemoveClipboardFormatListener(hwnd);
                let _ = WTSUnRegisterSessionNotification(hwnd);
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                tray::remove(hwnd);
                ui::popup::destroy();
                PostQuitMessage(0);
                LRESULT(0)
            }
            m if m == app().taskbar_created && m != 0 => {
                tray::add(hwnd, state::PAUSED.load(Ordering::SeqCst));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
