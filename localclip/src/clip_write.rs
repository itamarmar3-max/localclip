//! Puts a stored item back on the Windows clipboard in its original formats.

use std::sync::atomic::Ordering;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;

use crate::clipfmt::{self, Opened};
use crate::imaging;
use crate::model::{ClipFull, Kind};
use crate::state;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    PlainText,
}

#[derive(Debug, PartialEq, Eq)]
pub enum WriteError {
    Locked,
    FilesMissing,
    Failed,
    /// Another program did not let go (e.g. the previous clipboard owner is hung).
    Timeout,
}

/// How long the UI waits for the clipboard write before giving up.
const WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Puts an item on the clipboard from a short-lived worker thread. Emptying the
/// clipboard synchronously notifies the previous owner; if that program is hung,
/// only the worker waits — the UI gets `Timeout` after a few seconds and stays usable.
pub fn put(_owner: HWND, full: &ClipFull, mode: Mode) -> Result<(), WriteError> {
    let full = full.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("clipwrite".into()).spawn(move || {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let _ = tx.send(put_now(&full, mode));
    });
    if spawned.is_err() {
        return Err(WriteError::Failed);
    }
    match rx.recv_timeout(WRITE_TIMEOUT) {
        Ok(r) => r,
        Err(_) => {
            crate::log::event("clipwrite.timeout", "clipboard write did not finish in time");
            Err(WriteError::Timeout)
        }
    }
}

fn with_nul(v: &[u8]) -> Vec<u8> {
    let mut out = v.to_vec();
    out.push(0);
    out
}

fn put_now(full: &ClipFull, mode: Mode) -> Result<(), WriteError> {
    let f = clipfmt::formats();
    // Prepare payloads before opening the clipboard, so it is held as briefly as possible.
    let mut text: Option<String> = None;
    let mut extra: Vec<(u32, Vec<u8>)> = Vec::new();
    match full.row.kind {
        Kind::Text => {
            text = full.text.clone();
            if mode == Mode::Normal {
                if let Some(h) = &full.html {
                    extra.push((f.html, with_nul(h)));
                }
                if let Some(r) = &full.rtf {
                    extra.push((f.rtf, with_nul(r)));
                }
            }
        }
        Kind::Files => {
            let existing: Vec<String> = full
                .files
                .iter()
                .map(|e| e.path.clone())
                .filter(|p| p.starts_with("\\\\") || std::path::Path::new(p).exists())
                .collect();
            if mode == Mode::PlainText {
                text = Some(full.files.iter().map(|e| e.path.as_str()).collect::<Vec<_>>().join("\r\n"));
            } else {
                if existing.is_empty() {
                    return Err(WriteError::FilesMissing);
                }
                extra.push((clipfmt::CF_HDROP_, clipfmt::build_dropfiles(&existing)));
                // Always "copy": re-pasting an old cut must never move files.
                extra.push((f.drop_effect, 1u32.to_le_bytes().to_vec()));
                text = Some(existing.join("\r\n"));
            }
        }
        Kind::Image => {
            let blob = full.blob.as_ref().ok_or(WriteError::Failed)?;
            let png = std::fs::read(crate::db::blobs_dir(&state::data_dir()).join(blob)).map_err(|_| WriteError::Failed)?;
            let wic = imaging::factory().ok_or(WriteError::Failed)?;
            let (w, h, px) = imaging::decode_bgra(&wic, &png).ok_or(WriteError::Failed)?;
            extra.push((clipfmt::CF_DIB_, imaging::bgra_to_dib(w, h, &px)));
            extra.push((f.png, png));
        }
    }

    let cb = Opened::open(None, 10).ok_or(WriteError::Locked)?;
    if !cb.empty() {
        return Err(WriteError::Failed);
    }
    let mut ok = true;
    if let Some(t) = &text {
        ok &= clipfmt::set_unicode_text(&cb, t);
    }
    for (fmt, data) in &extra {
        ok &= clipfmt::set_bytes(&cb, *fmt, data);
    }
    drop(cb);
    state::OWN_SEQ.store(unsafe { GetClipboardSequenceNumber() }, Ordering::SeqCst);
    if ok { Ok(()) } else { Err(WriteError::Failed) }
}
