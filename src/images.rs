//! Inline image support: dimension probing, protocol detection and escape emission.

use crate::config::ImageProtocol;
use base64::Engine;
use ratatui::layout::Rect;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol {
    Kitty,
    Iterm,
    None,
}

impl Protocol {
    pub fn is_image_capable(self) -> bool {
        !matches!(self, Protocol::None)
    }
}

/// Decide which inline-image protocol to use.
pub fn detect_protocol(cfg: ImageProtocol) -> Protocol {
    match cfg {
        ImageProtocol::None => Protocol::None,
        ImageProtocol::Kitty => Protocol::Kitty,
        ImageProtocol::Iterm => Protocol::Iterm,
        ImageProtocol::Auto => {
            let env = |k: &str| std::env::var(k).ok().unwrap_or_default();
            if !env("KITTY_WINDOW_ID").is_empty() {
                return Protocol::Kitty;
            }
            let term = env("TERM").to_ascii_lowercase();
            if term.contains("kitty") || term.contains("ghostty") {
                return Protocol::Kitty;
            }
            if !env("GHOSTTY_RESOURCES_DIR").is_empty() {
                return Protocol::Kitty;
            }
            let tp = env("TERM_PROGRAM").to_ascii_lowercase();
            if tp == "ghostty" || tp == "wezterm" {
                return Protocol::Kitty;
            }
            if tp == "iterm.app" || env("LC_TERMINAL") == "iTerm2" || tp == "iterm2" {
                return Protocol::Iterm;
            }
            Protocol::None
        }
    }
}

/// Pixel size of one terminal cell, when the terminal reports it.
pub fn cell_pixel_size() -> Option<(f32, f32)> {
    let ws = ratatui::crossterm::terminal::window_size().ok()?;
    if ws.columns == 0 || ws.rows == 0 || ws.width == 0 || ws.height == 0 {
        return None;
    }
    Some((
        ws.width as f32 / ws.columns as f32,
        ws.height as f32 / ws.rows as f32,
    ))
}

fn be16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}
fn le16(b: &[u8], i: usize) -> Option<u32> {
    Some(u16::from_le_bytes([*b.get(i)?, *b.get(i + 1)?]) as u32)
}
fn le32(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(i)?,
        *b.get(i + 1)?,
        *b.get(i + 2)?,
        *b.get(i + 3)?,
    ]))
}

/// Read image dimensions from a file header (PNG, GIF, JPEG, WebP, BMP).
pub fn probe_file(path: &Path) -> Option<(u32, u32)> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => break,
        }
    }
    buf.truncate(n);
    probe_bytes(&buf)
}

/// Parse dimensions out of raw image bytes (first bytes of the file).
pub fn probe_bytes(b: &[u8]) -> Option<(u32, u32)> {
    // PNG
    if b.len() >= 24 && b[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a] {
        if &b[12..16] == b"IHDR" {
            let w = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
            let h = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
            return Some((w, h));
        }
        return None;
    }
    // GIF
    if b.len() >= 10 && (&b[..6] == b"GIF87a" || &b[..6] == b"GIF89a") {
        return Some((le16(b, 6)?, le16(b, 8)?));
    }
    // BMP
    if b.len() >= 26 && &b[..2] == b"BM" {
        let w = le32(b, 18)? as i32;
        let h = le32(b, 22)? as i32;
        return Some((w.unsigned_abs(), h.unsigned_abs()));
    }
    // WebP
    if b.len() >= 25 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        match &b[12..16] {
            b"VP8 " => {
                if b.len() >= 30 {
                    let w = le16(b, 26)? & 0x3fff;
                    let h = le16(b, 28)? & 0x3fff;
                    return Some((w, h));
                }
            }
            b"VP8L" => {
                if b[20] == 0x2f {
                    let bits = le32(b, 21)?;
                    let w = (bits & 0x3fff) + 1;
                    let h = ((bits >> 14) & 0x3fff) + 1;
                    return Some((w, h));
                }
            }
            b"VP8X" if b.len() >= 30 => {
                let w = (b[24] as u32 | (b[25] as u32) << 8 | (b[26] as u32) << 16) + 1;
                let h = (b[27] as u32 | (b[28] as u32) << 8 | (b[29] as u32) << 16) + 1;
                return Some((w, h));
            }
            _ => {}
        }
        return None;
    }
    // JPEG
    if b.len() >= 4 && b[0] == 0xFF && b[1] == 0xD8 {
        let mut i = 2usize;
        while i + 3 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let mut marker = b[i + 1];
            while marker == 0xFF && i + 2 < b.len() {
                i += 1;
                marker = b[i + 1];
            }
            match marker {
                0xD8 | 0x01 | 0xD0..=0xD7 => {
                    i += 2;
                    continue;
                }
                0xD9 | 0xDA => break, // EOI / start of scan
                _ => {}
            }
            let len = be16(b, i + 2)? as usize;
            if len < 2 {
                break;
            }
            let is_sof = matches!(
                marker,
                0xC0 | 0xC1
                    | 0xC2
                    | 0xC3
                    | 0xC5
                    | 0xC6
                    | 0xC7
                    | 0xC9
                    | 0xCA
                    | 0xCB
                    | 0xCD
                    | 0xCE
                    | 0xCF
            );
            if is_sof {
                let h = be16(b, i + 5)?;
                let w = be16(b, i + 7)?;
                return Some((w, h));
            }
            i += 2 + len;
        }
    }
    None
}

/// A reserved image region on the terminal screen (absolute cell coordinates).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub rect: Rect,
    pub abs: PathBuf,
}

/// Writes inline images after a frame has been drawn.
pub struct ImagePainter {
    pub protocol: Protocol,
    ids: HashMap<PathBuf, u32>,
    next_id: u32,
    /// True when the previous frame emitted at least one image.
    pub emitted_any: bool,
}

impl ImagePainter {
    pub fn new(protocol: Protocol) -> Self {
        ImagePainter {
            protocol,
            ids: HashMap::new(),
            next_id: 1,
            emitted_any: false,
        }
    }

    /// True when images were placed before and the terminal needs a full clear to
    /// avoid ghost images (iTerm2 protocol cannot delete single placements).
    pub fn needs_clear_before_draw(&self) -> bool {
        self.protocol == Protocol::Iterm && self.emitted_any
    }

    pub fn forget_placed(&mut self) {
        self.emitted_any = false;
    }

    /// Forget transmitted images (after leaving/re-entering the terminal).
    pub fn reset_cache(&mut self) {
        self.ids.clear();
        self.emitted_any = false;
    }

    pub fn paint<W: Write>(&mut self, out: &mut W, placements: &[Placement]) -> io::Result<()> {
        match self.protocol {
            Protocol::None => Ok(()),
            Protocol::Kitty => {
                // Delete placements from the previous frame. Lowercase `a` removes
                // placements only; the transmitted image data stays cached by id.
                out.write_all(b"\x1b_Ga=d,d=a,q=2\x1b\\")?;
                for p in placements {
                    if p.rect.width == 0 || p.rect.height == 0 {
                        continue;
                    }
                    let id = match self.ensure_transmit(out, &p.abs) {
                        Ok(id) => id,
                        Err(_) => continue,
                    };
                    write!(out, "\x1b[{};{}H", p.rect.y + 1, p.rect.x + 1)?;
                    write!(
                        out,
                        "\x1b_Ga=p,i={id},p=1,c={},r={},C=1,q=2\x1b\\",
                        p.rect.width, p.rect.height
                    )?;
                }
                self.emitted_any = !placements.is_empty();
                Ok(())
            }
            Protocol::Iterm => {
                for p in placements {
                    if p.rect.width == 0 || p.rect.height == 0 {
                        continue;
                    }
                    let Ok(bytes) = std::fs::read(&p.abs) else {
                        continue;
                    };
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    write!(out, "\x1b[{};{}H", p.rect.y + 1, p.rect.x + 1)?;
                    write!(
                        out,
                        "\x1b]1337;File=inline=1;width={};height={};preserveAspectRatio=1;doNotMoveCursor=1:{}\x07",
                        p.rect.width, p.rect.height, b64
                    )?;
                }
                self.emitted_any = !placements.is_empty();
                Ok(())
            }
        }
    }

    fn ensure_transmit<W: Write>(&mut self, out: &mut W, path: &Path) -> io::Result<u32> {
        if let Some(id) = self.ids.get(path) {
            return Ok(*id);
        }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let bytes = std::fs::read(path)?;
        let is_png =
            bytes.len() >= 8 && bytes[..8] == [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        if is_png {
            // Chunked direct transmission, format 100 = PNG.
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
            let n = chunks.len().max(1);
            for (i, chunk) in (0..n).map(|i| (i, chunks.get(i).copied().unwrap_or(&[][..]))) {
                let more = if i + 1 < n { 1 } else { 0 };
                if i == 0 {
                    write!(out, "\x1b_Ga=t,f=100,i={id},q=2,m={more};")?;
                } else {
                    write!(out, "\x1b_Gm={more};")?;
                }
                out.write_all(chunk)?;
                out.write_all(b"\x1b\\")?;
            }
        } else {
            // Non-PNG formats: let the terminal read the file directly (format auto-detect).
            let path_str = path.to_string_lossy();
            if path_str.chars().any(|c| c.is_control() || c == ';') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "unsupported path",
                ));
            }
            write!(out, "\x1b_Ga=t,t=f,i={id},q=2;{}\x1b\\", path_str)?;
        }
        self.ids.insert(path.to_path_buf(), id);
        Ok(id)
    }

    /// Remove kitty placements and leave the terminal clean (called before leaving the TUI).
    pub fn teardown<W: Write>(&mut self, out: &mut W) -> io::Result<()> {
        if self.protocol == Protocol::Kitty {
            out.write_all(b"\x1b_Ga=d,d=A,q=2\x1b\\")?;
        }
        self.emitted_any = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_png() {
        let mut b = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        b.extend_from_slice(&[0, 0, 0, 13]);
        b.extend_from_slice(b"IHDR");
        b.extend_from_slice(&640u32.to_be_bytes());
        b.extend_from_slice(&480u32.to_be_bytes());
        b.extend_from_slice(&[0u8; 5]);
        assert_eq!(probe_bytes(&b), Some((640, 480)));
    }

    #[test]
    fn probes_gif_bmp_webp() {
        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&320u16.to_le_bytes());
        gif.extend_from_slice(&200u16.to_le_bytes());
        gif.extend_from_slice(&[0u8; 4]);
        assert_eq!(probe_bytes(&gif), Some((320, 200)));

        let mut bmp = vec![b'B', b'M'];
        bmp.resize(14, 0);
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&100i32.to_le_bytes());
        bmp.extend_from_slice(&(-50i32).to_le_bytes());
        assert_eq!(probe_bytes(&bmp), Some((100, 50)));

        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&[0; 4]);
        webp.extend_from_slice(b"WEBPVP8X");
        webp.extend_from_slice(&[0; 8]);
        webp.extend_from_slice(&[99, 0, 0]); // width-1 = 99
        webp.extend_from_slice(&[49, 0, 0]); // height-1 = 49
        assert_eq!(probe_bytes(&webp), Some((100, 50)));

        // Lossy VP8
        let mut vp8 = b"RIFF".to_vec();
        vp8.extend_from_slice(&[0; 4]);
        vp8.extend_from_slice(b"WEBPVP8 ");
        vp8.extend_from_slice(&[0; 4]);
        vp8.extend_from_slice(&[0, 0, 0, 0x9d, 0x01, 0x2a]);
        vp8.extend_from_slice(&(111u16 | (1 << 14)).to_le_bytes());
        vp8.extend_from_slice(&77u16.to_le_bytes());
        assert_eq!(probe_bytes(&vp8), Some((111, 77)));

        // Lossless VP8L
        let mut vp8l = b"RIFF".to_vec();
        vp8l.extend_from_slice(&[0; 4]);
        vp8l.extend_from_slice(b"WEBPVP8L");
        vp8l.extend_from_slice(&[0; 4]);
        vp8l.push(0x2f);
        let bits: u32 = (63) | (31 << 14);
        vp8l.extend_from_slice(&bits.to_le_bytes());
        assert_eq!(probe_bytes(&vp8l), Some((64, 32)));
    }

    #[test]
    fn probes_jpeg_sof() {
        let mut j = vec![0xFF, 0xD8];
        // APP0
        j.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00]);
        // SOF0: len 17, precision 8, height 300, width 400, ...
        j.extend_from_slice(&[0xFF, 0xC0, 0x00, 11, 8]);
        j.extend_from_slice(&300u16.to_be_bytes());
        j.extend_from_slice(&400u16.to_be_bytes());
        j.extend_from_slice(&[0u8; 8]);
        assert_eq!(probe_bytes(&j), Some((400, 300)));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(probe_bytes(b"hello world"), None);
        assert_eq!(probe_bytes(&[]), None);
    }

    #[test]
    fn kitty_painter_transmits_png_once_and_places() {
        let dir = std::env::temp_dir().join(format!("shiori-img-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Minimal PNG with valid signature + IHDR; kitty would reject invalid CRC but the
        // painter only emits bytes.
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0u8; 40]);
        let path = dir.join("x.png");
        std::fs::write(&path, &png).unwrap();

        let mut painter = ImagePainter::new(Protocol::Kitty);
        let mut out: Vec<u8> = Vec::new();
        let pl = vec![Placement {
            rect: Rect::new(4, 2, 10, 5),
            abs: path.clone(),
        }];
        painter.paint(&mut out, &pl).unwrap();
        painter.paint(&mut out, &[]).unwrap();
        let s = String::from_utf8_lossy(&out).to_string();
        // Frames delete placements only (lowercase `a`), keeping the cached image data.
        assert!(s.contains("a=d,d=a"));
        assert!(
            !s.contains("a=d,d=A"),
            "frame deletion must not drop transmitted image data"
        );
        assert!(s.contains("a=t,f=100,i=1"));
        assert!(s.contains("\x1b[3;5H")); // 1-based row 3, col 5
        assert!(s.contains("a=p,i=1,p=1,c=10,r=5"));
        // Transmitted only once across two frames.
        assert_eq!(s.matches("a=t,f=100").count(), 1);
        assert!(painter.emitted_any == false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn teardown_emits_delete_for_kitty_only() {
        let mut p = ImagePainter::new(Protocol::Kitty);
        let mut out = Vec::new();
        p.teardown(&mut out).unwrap();
        assert!(String::from_utf8_lossy(&out).contains("a=d,d=A"));
        let mut p = ImagePainter::new(Protocol::None);
        let mut out = Vec::new();
        p.teardown(&mut out).unwrap();
        assert!(out.is_empty());
    }
}
