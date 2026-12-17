//! A pixmap shown as one-row kitty tiles. Only tiles whose pixels changed since the last
//! frame are uploaded, so a refresh that changes nothing sends no image bytes.

use super::{Cell, Transfer};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use tiny_skia::Pixmap;

/// Tile width in cells. Narrower tiles resend less when one spot changes (8 cells measured
/// 15 KB per histogram refresh against 22 KB at 24), but Rex drew rows with 4 px gaps once
/// a pane held about a thousand 8-cell tiles, and none at 24.
const TILE: u16 = 24;

pub struct Tiles {
    pub pix: Pixmap,
    prev: Vec<u8>,
    cols: u16,
    rows: u16,
    cell: Cell,
    /// Whether each tile slot (row major) holds an uploaded image. Slot `i` always uses
    /// image id `base + i`: a changed tile is re-sent under the same id, which replaces it.
    sent: Vec<bool>,
    base: u32,
    transfer: Transfer,
}

impl Tiles {
    pub fn new(transfer: Transfer) -> Self {
        Self {
            pix: Pixmap::new(1, 1).expect("1x1 pixmap"),
            prev: Vec::new(),
            cols: 0,
            rows: 0,
            cell: Cell { w: 0, h: 0 },
            sent: Vec::new(),
            base: super::id_base(),
            transfer,
        }
    }

    fn tiles_x(&self) -> u16 {
        self.cols.div_ceil(TILE)
    }

    /// Sizes the pixmap for `cols` x `rows` cells and clears it. A size change frees every
    /// tile; their deletes are returned.
    pub fn resize(&mut self, cols: u16, rows: u16, cell: Cell) -> Vec<u8> {
        let mut deletes = Vec::new();
        if (cols, rows, cell) != (self.cols, self.rows, self.cell) {
            deletes = self.release();
            let (w, h) = (u32::from(cols.max(1)) * cell.w, u32::from(rows.max(1)) * cell.h);
            self.pix = Pixmap::new(w, h).unwrap_or_else(|| Pixmap::new(1, 1).expect("1x1 pixmap"));
            (self.cols, self.rows, self.cell) = (cols, rows, cell);
            self.sent = vec![false; usize::from(self.tiles_x()) * usize::from(rows)];
        }
        self.pix.fill(tiny_skia::Color::TRANSPARENT);
        deletes
    }

    /// Frees every uploaded tile; the next diff uploads everything again.
    pub fn release(&mut self) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, sent) in self.sent.iter_mut().enumerate() {
            if *sent {
                out.extend(super::delete(self.base + i as u32));
                *sent = false;
            }
        }
        self.prev.clear();
        out
    }

    /// Uploads for the tiles that changed since the last diff, and how many there are.
    pub fn diff(&mut self) -> (Vec<u8>, usize) {
        let (mut uploads, mut count) = (Vec::new(), 0);
        let (cw, ch) = (self.cell.w as usize, self.cell.h as usize);
        let stride = self.pix.width() as usize * 4;
        let data = self.pix.data();
        let have_prev = self.prev.len() == data.len();
        let tx = self.tiles_x();
        for row in 0..self.rows {
            for t in 0..tx {
                let c0 = t * TILE;
                let c1 = (c0 + TILE).min(self.cols);
                let (b0, b1) = (usize::from(c0) * cw * 4, usize::from(c1) * cw * 4);
                let lines = usize::from(row) * ch..(usize::from(row) + 1) * ch;
                let idx = usize::from(row * tx + t);
                let changed = !have_prev
                    || !self.sent[idx]
                    || lines.clone().any(|y| data[y * stride + b0..y * stride + b1] != self.prev[y * stride + b0..y * stride + b1]);
                if !changed {
                    continue;
                }
                let mut bytes = Vec::with_capacity((b1 - b0) * ch);
                for y in lines {
                    bytes.extend_from_slice(&data[y * stride + b0..y * stride + b1]);
                }
                demultiply(&mut bytes);
                if idx as u32 >= super::SLOTS {
                    continue; // more tiles than ids: the rest of a huge area stays empty
                }
                let id = self.base + idx as u32;
                let w = u32::from(c1 - c0) * self.cell.w;
                uploads.extend(super::upload(id, &bytes, w, self.cell.h, c1 - c0, 1, self.transfer));
                count += 1;
                self.sent[idx] = true;
            }
        }
        self.prev.clear();
        self.prev.extend_from_slice(data);
        (uploads, count)
    }

    /// Writes the placeholder cells of every tile into `area` of `buf`.
    pub fn place(&self, buf: &mut Buffer, area: Rect) {
        let tx = self.tiles_x();
        for row in 0..self.rows.min(area.height) {
            for col in 0..self.cols.min(area.width) {
                let idx = usize::from(row * tx + col / TILE);
                if !self.sent[idx] {
                    continue;
                }
                let id = self.base + idx as u32;
                let cell = &mut buf[(area.x + col, area.y + row)];
                cell.reset();
                cell.set_symbol(&super::placeholder(0, col % TILE));
                cell.set_fg(super::id_color(id));
            }
        }
    }
}

/// tiny-skia keeps premultiplied alpha; kitty's `f=32` wants straight alpha.
fn demultiply(rgba: &mut [u8]) {
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(px[3]);
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_tiles_upload() {
        let cell = Cell { w: 2, h: 2 };
        let mut t = Tiles::new(Transfer::Direct);
        t.resize(30, 2, cell);
        let (_, n) = t.diff();
        assert_eq!(n, usize::from(30u16.div_ceil(TILE)) * 2);
        t.resize(30, 2, cell);
        assert_eq!(t.diff().1, 0, "unchanged frame uploads nothing");
        t.resize(30, 2, cell);
        t.pix.fill_rect(tiny_skia::Rect::from_xywh(0.0, 2.0, 1.0, 1.0).unwrap(), &tiny_skia::Paint::default(), tiny_skia::Transform::identity(), None);
        let (uploads, n) = t.diff();
        assert_eq!(n, 1, "one pixel in row 1, tile 0");
        let id = t.base + u32::from(30u16.div_ceil(TILE));
        assert!(String::from_utf8(uploads).unwrap().contains(&format!("i={id},")), "re-sent under its slot id");
    }

    #[test]
    fn placeholders_cover_area() {
        let cell = Cell { w: 2, h: 2 };
        let mut t = Tiles::new(Transfer::Direct);
        t.resize(30, 1, cell);
        t.diff();
        let area = Rect::new(1, 1, 30, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 32, 3));
        t.place(&mut buf, area);
        assert_eq!(buf[(1, 1)].symbol(), super::super::placeholder(0, 0));
        let second = 1 + TILE;
        assert_eq!(buf[(second, 1)].symbol(), super::super::placeholder(0, 0), "second tile restarts at column 0");
        assert_eq!(buf[(second + 1, 1)].symbol(), super::super::placeholder(0, 1));
        assert_eq!(buf[(0, 1)].symbol(), " ");
    }

    #[test]
    fn demultiplies() {
        let mut px = [64, 32, 0, 128];
        demultiply(&mut px);
        assert_eq!(px, [128, 64, 0, 128]);
    }
}
