//! Plain data types shared between capture, storage, database and UI.

use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Text = 1,
    Image = 2,
    Files = 3,
}

impl Kind {
    pub fn from_i64(v: i64) -> Kind {
        match v {
            2 => Kind::Image,
            3 => Kind::Files,
            _ => Kind::Text,
        }
    }
}

// Bit flags stored in clips.flags.
pub const F_URL: i64 = 1;
pub const F_JSON: i64 = 2;
pub const F_RICH: i64 = 4;
pub const F_TRUNCATED: i64 = 8;
pub const F_CUT: i64 = 16;

#[derive(Clone, Debug, Default)]
pub struct FileEntry {
    pub path: String,
    pub size: Option<i64>,
    pub is_dir: bool,
}

#[derive(Clone, Debug)]
pub struct NewImage {
    pub png: Vec<u8>,
    pub thumb_png: Option<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

/// A freshly captured clipboard item, ready to be stored.
#[derive(Clone, Debug)]
pub struct NewClip {
    pub kind: Kind,
    pub flags: i64,
    pub hash: [u8; 16],
    pub text: Option<String>,
    pub html: Option<Vec<u8>>,
    pub rtf: Option<Vec<u8>>,
    pub image: Option<NewImage>,
    pub files: Vec<FileEntry>,
    pub source_exe: Option<String>,
    pub source_title: Option<String>,
    pub ts: i64,
}

impl NewClip {
    pub fn text(text: String, ts: i64) -> NewClip {
        let hash = hash_parts(Kind::Text, &[text.as_bytes()]);
        NewClip {
            kind: Kind::Text,
            flags: 0,
            hash,
            text: Some(text),
            html: None,
            rtf: None,
            image: None,
            files: Vec::new(),
            source_exe: None,
            source_title: None,
            ts,
        }
    }
}

/// A row as shown in the history window (never contains full large payloads).
#[derive(Clone, Debug)]
pub struct ClipRow {
    pub id: i64,
    pub kind: Kind,
    pub flags: i64,
    pub preview: String,
    pub title: Option<String>,
    pub source_exe: Option<String>,
    pub created_at: i64,
    pub last_copied_at: i64,
    pub copy_count: i64,
    pub use_count: i64,
    pub pinned: bool,
    pub thumb: Option<String>,
    pub width: i64,
    pub height: i64,
    pub byte_size: i64,
    pub file_count: i64,
}

/// Everything needed to put an item back on the clipboard or show its details.
#[derive(Clone, Debug)]
pub struct ClipFull {
    pub row: ClipRow,
    pub text: Option<String>,
    pub html: Option<Vec<u8>>,
    pub rtf: Option<Vec<u8>>,
    pub blob: Option<String>,
    pub files: Vec<FileEntry>,
    pub source_title: Option<String>,
}

pub fn hash_parts(kind: Kind, parts: &[&[u8]]) -> [u8; 16] {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(&[kind as u8]);
    for p in parts {
        h.update(&(p.len() as u64).to_le_bytes());
        h.update(p);
    }
    h.digest128().to_le_bytes()
}

pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
