//! Les photos d'une discussion : collées, choisies ou lâchées sur la bulle.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use windows::core::w;
use windows::Win32::Foundation::HGLOBAL;
use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

/// Claude refuse les images plus lourdes.
const HEAVIEST: u64 = 5_000_000;

fn kind(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

pub fn is_photo(path: &Path) -> bool {
    kind(path).is_some()
}

pub fn too_heavy(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.len() > HEAVIEST)
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, &b)| n | (b as u32) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    out
}

/// La photo telle que Claude la reçoit.
pub fn block(path: &Path) -> Option<Value> {
    let data = std::fs::read(path).ok()?;
    Some(json!({"type": "image", "source": {"type": "base64", "media_type": kind(path)?, "data": base64(&data)}}))
}

/// Une image du presse-papiers « DIB » (capture d'écran) réécrite en PNG.
fn dib_to_png(dib: &[u8], to: &Path) -> Option<()> {
    let number = |a: usize| dib.get(a..a + 4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (head, width, height) = (number(0)? as usize, number(4)?, number(8)?);
    let bits = u16::from_le_bytes([*dib.get(14)?, *dib.get(15)?]) as usize;
    let compression = number(16)?;
    if !(bits == 24 || bits == 32) || !(compression == 0 || compression == 3) || width <= 0 || height == 0 || width > 12_000 || height.unsigned_abs() > 12_000 {
        return None;
    }
    let (w, h) = (width as usize, height.unsigned_abs() as usize);
    let row = (w * bits / 8).div_ceil(4) * 4;
    let start = head + if compression == 3 && head == 40 { 12 } else { 0 };
    let pixels = dib.get(start..start + row * h)?;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        // Une hauteur positive veut dire « de bas en haut ».
        let line = &pixels[row * if height > 0 { h - 1 - y } else { y }..];
        for x in 0..w {
            let p = &line[x * bits / 8..];
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    let file = std::fs::File::create(to).ok()?;
    let mut encoder = png::Encoder::new(file, w as u32, h as u32);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().ok()?.write_image_data(&rgb).ok()
}

fn new_file() -> PathBuf {
    let folder = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("photos"))).unwrap_or_default();
    let _ = std::fs::create_dir_all(&folder);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    folder.join(format!("collee-{ms}.png"))
}

unsafe fn bytes(format: u32) -> Option<Vec<u8>> {
    let handle = HGLOBAL(GetClipboardData(format).ok()?.0);
    let at = GlobalLock(handle) as *const u8;
    if at.is_null() {
        return None;
    }
    let data = std::slice::from_raw_parts(at, GlobalSize(handle)).to_vec();
    let _ = GlobalUnlock(handle);
    Some(data)
}

/// Les photos du presse-papiers : des fichiers copiés, ou une image copiée.
pub unsafe fn from_clipboard() -> Vec<PathBuf> {
    let mut found = Vec::new();
    if OpenClipboard(None).is_err() {
        return found;
    }
    // 15 : des fichiers copiés dans l'explorateur
    if let Ok(files) = GetClipboardData(15) {
        let drop = HDROP(files.0);
        for i in 0..DragQueryFileW(drop, u32::MAX, None) {
            let mut name = [0u16; 1024];
            let n = DragQueryFileW(drop, i, Some(&mut name));
            let path = PathBuf::from(String::from_utf16_lossy(&name[..n as usize]));
            if is_photo(&path) {
                found.push(path);
            }
        }
    }
    if found.is_empty() {
        let file = new_file();
        if let Some(data) = bytes(RegisterClipboardFormatW(w!("PNG"))) {
            if std::fs::write(&file, data).is_ok() {
                found.push(file);
            }
        } else if bytes(8).and_then(|dib| dib_to_png(&dib, &file)).is_some() {
            // 8 : une capture d'écran
            found.push(file);
        }
    }
    let _ = CloseClipboard();
    found
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn base_64() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn capture_en_png() {
        // 2 x 1 points en 32 bits : un rouge, un bleu
        let mut dib = vec![0u8; 40];
        dib[0] = 40;
        dib[4] = 2;
        dib[8] = 1;
        dib[14] = 32;
        dib.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        let to = std::env::temp_dir().join("dock-verre-essai-dib.png");
        dib_to_png(&dib, &to).expect("png");
        let mut reader = png::Decoder::new(std::fs::File::open(&to).unwrap()).read_info().unwrap();
        let mut out = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut out).unwrap();
        assert_eq!(out, [255, 0, 0, 0, 0, 255]);
        let _ = std::fs::remove_file(to);
    }
}
