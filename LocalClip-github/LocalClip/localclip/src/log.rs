//! Tiny technical log: event code + time + non-sensitive detail. Never clip content.
//!
//! Logging must never be the thing that fails: a poisoned lock is recovered, and if
//! the main log cannot be written, the event and the exact OS error go to a fallback
//! file in %TEMP% so problems are still diagnosable.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

static LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
const MAX_LOG: u64 = 256 * 1024;
/// Consecutive failures to write the main log (read by the health monitor).
pub static FAILURES: AtomicU32 = AtomicU32::new(0);

pub fn init(data_dir: &std::path::Path) {
    *LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(data_dir.join("log.txt"));
}

fn line(code: &str, detail: &str) -> String {
    format!("{} pid={} {code} {detail}", crate::model::now_ms(), std::process::id())
}

/// Fallback diagnostics file, used when the main log fails (and for crash reports).
pub fn fallback(code: &str, detail: &str) {
    let path = std::env::temp_dir().join("LocalClip-diag.log");
    if fs::metadata(&path).map(|m| m.len() > MAX_LOG).unwrap_or(false) {
        let _ = fs::rename(&path, path.with_extension("old.log"));
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "{}", line(code, detail));
    }
}

/// `detail` must never contain clipboard content — only codes, counts, sizes, exe names.
pub fn event(code: &str, detail: &str) {
    let path = LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let Some(path) = path else {
        fallback(code, &format!("{detail} (log not initialized)"));
        return;
    };
    if fs::metadata(&path).map(|m| m.len() > MAX_LOG).unwrap_or(false) {
        let _ = fs::rename(&path, path.with_extension("old.txt"));
    }
    let result = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut f| writeln!(f, "{} {code} {detail}", crate::model::now_ms()));
    match result {
        Ok(()) => FAILURES.store(0, Ordering::SeqCst),
        Err(e) => {
            FAILURES.fetch_add(1, Ordering::SeqCst);
            fallback(code, &format!("{detail} [main log write failed: {e} (os {:?})]", e.raw_os_error()));
        }
    }
}

/// True if the main log file can be opened for appending right now.
pub fn writable() -> bool {
    let path = LOG_PATH.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match path {
        Some(p) => match OpenOptions::new().create(true).append(true).open(&p) {
            Ok(_) => true,
            Err(e) => {
                fallback("health.log", &format!("cannot open main log: {e} (os {:?})", e.raw_os_error()));
                false
            }
        },
        None => false,
    }
}
