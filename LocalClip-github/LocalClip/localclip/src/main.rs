#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod capture;
mod classify;
mod clip_write;
mod clipfmt;
mod db;
mod diag;
mod imaging;
mod log;
mod model;
mod paste;
mod settings;
mod state;
mod strings;
mod tray;
mod ui;
mod util;
mod writer;

use std::io::Write;
use std::path::PathBuf;

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, PostMessageW, WM_CLOSE};

#[derive(Default)]
struct Args {
    data_dir: Option<PathBuf>,
    no_hotkey: bool,
    background: bool,
    show: bool,
    quit: bool,
    settings: bool,
    hide: bool,
    pause: Option<bool>,
    wait_pid: Option<u32>,
    restart_count: u32,
    test_drop_hotkey: bool,
    test_copy: bool,
    test_hang: bool,
    dump: Option<PathBuf>,
    bench: Option<(usize, PathBuf)>,
}

fn parse_args() -> Args {
    let mut a = Args::default();
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--data-dir" => a.data_dir = it.next().map(PathBuf::from),
            "--no-hotkey" => a.no_hotkey = true,
            "--background" => a.background = true,
            "--show" => a.show = true,
            "--quit" => a.quit = true,
            "--settings" => a.settings = true,
            "--hide" => a.hide = true,
            "--pause" => a.pause = it.next().map(|v| v == "on"),
            "--wait-pid" => a.wait_pid = it.next().and_then(|v| v.parse().ok()),
            "--test-hang" => a.test_hang = true,
            "--test-drop-hotkey" => a.test_drop_hotkey = true,
            "--test-copy" => a.test_copy = true,
            "--restart-count" => a.restart_count = it.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--dump" => a.dump = it.next().map(PathBuf::from),
            "--bench" => {
                let n = it.next().and_then(|v| v.parse().ok()).unwrap_or(10_000);
                a.bench = it.next().map(|p| (n, PathBuf::from(p)));
            }
            _ => {}
        }
    }
    a
}

fn main() {
    // Any unexpected error is written to the diagnostics log. On the UI thread a
    // panic ends the process, so a fresh instance is started to take over.
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        log::fallback("panic", &format!("thread={thread} {info}"));
        log::event("panic", &format!("thread={thread} {info}"));
        if thread == "main" && app::RESTART_COUNT.load(std::sync::atomic::Ordering::SeqCst) < 5 {
            app::restart_self();
        }
    }));
    let args = parse_args();
    app::RESTART_COUNT.store(args.restart_count, std::sync::atomic::Ordering::SeqCst);
    if let Some(d) = &args.data_dir {
        let _ = state::DATA_DIR.set(d.clone());
    }
    let data_dir = state::data_dir();
    let mut restart = Vec::new();
    if let Some(d) = &args.data_dir {
        restart.push("--data-dir".to_string());
        restart.push(d.to_string_lossy().to_string());
    }
    if args.no_hotkey {
        restart.push("--no-hotkey".to_string());
    }
    let _ = app::RESTART_ARGS.set(restart);

    if let Some(out) = &args.dump {
        std::process::exit(dump(out));
    }
    if let Some((n, out)) = &args.bench {
        std::process::exit(bench(*n, out));
    }

    if let Some(pid) = args.wait_pid {
        // Restart after a hang: let the old process finish exiting first.
        wait_for_exit(pid, 15_000);
    }

    let mut existing = app::find_instance(&data_dir);
    if args.test_copy {
        if let Some(h) = existing {
            unsafe {
                let _ = PostMessageW(Some(h), state::WM_APP_TEST_COPY, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    if args.test_drop_hotkey {
        if let Some(h) = existing {
            unsafe {
                let _ = PostMessageW(Some(h), state::WM_APP_TEST_DROP_HOTKEY, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    if args.test_hang {
        if let Some(h) = existing {
            unsafe {
                let _ = PostMessageW(Some(h), state::WM_APP_TEST_HANG, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    // A running instance that no longer responds (e.g. stuck in a system call) would
    // swallow every "open" request. Replace it instead of handing the request over.
    if let Some(h) = existing {
        if !args.quit && !responds(h) {
            let pid = util::window_pid(h);
            log::init(&data_dir);
            log::event("instance.replace", "previous instance not responding");
            kill(pid);
            wait_for_exit(pid, 5000);
            existing = None;
        }
    }
    if args.quit {
        if let Some(h) = existing {
            unsafe {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }

    if args.hide {
        if let Some(h) = existing {
            unsafe {
                let _ = PostMessageW(Some(h), state::WM_APP_HIDE, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }
    if let Some(on) = args.pause {
        if let Some(h) = existing {
            unsafe {
                let _ = PostMessageW(Some(h), state::WM_APP_PAUSE, WPARAM(on as usize), LPARAM(0));
            }
        }
        return;
    }

    let mutex_name = util::WStr::new(&format!("Local\\LocalClip-{}", app::instance_tag(&data_dir)));
    let _mutex = unsafe { CreateMutexW(None, true, mutex_name.pcwstr()) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // Another instance owns this data folder: ask it to open the history instead.
        if let Some(h) = existing {
            unsafe {
                let _ = AllowSetForegroundWindow(util::window_pid(h));
                let msg = if args.settings { state::WM_APP_SETTINGS } else { state::WM_APP_SHOW };
                let _ = PostMessageW(Some(h), msg, WPARAM(0), LPARAM(0));
            }
        }
        return;
    }

    let _ = &existing;
    let code = app::run(app::RunOptions {
        no_hotkey: args.no_hotkey,
        show_on_start: args.show,
        quiet: args.background || args.no_hotkey,
    });
    std::process::exit(code);
}

/// Test helper: writes the stored history as tab-separated lines.
fn dump(out: &PathBuf) -> i32 {
    let dir = state::data_dir();
    let Ok(conn) = db::Db::open_reader(&dir) else { return 2 };
    let q = db::Query { limit: 100_000, ..Default::default() };
    let Ok(rows) = db::search(&conn, &q) else { return 3 };
    let Ok(mut f) = std::fs::File::create(out) else { return 4 };
    let names: std::collections::HashMap<i64, String> = db::folders(&conn).unwrap_or_default().into_iter().collect();
    let _ = writeln!(f, "id\tkind\tflags\tcopies\tuses\tpinned\tsource\twidth\theight\tfiles\tfolders\ttitle\tpreview");
    for r in rows {
        let preview: String = r.preview.chars().take(300).collect::<String>().replace('\r', "\\r").replace('\n', "\\n").replace('\t', "\\t");
        let folders: Vec<String> =
            db::folders_of(&conn, r.id).unwrap_or_default().iter().filter_map(|id| names.get(id).cloned()).collect();
        let _ = writeln!(
            f,
            "{}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            r.id,
            r.kind,
            r.flags,
            r.copy_count,
            r.use_count,
            r.pinned as u8,
            r.source_exe.unwrap_or_default(),
            r.width,
            r.height,
            r.file_count,
            folders.join("|"),
            r.title.unwrap_or_default(),
            preview
        );
    }
    0
}

/// Fills a fresh data folder with `n` synthetic items and times typical searches.
fn bench(n: usize, out: &PathBuf) -> i32 {
    let dir = state::data_dir();
    let Ok(db) = db::Db::open(&dir) else { return 2 };
    let words = ["שלום", "עולם", "והבית", "הספר", "קפה", "hello", "world", "rust", "clipboard", "meeting", "https://example.com/page", "{\"id\": 5}"];
    let t0 = std::time::Instant::now();
    let _ = db.conn.execute_batch("BEGIN");
    for i in 0..n {
        let mut s = String::new();
        for j in 0..30 {
            s.push_str(words[(i * 7 + j * 13) % words.len()]);
            s.push(' ');
        }
        s.push_str(&format!("item-{i}"));
        let mut c = model::NewClip::text(s, model::now_ms() - (n - i) as i64 * 1000);
        c.source_exe = Some(if i % 3 == 0 { "chrome.exe" } else { "winword.exe" }.into());
        let _ = db.insert(&c);
    }
    let _ = db.conn.execute_batch("COMMIT");
    let fill_ms = t0.elapsed().as_millis();
    // Let the app keep everything we just generated.
    let mut s = settings::Settings::load(&db.conn);
    s.max_items = (n as i64).clamp(500, settings::MAX_ITEMS_LIMIT);
    s.max_age_days = 0;
    s.max_disk_mb = 2000;
    let _ = s.save(&db.conn);
    drop(db);
    let Ok(conn) = db::Db::open_reader(&dir) else { return 3 };
    let Ok(mut f) = std::fs::File::create(out) else { return 4 };
    let _ = writeln!(f, "filled {n} items in {fill_ms} ms");
    for query in ["", "בית", "clipboard", "item-4242", "ש", "עולם hello", "chrome", "zzzz-not-found"] {
        let mut times = Vec::new();
        let mut count = 0;
        for _ in 0..20 {
            let t = std::time::Instant::now();
            let rows = db::search(&conn, &db::Query { text: query.into(), ..Default::default() }).unwrap_or_default();
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            count = rows.len();
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let p95 = times[(times.len() * 95 / 100).min(times.len() - 1)];
        let _ = writeln!(f, "search {query:?}: {count} rows, median {:.2} ms, p95 {:.2} ms", times[times.len() / 2], p95);
    }
    0
}

/// True if the window's thread answers within a few seconds.
fn responds(h: windows::Win32::Foundation::HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_NULL};
    let mut result = 0usize;
    unsafe { SendMessageTimeoutW(h, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, 4000, Some(&mut result)).0 != 0 }
}

fn kill(pid: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 4);
            let _ = CloseHandle(h);
        }
    }
}

fn wait_for_exit(pid: u32, ms: u32) {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            let _ = WaitForSingleObject(h, ms);
            let _ = CloseHandle(h);
        }
    }
}
