//! Low-level clipboard access: opening with retry, reading and writing formats.

use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

use crate::util::WStr;

pub struct Formats {
    pub html: u32,
    pub rtf: u32,
    pub png: u32,
    pub drop_effect: u32,
    pub exclude_monitor: u32,
    pub can_include_history: u32,
    pub viewer_ignore: u32,
}

fn reg(name: &str) -> u32 {
    let w = WStr::new(name);
    unsafe { RegisterClipboardFormatW(w.pcwstr()) }
}

pub fn formats() -> &'static Formats {
    static F: OnceLock<Formats> = OnceLock::new();
    F.get_or_init(|| Formats {
        html: reg("HTML Format"),
        rtf: reg("Rich Text Format"),
        png: reg("PNG"),
        drop_effect: reg("Preferred DropEffect"),
        exclude_monitor: reg("ExcludeClipboardContentFromMonitorProcessing"),
        can_include_history: reg("CanIncludeInClipboardHistory"),
        viewer_ignore: reg("Clipboard Viewer Ignore"),
    })
}

pub const CF_UNICODE: u32 = CF_UNICODETEXT.0 as u32;
pub const CF_DIB_: u32 = CF_DIB.0 as u32;
pub const CF_HDROP_: u32 = CF_HDROP.0 as u32;

pub fn available(fmt: u32) -> bool {
    fmt != 0 && unsafe { IsClipboardFormatAvailable(fmt).is_ok() }
}

/// RAII guard: the clipboard is closed when this is dropped.
pub struct Opened;

impl Opened {
    /// Tries to open the clipboard, backing off while another process holds it.
    pub fn open(owner: Option<HWND>, attempts: u32) -> Option<Opened> {
        for i in 0..attempts {
            if unsafe { OpenClipboard(owner) }.is_ok() {
                crate::state::CLIP_OPEN_SINCE.store(crate::model::now_ms(), std::sync::atomic::Ordering::SeqCst);
                return Some(Opened);
            }
            thread::sleep(Duration::from_millis(10 + 10 * i as u64));
        }
        None
    }

    pub fn empty(&self) -> bool {
        unsafe { EmptyClipboard() }.is_ok()
    }
}

impl Drop for Opened {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
        crate::state::CLIP_OPEN_SINCE.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}

pub enum Read {
    Missing,
    TooBig(usize),
    Data(Vec<u8>),
}

fn handle(fmt: u32) -> Option<HGLOBAL> {
    let h = unsafe { GetClipboardData(fmt) }.ok()?;
    if h.is_invalid() { None } else { Some(HGLOBAL(h.0)) }
}

/// Reads raw bytes of a global-memory format, refusing anything larger than `max`.
pub fn read_bytes(_c: &Opened, fmt: u32, max: usize) -> Read {
    let Some(h) = handle(fmt) else { return Read::Missing };
    unsafe {
        let size = GlobalSize(h);
        if size == 0 {
            return Read::Missing;
        }
        if size > max {
            return Read::TooBig(size);
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return Read::Missing;
        }
        let v = std::slice::from_raw_parts(p, size).to_vec();
        let _ = GlobalUnlock(h);
        Read::Data(v)
    }
}

/// CF_UNICODETEXT as a String; `truncated` is set if it exceeded `max_chars`.
pub fn read_unicode_text(c: &Opened, max_chars: usize) -> Option<(String, bool)> {
    let Some(h) = handle(CF_UNICODE) else { return None };
    unsafe {
        let size = GlobalSize(h) / 2;
        if size == 0 {
            return None;
        }
        let p = GlobalLock(h) as *const u16;
        if p.is_null() {
            return None;
        }
        let all = std::slice::from_raw_parts(p, size);
        let end = all.iter().position(|&ch| ch == 0).unwrap_or(all.len());
        let truncated = end > max_chars;
        let s = String::from_utf16_lossy(&all[..end.min(max_chars)]);
        let _ = GlobalUnlock(h);
        let _ = c;
        Some((s, truncated))
    }
}

pub fn read_dword(c: &Opened, fmt: u32) -> Option<u32> {
    match read_bytes(c, fmt, 64) {
        Read::Data(v) if v.len() >= 4 => Some(u32::from_le_bytes([v[0], v[1], v[2], v[3]])),
        _ => None,
    }
}

pub fn read_file_list(_c: &Opened) -> Option<Vec<String>> {
    let h = handle(CF_HDROP_)?;
    let hdrop = HDROP(h.0);
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count.min(10_000) {
            let len = DragQueryFileW(hdrop, i, None);
            let mut buf = vec![0u16; len as usize + 1];
            let n = DragQueryFileW(hdrop, i, Some(&mut buf));
            out.push(String::from_utf16_lossy(&buf[..n as usize]));
        }
        Some(out)
    }
}

/// Header facts of a packed DIB, read before copying the pixels.
#[derive(Clone, Copy, Debug)]
pub struct DibInfo {
    pub width: i32,
    pub height: i32,
    pub bit_count: u16,
}

pub fn dib_info(bytes: &[u8]) -> Option<DibInfo> {
    if bytes.len() < 40 {
        return None;
    }
    let i32_at = |o: usize| i32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
    let header_size = i32_at(0);
    if header_size < 40 {
        return None;
    }
    Some(DibInfo { width: i32_at(4), height: i32_at(8), bit_count: u16::from_le_bytes([bytes[14], bytes[15]]) })
}

/// Reads CF_DIB only if it is within both the byte and the pixel limits.
pub fn read_dib(_c: &Opened, max_bytes: usize, max_pixels: u64) -> Read {
    let Some(h) = handle(CF_DIB_) else { return Read::Missing };
    unsafe {
        let size = GlobalSize(h);
        if size < 40 {
            return Read::Missing;
        }
        if size > max_bytes {
            return Read::TooBig(size);
        }
        let p = GlobalLock(h) as *const u8;
        if p.is_null() {
            return Read::Missing;
        }
        let header = std::slice::from_raw_parts(p, 40);
        let result = match dib_info(header) {
            Some(info) if (info.width.unsigned_abs() as u64) * (info.height.unsigned_abs() as u64) <= max_pixels => {
                Read::Data(std::slice::from_raw_parts(p, size).to_vec())
            }
            Some(info) => Read::TooBig((info.width.unsigned_abs() as usize) * (info.height.unsigned_abs() as usize) * 4),
            None => Read::Missing,
        };
        let _ = GlobalUnlock(h);
        result
    }
}

/// Places raw bytes on the (already opened and emptied) clipboard.
pub fn set_bytes(_c: &Opened, fmt: u32, data: &[u8]) -> bool {
    unsafe {
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE, data.len().max(1)) else { return false };
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        let _ = GlobalUnlock(h);
        if SetClipboardData(fmt, Some(HANDLE(h.0))).is_err() {
            let _ = GlobalFree(Some(h));
            return false;
        }
        true
    }
}

pub fn set_unicode_text(c: &Opened, s: &str) -> bool {
    let mut bytes = Vec::with_capacity(s.len() * 2 + 2);
    for u in s.encode_utf16().chain(std::iter::once(0)) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    set_bytes(c, CF_UNICODE, &bytes)
}

/// Builds a CF_HDROP payload (DROPFILES header + double-NUL-terminated wide paths).
pub fn build_dropfiles(paths: &[String]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&20u32.to_le_bytes()); // pFiles
    v.extend_from_slice(&0i32.to_le_bytes()); // pt.x
    v.extend_from_slice(&0i32.to_le_bytes()); // pt.y
    v.extend_from_slice(&0i32.to_le_bytes()); // fNC
    v.extend_from_slice(&1i32.to_le_bytes()); // fWide
    for p in paths {
        for u in p.encode_utf16() {
            v.extend_from_slice(&u.to_le_bytes());
        }
        v.extend_from_slice(&[0, 0]);
    }
    v.extend_from_slice(&[0, 0]);
    v
}

/// Parses the "HTML Format" header and returns the fragment as text (for display only).
pub fn html_fragment(raw: &[u8]) -> Option<String> {
    let head = std::str::from_utf8(&raw[..raw.len().min(512)]).ok().or_else(|| {
        let n = (0..raw.len().min(512)).rev().find(|&i| std::str::from_utf8(&raw[..i]).is_ok())?;
        std::str::from_utf8(&raw[..n]).ok()
    })?;
    let num = |key: &str| -> Option<usize> {
        let i = head.find(key)? + key.len();
        let digits: String = head[i..].chars().take_while(|c| c.is_ascii_digit()).collect();
        digits.parse().ok()
    };
    let (s, e) = (num("StartFragment:")?, num("EndFragment:")?);
    if s <= e && e <= raw.len() { Some(String::from_utf8_lossy(&raw[s..e]).into_owned()) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropfiles_layout() {
        let v = build_dropfiles(&["C:\\a.txt".into(), "D:\\b".into()]);
        assert_eq!(&v[0..4], &20u32.to_le_bytes());
        assert_eq!(&v[16..20], &1i32.to_le_bytes());
        let wide: Vec<u16> = v[20..].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let s = String::from_utf16(&wide).unwrap();
        assert_eq!(s, "C:\\a.txt\0D:\\b\0\0");
    }

    #[test]
    fn html_fragment_parse() {
        let body = "<html><body><!--StartFragment--><b>שלום</b><!--EndFragment--></body></html>";
        let header_len = 105;
        let frag_start = header_len + body.find("<b>").unwrap();
        let frag_end = header_len + body.find("<!--EndFragment").unwrap();
        let header = format!(
            "Version:0.9\r\nStartHTML:{:010}\r\nEndHTML:{:010}\r\nStartFragment:{:010}\r\nEndFragment:{:010}\r\n",
            header_len,
            header_len + body.len(),
            frag_start,
            frag_end
        );
        assert_eq!(header.len(), header_len);
        let raw = format!("{header}{body}");
        assert_eq!(html_fragment(raw.as_bytes()).unwrap(), "<b>שלום</b>");
    }

    #[test]
    fn dib_header() {
        let mut h = vec![0u8; 40];
        h[0..4].copy_from_slice(&40i32.to_le_bytes());
        h[4..8].copy_from_slice(&800i32.to_le_bytes());
        h[8..12].copy_from_slice(&(-600i32).to_le_bytes());
        h[14..16].copy_from_slice(&32u16.to_le_bytes());
        let i = dib_info(&h).unwrap();
        assert_eq!((i.width, i.height, i.bit_count), (800, -600, 32));
    }
}
