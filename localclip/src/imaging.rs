//! Image conversion with WIC (built into Windows): DIB -> PNG, thumbnails, decoding.
//! Every function expects COM to be initialized on the calling thread.

use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IStream, STATFLAG_NONAME, STREAM_SEEK_SET};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::GUID;

pub fn factory() -> Option<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() }
}

/// Width/height from a PNG's IHDR chunk, without decoding.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[0..8] != b"\x89PNG\r\n\x1a\n" || &png[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let h = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    Some((w, h))
}

/// Converts a packed DIB (CF_DIB contents) to top-down BGRA pixels.
pub fn dib_to_bgra(dib: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    let u32_at = |o: usize| -> Option<u32> { Some(u32::from_le_bytes(dib.get(o..o + 4)?.try_into().ok()?)) };
    let header_size = u32_at(0)? as usize;
    let width = u32_at(4)? as i32;
    let height = u32_at(8)? as i32;
    let bits = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?) as u32;
    let compression = u32_at(16)?;
    let clr_used = u32_at(32)?;
    if width <= 0 || height == 0 || header_size < 40 {
        return None;
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let top_down = height < 0;
    // BI_RGB = 0, BI_BITFIELDS = 3. Compressed DIBs (RLE/JPEG/PNG) are not handled.
    if compression != 0 && compression != 3 {
        return None;
    }
    let masks_extra = if compression == 3 && header_size == 40 { 12 } else { 0 };
    let palette_len = if bits <= 8 { if clr_used > 0 { clr_used as usize } else { 1usize << bits } } else { 0 };
    let palette_off = header_size + masks_extra;
    let pixels_off = palette_off + palette_len * 4;
    let stride = ((w * bits as usize + 31) / 32) * 4;
    if dib.len() < pixels_off + stride * h {
        return None;
    }
    let palette = &dib[palette_off..palette_off + palette_len * 4];
    let src = &dib[pixels_off..];
    let mut out = vec![0u8; w * h * 4];
    let mut any_alpha = false;
    for y in 0..h {
        let sy = if top_down { y } else { h - 1 - y };
        let row = &src[sy * stride..sy * stride + stride];
        let dst = &mut out[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let (b, g, r, a) = match bits {
                32 => {
                    let p = &row[x * 4..x * 4 + 4];
                    (p[0], p[1], p[2], p[3])
                }
                24 => {
                    let p = &row[x * 3..x * 3 + 3];
                    (p[0], p[1], p[2], 255)
                }
                16 => {
                    // 5-5-5 (the BI_RGB default).
                    let v = u16::from_le_bytes([row[x * 2], row[x * 2 + 1]]);
                    let c = |s: u16| (((v >> s) & 0x1f) as u32 * 255 / 31) as u8;
                    (c(0), c(5), c(10), 255)
                }
                8 | 4 | 1 => {
                    let idx = match bits {
                        8 => row[x] as usize,
                        4 => ((row[x / 2] >> (if x % 2 == 0 { 4 } else { 0 })) & 0xf) as usize,
                        _ => ((row[x / 8] >> (7 - x % 8)) & 1) as usize,
                    };
                    let p = palette.get(idx * 4..idx * 4 + 4)?;
                    (p[0], p[1], p[2], 255)
                }
                _ => return None,
            };
            if bits == 32 && a != 0 {
                any_alpha = true;
            }
            dst[x * 4..x * 4 + 4].copy_from_slice(&[b, g, r, a]);
        }
    }
    if bits == 32 && !any_alpha {
        // Most 32-bit clipboard bitmaps leave alpha at zero, meaning "opaque".
        for px in out.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    Some((w as u32, h as u32, out))
}

fn mem_stream(data: Option<&[u8]>) -> Option<IStream> {
    unsafe { SHCreateMemStream(data) }
}

fn stream_bytes(stream: &IStream) -> Option<Vec<u8>> {
    unsafe {
        let mut stat = Default::default();
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        let len = stat.cbSize as usize;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut buf = vec![0u8; len];
        let mut read = 0u32;
        stream.Read(buf.as_mut_ptr() as *mut _, len as u32, Some(&mut read)).ok().ok()?;
        buf.truncate(read as usize);
        Some(buf)
    }
}

fn encode_png_source(f: &IWICImagingFactory, src: &IWICBitmapSource) -> Option<Vec<u8>> {
    unsafe {
        let stream = mem_stream(None)?;
        let enc = f.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
        enc.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
        let mut frame = None;
        let mut props = None;
        enc.CreateNewFrame(&mut frame, &mut props).ok()?;
        let frame = frame?;
        frame.Initialize(props.as_ref()).ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        src.GetSize(&mut w, &mut h).ok()?;
        frame.SetSize(w, h).ok()?;
        let mut fmt: GUID = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut fmt).ok()?;
        frame.WriteSource(src, std::ptr::null()).ok()?;
        frame.Commit().ok()?;
        enc.Commit().ok()?;
        stream_bytes(&stream)
    }
}

pub fn encode_png_bgra(f: &IWICImagingFactory, w: u32, h: u32, bgra: &[u8]) -> Option<Vec<u8>> {
    unsafe {
        let bmp = f.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppBGRA, w * 4, bgra).ok()?;
        encode_png_source(f, &bmp.into())
    }
}

fn decode_frame(f: &IWICImagingFactory, png: &[u8]) -> Option<(IWICBitmapFrameDecode, IStream)> {
    unsafe {
        let stream = mem_stream(Some(png))?;
        let dec = f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
        Some((dec.GetFrame(0).ok()?, stream))
    }
}

/// Downscaled PNG that fits in max_w x max_h (never upscales).
pub fn thumbnail(f: &IWICImagingFactory, png: &[u8], max_w: u32, max_h: u32) -> Option<Vec<u8>> {
    unsafe {
        let (frame, _stream) = decode_frame(f, png)?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 {
            return None;
        }
        let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64).min(1.0);
        let (tw, th) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let scaler = f.CreateBitmapScaler().ok()?;
        scaler.Initialize(&conv, tw, th, WICBitmapInterpolationModeFant).ok()?;
        encode_png_source(f, &scaler.into())
    }
}

/// Decodes a PNG to top-down BGRA pixels.
pub fn decode_bgra(f: &IWICImagingFactory, png: &[u8]) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let (frame, _stream) = decode_frame(f, png)?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        conv.GetSize(&mut w, &mut h).ok()?;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut buf).ok()?;
        Some((w, h, buf))
    }
}

/// Builds a bottom-up 32-bit CF_DIB payload from BGRA pixels.
pub fn bgra_to_dib(w: u32, h: u32, bgra: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(40 + bgra.len());
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&(w as i32).to_le_bytes());
    v.extend_from_slice(&(h as i32).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&32u16.to_le_bytes());
    v.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    v.extend_from_slice(&(bgra.len() as u32).to_le_bytes());
    v.extend_from_slice(&[0u8; 16]);
    let stride = (w * 4) as usize;
    for y in (0..h as usize).rev() {
        v.extend_from_slice(&bgra[y * stride..(y + 1) * stride]);
    }
    v
}

/// Loads an image file as a premultiplied-BGRA WIC source for Direct2D.
pub fn load_for_d2d(f: &IWICImagingFactory, path: &std::path::Path) -> Option<IWICFormatConverter> {
    unsafe {
        let wpath = crate::util::WStr::new(&path.to_string_lossy());
        let dec = f
            .CreateDecoderFromFilename(
                wpath.pcwstr(),
                None,
                windows::Win32::Foundation::GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )
            .ok()?;
        let frame = dec.GetFrame(0).ok()?;
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        Some(conv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    #[test]
    fn dib_png_roundtrip_and_thumb() {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let f = factory().unwrap();
        // 3x2 bottom-up 24-bit DIB: rows padded to 12 bytes.
        let mut dib = vec![0u8; 40];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&3i32.to_le_bytes());
        dib[8..12].copy_from_slice(&2i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        // bottom row: blue pixels; top row: red pixels
        dib.extend_from_slice(&[255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 0]);
        dib.extend_from_slice(&[0, 0, 255, 0, 0, 255, 0, 0, 255, 0, 0, 0]);
        let (w, h, px) = dib_to_bgra(&dib).unwrap();
        assert_eq!((w, h), (3, 2));
        assert_eq!(&px[0..4], &[0, 0, 255, 255], "top-left is red");
        assert_eq!(&px[12..16], &[255, 0, 0, 255], "bottom-left is blue");
        let png = encode_png_bgra(&f, w, h, &px).unwrap();
        assert_eq!(png_size(&png), Some((3, 2)));
        let (_, _, back) = decode_bgra(&f, &png).unwrap();
        assert_eq!(back, px);
        let big: Vec<u8> = (0..400 * 300).flat_map(|i| [(i % 256) as u8, 0, 0, 255]).collect();
        let big_png = encode_png_bgra(&f, 400, 300, &big).unwrap();
        let t = thumbnail(&f, &big_png, 100, 100).unwrap();
        assert_eq!(png_size(&t), Some((100, 75)));
        let dib2 = bgra_to_dib(w, h, &px);
        let (_, _, px2) = dib_to_bgra(&dib2).unwrap();
        assert_eq!(px2, px);
    }
}
