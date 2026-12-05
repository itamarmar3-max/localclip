//! Writer thread: the only place that writes to the database and blob folder.
//! Converts captured payloads into stored clips (hash, PNG, thumbnail) and runs
//! retention. Notifies the UI thread after every change.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::thread;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

use crate::capture::{Captured, Payload, RawImage};
use crate::classify;
use crate::db::{Db, Policy};
use crate::imaging;
use crate::log;
use crate::model::*;
use crate::settings::Settings;
use crate::state;

pub const THUMB_W: u32 = 400;
pub const THUMB_H: u32 = 260;

pub enum WriterMsg {
    Captured(Captured),
    Pin(i64, bool),
    Delete(Vec<i64>),
    /// Hide items until the history window closes (Ctrl+Z can restore them).
    Trash(Vec<i64>),
    Restore(i64),
    PurgeTrash,
    SetTitle(i64, Option<String>),
    MarkUsed(i64),
    Clear { keep_pinned: bool },
    ApplyRetention,
    SaveSettings(Settings),
    SetExclusions(Vec<String>),
    AddExclusion(String),
    /// Creates a folder and replies with its id.
    CreateFolder(String, Sender<i64>),
    RenameFolder(i64, String),
    DeleteFolder(i64),
    SetInFolder(i64, i64, bool),
    SetFolderExclusive(i64, bool),
    /// Replies once every earlier message has been processed.
    Flush(Sender<()>),
    Shutdown,
}

pub fn policy(s: &Settings) -> Policy {
    Policy {
        max_items: s.max_items,
        max_age_days: s.max_age_days,
        max_disk_bytes: s.max_disk_bytes(),
        pinned_exempt: s.pinned_exempt,
    }
}

pub fn spawn(db: Db, rx: Receiver<WriterMsg>) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("writer".into())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            let wic = imaging::factory();
            // Anything left in the trash (e.g. after a crash) is removed for good.
            let _ = db.purge_trash();
            let _ = db.sweep_orphans();
            backup(&db);
            let _ = db.apply_retention(&policy(&state::settings()), now_ms());
            while let Ok(msg) = rx.recv() {
                if let WriterMsg::Shutdown = msg {
                    break;
                }
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(&db, wic.as_ref(), msg)));
                match r {
                    Ok(Ok(true)) => state::post_host(state::WM_APP_DBCHANGED, 0, 0),
                    Ok(Ok(false)) => {}
                    Ok(Err(e)) => log::event("writer.error", &e),
                    Err(_) => log::event("writer.panic", ""),
                }
            }
        })
        .expect("spawn writer thread")
}

fn handle(db: &Db, wic: Option<&windows::Win32::Graphics::Imaging::IWICImagingFactory>, msg: WriterMsg) -> Result<bool, String> {
    let e = |x: rusqlite::Error| x.to_string();
    match msg {
        WriterMsg::Captured(c) => {
            let changed = store(db, wic, c).map_err(e)?;
            if changed {
                db.apply_retention(&policy(&state::settings()), now_ms()).map_err(e)?;
            }
            Ok(changed)
        }
        WriterMsg::Pin(id, p) => db.set_pinned(id, p).map(|_| true).map_err(e),
        WriterMsg::Delete(ids) => db.delete_ids(&ids).map(|_| true).map_err(e),
        WriterMsg::Trash(ids) => db.trash(&ids, now_ms()).map(|_| true).map_err(e),
        WriterMsg::Restore(id) => db.restore(id).map(|_| true).map_err(e),
        WriterMsg::PurgeTrash => db.purge_trash().map(|n| n > 0).map_err(e),
        WriterMsg::SetTitle(id, t) => db.set_title(id, t.as_deref()).map(|_| true).map_err(e),
        WriterMsg::MarkUsed(id) => db.mark_used(id, now_ms()).map(|_| true).map_err(e),
        WriterMsg::Clear { keep_pinned } => {
            let n = db.clear(keep_pinned).map_err(e)?;
            log::event("history.clear", &format!("removed={n} keep_pinned={keep_pinned}"));
            Ok(true)
        }
        WriterMsg::ApplyRetention => {
            backup(db);
            db.apply_retention(&policy(&state::settings()), now_ms()).map(|n| n > 0).map_err(e)
        }
        WriterMsg::SaveSettings(s) => {
            s.save(&db.conn).map_err(e)?;
            db.apply_retention(&policy(&s), now_ms()).map_err(e)?;
            Ok(true)
        }
        WriterMsg::SetExclusions(list) => {
            db.set_exclusions(&list).map_err(e)?;
            state::set_exclusions(&db.exclusions().map_err(e)?);
            Ok(false)
        }
        WriterMsg::AddExclusion(exe) => {
            db.add_exclusion(&exe).map_err(e)?;
            state::set_exclusions(&db.exclusions().map_err(e)?);
            Ok(false)
        }
        WriterMsg::CreateFolder(name, reply) => {
            let id = db.create_folder(&name).map_err(e)?;
            let _ = reply.send(id);
            Ok(true)
        }
        WriterMsg::RenameFolder(id, name) => db.rename_folder(id, &name).map(|_| true).map_err(e),
        WriterMsg::DeleteFolder(id) => db.delete_folder(id).map(|_| true).map_err(e),
        WriterMsg::SetFolderExclusive(id, on) => db.set_folder_exclusive(id, on).map(|_| true).map_err(e),
        WriterMsg::SetInFolder(clip, folder, inside) => db.set_in_folder(clip, folder, inside).map(|_| true).map_err(e),
        WriterMsg::Flush(reply) => {
            let _ = reply.send(());
            Ok(false)
        }
        WriterMsg::Shutdown => Ok(false),
    }
}

/// Stores a captured item. Returns true if the history changed.
fn store(db: &Db, wic: Option<&windows::Win32::Graphics::Imaging::IWICImagingFactory>, c: Captured) -> rusqlite::Result<bool> {
    let base = |kind: Kind, hash: [u8; 16]| NewClip {
        kind,
        flags: 0,
        hash,
        text: None,
        html: None,
        rtf: None,
        image: None,
        files: Vec::new(),
        source_exe: c.source_exe.clone(),
        source_title: c.source_title.clone(),
        ts: c.ts,
    };
    let clip = match c.payload {
        Payload::Text { text, truncated, html, rtf } => {
            let mut clip = base(Kind::Text, hash_parts(Kind::Text, &[text.as_bytes()]));
            clip.flags = classify::text_flags(&text);
            if html.is_some() || rtf.is_some() {
                clip.flags |= F_RICH;
            }
            if truncated {
                clip.flags |= F_TRUNCATED;
            }
            clip.text = Some(text);
            clip.html = html;
            clip.rtf = rtf;
            log::event("capture.text", &format!("chars={} rich={}", clip.text.as_ref().map_or(0, |t| t.len()), clip.flags & F_RICH != 0));
            clip
        }
        Payload::Files { paths, cut } => {
            let mut key: Vec<String> = paths.iter().map(|p| p.to_lowercase()).collect();
            key.sort();
            let mut clip = base(Kind::Files, hash_parts(Kind::Files, &[key.join("\n").as_bytes()]));
            if cut {
                clip.flags |= F_CUT;
            }
            clip.files = paths.iter().map(|p| file_entry(p)).collect();
            clip.text = Some(paths.join("\n"));
            log::event("capture.files", &format!("count={}", paths.len()));
            clip
        }
        Payload::Image(raw) => {
            let Some(wic) = wic else { return Ok(false) };
            let hash = match &raw {
                RawImage::Png(b) | RawImage::Dib(b) => hash_parts(Kind::Image, &[b]),
            };
            if let Some(id) = db.touch_existing(Kind::Image, &hash, c.ts)? {
                state::FOCUS_ID.store(id, std::sync::atomic::Ordering::SeqCst);
                return Ok(true);
            }
            let png = match raw {
                RawImage::Png(b) => b,
                RawImage::Dib(dib) => {
                    let Some((w, h, px)) = imaging::dib_to_bgra(&dib) else {
                        log::event("capture.skip", "dib-unsupported");
                        return Ok(false);
                    };
                    drop(dib);
                    match imaging::encode_png_bgra(wic, w, h, &px) {
                        Some(p) => p,
                        None => return Ok(false),
                    }
                }
            };
            let Some((width, height)) = imaging::png_size(&png) else { return Ok(false) };
            let thumb_png = imaging::thumbnail(wic, &png, THUMB_W, THUMB_H);
            let mut clip = base(Kind::Image, hash);
            log::event("capture.image", &format!("{width}x{height} bytes={}", png.len()));
            clip.image = Some(NewImage { png, thumb_png, width, height });
            clip
        }
    };
    let (id, new) = db.insert(&clip)?;
    // Copying something already in the list keeps its place; the next opening
    // of the history starts on it. A new item resets that.
    state::FOCUS_ID.store(if new { 0 } else { id }, std::sync::atomic::Ordering::SeqCst);
    Ok(true)
}

/// Daily safety copy of the database (history, settings, folders).
fn backup(db: &Db) {
    match db.backup_if_due(&state::data_dir(), 2 * 60 * 60 * 1000) {
        Ok(Some(bytes)) => log::event("backup.ok", &format!("bytes={bytes}")),
        Ok(None) => {}
        Err(err) => log::event("backup.fail", &err.to_string()),
    }
}

fn file_entry(p: &str) -> FileEntry {
    // Never touch network paths here: a slow share must not stall the writer.
    if p.starts_with("\\\\") {
        return FileEntry { path: p.to_string(), size: None, is_dir: false };
    }
    match std::fs::metadata(PathBuf::from(p)) {
        Ok(m) => FileEntry { path: p.to_string(), size: if m.is_dir() { None } else { Some(m.len() as i64) }, is_dir: m.is_dir() },
        Err(_) => FileEntry { path: p.to_string(), size: None, is_dir: false },
    }
}
