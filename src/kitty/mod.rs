//! The kitty graphics protocol: capability probing, uploads and Unicode placeholders.
//!
//! Images are shown through kitty Unicode placeholders: an image is sent once with a
//! virtual placement, then drawn by writing U+10EEEE cells (row and column in combining
//! diacritics, image id in the 24-bit foreground color) into the ratatui buffer. The
//! terminal treats those cells as text, so ratatui's own diffing decides what is redrawn
//! and an unchanged chart costs no image bytes. Ported from terminal-files.

mod diacritics;
pub mod tiles;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use diacritics::DIACRITICS;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use std::io::{self, IsTerminal, Write};
use std::time::{Duration, Instant};

/// Cell size in pixels, from the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub w: u32,
    pub h: u32,
}

/// Asks the terminal whether it speaks the kitty graphics protocol and how big a cell is.
/// `None` when it does not answer, or stdout is not a terminal. The reply is read from
/// `/dev/tty`, so it works while stdin carries data (`--source json -`). Puts the
/// terminal in raw mode for the query and restores it.
pub fn probe() -> Option<Cell> {
    use ratatui::crossterm::terminal;
    if !io::stdout().is_terminal() {
        return None;
    }
    let tty = std::fs::File::open("/dev/tty").ok()?;
    let was_raw = terminal::is_raw_mode_enabled().unwrap_or(false);
    if !was_raw {
        terminal::enable_raw_mode().ok()?;
    }
    // A 1x1 query image, the cell size report, then primary device attributes. Every
    // terminal answers DA1, so its reply marks the end of whatever else came back.
    let query = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[16t\x1b[c";
    let mut out = io::stdout();
    let reply = match out.write_all(query.as_bytes()).and_then(|_| out.flush()) {
        Ok(()) => read_until_da1(&tty, Duration::from_millis(600)),
        Err(_) => String::new(),
    };
    if !was_raw {
        let _ = terminal::disable_raw_mode();
    }
    if !reply.contains("_Gi=31;OK") {
        return None;
    }
    let (mut w, mut h) = parse_cell_size(&reply).map(|(h, w)| (w, h)).unwrap_or((0, 0));
    if (w == 0 || h == 0)
        && let Ok(ws) = terminal::window_size()
        && ws.columns > 0
        && ws.rows > 0
    {
        w = u32::from(ws.width / ws.columns);
        h = u32::from(ws.height / ws.rows);
    }
    if let Some(c) = cell_size_override() {
        return Some(c);
    }
    if w == 0 || h == 0 {
        (w, h) = (8, 16);
    }
    Some(Cell { w, h })
}

/// The cell size right now, from the window size in pixels. A terminal answers the probe
/// before a new pane has its real size (Rex reports 8x16 then), so this is read again
/// every frame. `None` when the terminal reports no pixel size.
pub fn cell_now() -> Option<Cell> {
    if let Some(c) = cell_size_override() {
        return Some(c);
    }
    let ws = ratatui::crossterm::terminal::window_size().ok()?;
    let (w, h) = (u32::from(ws.width / ws.columns.max(1)), u32::from(ws.height / ws.rows.max(1)));
    (w > 0 && h > 0).then_some(Cell { w, h })
}

/// `CHARTOS_CELL_SIZE=WxH`, for terminals that report no cell size or a wrong one.
fn cell_size_override() -> Option<Cell> {
    let v = std::env::var("CHARTOS_CELL_SIZE").ok()?;
    let (w, h) = v.split_once('x')?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w > 0 && h > 0).then_some(Cell { w, h })
}

fn read_until_da1(tty: &std::fs::File, timeout: Duration) -> String {
    use std::os::fd::AsRawFd;
    let fd = tty.as_raw_fd();
    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd for the duration of the call.
        let ready = unsafe { libc::poll(&mut pfd, 1, left.as_millis() as libc::c_int) };
        if ready <= 0 {
            break;
        }
        let mut chunk = [0u8; 512];
        // SAFETY: reads into a stack buffer of the given length.
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n <= 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n as usize]);
        if has_da1(&buf) {
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn has_da1(buf: &[u8]) -> bool {
    let s = String::from_utf8_lossy(buf);
    s.match_indices("\x1b[?").any(|(i, _)| {
        let rest = &s[i + 3..];
        let end = rest.find(|c: char| !(c.is_ascii_digit() || c == ';'));
        end.is_some_and(|e| rest[e..].starts_with('c'))
    })
}

/// Parses `CSI 6 ; height ; width t`.
fn parse_cell_size(s: &str) -> Option<(u32, u32)> {
    let start = s.find("\x1b[6;")? + 4;
    let rest = &s[start..];
    let end = rest.find('t')?;
    let mut parts = rest[..end].split(';');
    let h = parts.next()?.parse().ok()?;
    let w = parts.next()?.parse().ok()?;
    (h > 0 && w > 0).then_some((h, w))
}

/// How image bytes travel to the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    /// Inline, zlib compressed and base64 chunked through the pty. Works over SSH.
    Direct,
    /// A temporary file the terminal reads and deletes. Local only.
    TempFile,
}

impl Transfer {
    /// Direct unless `CHARTOS_KITTY_TRANSFER=file`.
    pub fn detect() -> Transfer {
        match std::env::var("CHARTOS_KITTY_TRANSFER").as_deref() {
            Ok("file") => Transfer::TempFile,
            _ => Transfer::Direct,
        }
    }
}

/// Escapes that upload a straight-alpha RGBA image under `id` and create its virtual
/// placement of `cols` x `rows` cells. Nothing is drawn until placeholder cells use it.
pub fn upload(id: u32, rgba: &[u8], w: u32, h: u32, cols: u16, rows: u16, transfer: Transfer) -> Vec<u8> {
    let mut out = Vec::new();
    let mut sent = false;
    if transfer == Transfer::TempFile {
        let path = std::env::temp_dir()
            .join(format!("chartos-tty-graphics-protocol-{}-{id}.rgba", std::process::id()));
        if std::fs::write(&path, rgba).is_ok() {
            let payload = B64.encode(path.to_string_lossy().as_bytes());
            out.extend_from_slice(format!("\x1b_Ga=t,f=32,s={w},v={h},t=t,i={id},q=2;{payload}\x1b\\").as_bytes());
            sent = true;
        }
    }
    if !sent {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::fast());
        let compressed = z.write_all(rgba).and_then(|_| z.finish()).unwrap_or_default();
        let payload = B64.encode(compressed);
        let chunks: Vec<&[u8]> = payload.as_bytes().chunks(4096).collect();
        for (i, chunk) in chunks.iter().enumerate() {
            let more = u8::from(i + 1 < chunks.len());
            let control =
                if i == 0 { format!("a=t,f=32,s={w},v={h},o=z,i={id},q=2,m={more}") } else { format!("m={more}") };
            out.extend_from_slice(b"\x1b_G");
            out.extend_from_slice(control.as_bytes());
            out.push(b';');
            out.extend_from_slice(chunk);
            out.extend_from_slice(b"\x1b\\");
        }
    }
    out.extend_from_slice(format!("\x1b_Ga=p,U=1,i={id},c={cols},r={rows},q=2\x1b\\").as_bytes());
    out
}

/// Frees the image `id` and its placements.
pub fn delete(id: u32) -> Vec<u8> {
    format!("\x1b_Ga=d,d=I,i={id},q=2\x1b\\").into_bytes()
}

/// The text of one placeholder cell at `row`, `col` of an image.
pub fn placeholder(row: u16, col: u16) -> String {
    let mut s = String::with_capacity(12);
    s.push('\u{10EEEE}');
    s.push(DIACRITICS[row as usize]);
    s.push(DIACRITICS[col as usize]);
    s
}

/// Ids one process may use: a block of `SLOTS` ids, one per tile slot.
pub const SLOTS: u32 = 4096;

/// The first id of this process's block. Blocks are picked at random among the 4095
/// that fit in 24 bits (block 0 is skipped so no id is 0), so two chartos panes in one
/// terminal share a block only by a 1 in 4095 chance. Ids are reused per tile slot, so a
/// long live view never walks into another process's block.
pub fn id_base() -> u32 {
    use std::hash::{BuildHasher, RandomState};
    static BASE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BASE.get_or_init(|| {
        let r = RandomState::new().hash_one(std::process::id());
        let blocks = (1 << 24) / SLOTS;
        (1 + (r % u64::from(blocks - 1)) as u32) * SLOTS
    })
}

/// Image ids ride in the 24-bit foreground color.
pub fn id_color(id: u32) -> ratatui::style::Color {
    ratatui::style::Color::Rgb((id >> 16) as u8, (id >> 8) as u8, id as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cell_size_reply() {
        assert_eq!(parse_cell_size("\x1b_Gi=31;OK\x1b\\\x1b[6;34;16t\x1b[?62;22c"), Some((34, 16)));
        assert_eq!(parse_cell_size("\x1b[?1;2c"), None);
    }

    #[test]
    fn da1_detection() {
        assert!(has_da1(b"\x1b_Gi=31;OK\x1b\\\x1b[?62;22c"));
        assert!(!has_da1(b"\x1b_Gi=31;OK\x1b\\"));
    }

    #[test]
    fn placeholder_cells() {
        assert_eq!(placeholder(0, 0), "\u{10EEEE}\u{0305}\u{0305}");
        assert_eq!(placeholder(1, 2), "\u{10EEEE}\u{030D}\u{030E}");
    }

    #[test]
    fn upload_chunks_end_with_placement() {
        let rgba = vec![255u8; 64 * 64 * 4];
        let out = String::from_utf8(upload(7, &rgba, 64, 64, 8, 4, Transfer::Direct)).unwrap();
        assert!(out.starts_with("\x1b_Ga=t,f=32,s=64,v=64,o=z,i=7,q=2,m="));
        assert!(out.ends_with("\x1b_Ga=p,U=1,i=7,c=8,r=4,q=2\x1b\\"));
    }
}
