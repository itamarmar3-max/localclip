//! Capture thread: reads the clipboard after each change notification.
//!
//! The UI thread only forwards a tiny request (sequence number + owner/foreground
//! process ids). All clipboard reading happens here, with a short retry loop when
//! another process holds the clipboard, and the clipboard is closed as soon as the
//! raw bytes are copied. Heavy work (PNG encoding, hashing, disk) is done later by
//! the writer thread.

use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;
use std::time::Duration;

use crate::clipfmt::{self, Opened, Read};
use crate::imaging;
use crate::log;
use crate::model::now_ms;
use crate::state;
use crate::util;
use crate::writer::WriterMsg;

const RENDER_FAILED: &str = "render-failed";

pub const MAX_TEXT_CHARS: usize = 5_000_000; // ~10 MB of UTF-16
pub const MAX_HTML_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 100 * 1024 * 1024;
pub const MAX_IMAGE_PIXELS: u64 = 25_000_000;

pub struct Request {
    pub seq: u32,
    pub owner_pid: u32,
    pub fg_pid: u32,
    pub fg_title: String,
}

pub enum RawImage {
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

pub enum Payload {
    Text { text: String, truncated: bool, html: Option<Vec<u8>>, rtf: Option<Vec<u8>> },
    Image(RawImage),
    Files { paths: Vec<String>, cut: bool },
}

pub struct Captured {
    pub payload: Payload,
    pub source_exe: Option<String>,
    pub source_title: Option<String>,
    pub ts: i64,
}

pub fn spawn(rx: Receiver<Request>, writer: Sender<WriterMsg>) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("capture".into())
        .spawn(move || {
            let mut pending: Option<Request> = None;
            loop {
                let mut req = match pending.take() {
                    Some(r) => r,
                    None => match rx.recv() {
                        Ok(r) => r,
                        Err(_) => break,
                    },
                };
                // Coalesce bursts (some apps update the clipboard several times per copy).
                thread::sleep(Duration::from_millis(30));
                while let Ok(newer) = rx.try_recv() {
                    req = newer;
                }
                // Delayed-rendering sources can fail to render while busy: retry briefly,
                // unless a newer copy has arrived in the meantime.
                let mut result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture_one(&req)));
                for _ in 0..3 {
                    if !matches!(result, Ok(Err(RENDER_FAILED))) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(150));
                    if let Ok(newer) = rx.try_recv() {
                        pending = Some(newer);
                        break;
                    }
                    result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| capture_one(&req)));
                }
                match result {
                    Ok(Ok(Some(c))) => {
                        let _ = writer.send(WriterMsg::Captured(c));
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(reason)) => {
                        log::event("capture.fail", reason);
                        state::post_host(state::WM_APP_CAPTURE_FAILED, 0, 0);
                    }
                    Err(_) => log::event("capture.panic", ""),
                }
            }
        })
        .expect("spawn capture thread")
}

fn skip(reason: &str) -> Result<Option<Captured>, &'static str> {
    log::event("capture.skip", reason);
    Ok(None)
}

fn capture_one(req: &Request) -> Result<Option<Captured>, &'static str> {
    if state::PAUSED.load(Ordering::SeqCst) {
        return Ok(None);
    }
    let own = state::OWN_SEQ.load(Ordering::SeqCst);
    let me = std::process::id();
    if (own != 0 && req.seq == own) || req.owner_pid == me {
        return Ok(None);
    }
    let settings = state::settings();
    let f = clipfmt::formats();

    let pid = if req.owner_pid != 0 { req.owner_pid } else { req.fg_pid };
    let source_exe = util::process_exe_name(pid);
    if let Some(exe) = &source_exe {
        if state::is_excluded_exe(exe) {
            return skip(&format!("excluded-app {exe}"));
        }
    }
    let source_title = if pid == req.fg_pid && !req.fg_title.is_empty() { Some(req.fg_title.clone()) } else { None };

    if settings.honor_exclusion_formats && (clipfmt::available(f.exclude_monitor) || clipfmt::available(f.viewer_ignore)) {
        return skip("excluded-format");
    }

    let Some(cb) = Opened::open(None, 10) else { return Err("clipboard-locked") };
    if settings.honor_exclusion_formats && clipfmt::read_dword(&cb, f.can_include_history) == Some(0) {
        return skip("history-disallowed");
    }

    let mut payload = None;
    if clipfmt::available(clipfmt::CF_HDROP_) {
        if let Some(paths) = clipfmt::read_file_list(&cb).filter(|p| !p.is_empty()) {
            let effect = clipfmt::read_dword(&cb, f.drop_effect).unwrap_or(1);
            let cut = effect & 2 != 0 && effect & 1 == 0;
            payload = Some(Payload::Files { paths, cut });
        }
    }
    if payload.is_none() && clipfmt::available(clipfmt::CF_UNICODE) {
        if let Some((text, truncated)) = clipfmt::read_unicode_text(&cb, MAX_TEXT_CHARS) {
            if !text.trim().is_empty() {
                let html = match clipfmt::read_bytes(&cb, f.html, MAX_HTML_BYTES) {
                    Read::Data(v) => Some(trim_nuls(v)),
                    _ => None,
                };
                let rtf = match clipfmt::read_bytes(&cb, f.rtf, MAX_HTML_BYTES) {
                    Read::Data(v) => Some(trim_nuls(v)),
                    _ => None,
                };
                payload = Some(Payload::Text { text, truncated, html, rtf });
            }
        }
    }
    if payload.is_none() && settings.save_images {
        if clipfmt::available(f.png) {
            match clipfmt::read_bytes(&cb, f.png, MAX_IMAGE_BYTES) {
                Read::Data(v) => match imaging::png_size(&v) {
                    Some((w, h)) if (w as u64) * (h as u64) <= MAX_IMAGE_PIXELS => {
                        payload = Some(Payload::Image(RawImage::Png(v)));
                    }
                    Some(_) => return skip("image-too-large"),
                    None => {}
                },
                Read::TooBig(_) => return skip("image-too-large"),
                Read::Missing => {}
            }
        }
        if payload.is_none() && clipfmt::available(clipfmt::CF_DIB_) {
            match clipfmt::read_dib(&cb, MAX_IMAGE_BYTES, MAX_IMAGE_PIXELS) {
                Read::Data(v) => payload = Some(Payload::Image(RawImage::Dib(v))),
                Read::TooBig(_) => return skip("image-too-large"),
                Read::Missing => {}
            }
        }
    }
    drop(cb);

    match payload {
        Some(payload) => Ok(Some(Captured { payload, source_exe, source_title, ts: now_ms() })),
        None if [clipfmt::CF_HDROP_, clipfmt::CF_UNICODE, f.png, clipfmt::CF_DIB_].iter().any(|&fmt| clipfmt::available(fmt)) => {
            Err(RENDER_FAILED)
        }
        None => skip("unsupported-format"),
    }
}

fn trim_nuls(mut v: Vec<u8>) -> Vec<u8> {
    while v.last() == Some(&0) {
        v.pop();
    }
    v
}
