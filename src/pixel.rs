//! Pixel versions of the chart views, for the kitty graphics protocol. Each function
//! draws the chart into a pixmap the size of its area, and its text (counts, axis and
//! bucket labels) into a label buffer of the same cells, so labels stay in the
//! terminal's own font. A label cell hides the image under it.

use crate::color::{self, Rgb, Theme};
use crate::heatmap::Heatmap;
use crate::histogram::Histogram;
use crate::kitty::Cell;
use crate::source::Series;
use crate::view::{self, Quantile};
use ab_glyph::{Font, FontVec, PxScale, ScaleFont, VariableFont};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use std::sync::OnceLock;
use tiny_skia::{
    FillRule, GradientStop, LinearGradient, Paint, Path, PathBuilder, Pixmap, Point, SpreadMode, Stroke, StrokeDash,
    Transform,
};

/// The symbol of a label cell nothing was written to.
pub const UNSET: &str = "\u{1}";

/// Where a chart draws: pixels and label cells over the same `cols` x `rows` area.
pub struct Canvas<'a> {
    pub pix: &'a mut Pixmap,
    pub labels: &'a mut Buffer,
    pub cell: Cell,
    pub theme: &'a Theme,
}

impl Canvas<'_> {
    fn cols(&self) -> u16 {
        self.labels.area.width
    }
    fn rows(&self) -> u16 {
        self.labels.area.height
    }
    fn cw(&self) -> f32 {
        self.cell.w as f32
    }
    fn ch(&self) -> f32 {
        self.cell.h as f32
    }
    /// Line widths and marks scale with the cell, 1.0 at a 16 px cell.
    fn s(&self) -> f32 {
        self.ch() / 16.0
    }
    fn dim(&self) -> Style {
        Style::default().fg(self.theme.dim.to_color())
    }

    fn fill(&mut self, path: &Path, paint: &Paint) {
        self.pix.fill_path(path, paint, FillRule::Winding, Transform::identity(), None);
    }

    fn stroke(&mut self, path: &Path, paint: &Paint, width: f32, dash: Option<(f32, f32)>) {
        let stroke = Stroke {
            width,
            line_join: tiny_skia::LineJoin::Round,
            line_cap: tiny_skia::LineCap::Round,
            dash: dash.and_then(|(on, off)| StrokeDash::new(vec![on, off], 0.0)),
            ..Stroke::default()
        };
        self.pix.stroke_path(path, paint, &stroke, Transform::identity(), None);
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, c: Rgb, alpha: u8) {
        if let Some(r) = tiny_skia::Rect::from_xywh(x, y, w, h) {
            self.pix.fill_rect(r, &solid(c, alpha), Transform::identity(), None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, c: Rgb, alpha: u8, width: f32, dash: Option<(f32, f32)>) {
        let mut pb = PathBuilder::new();
        pb.move_to(x0, y0);
        pb.line_to(x1, y1);
        if let Some(p) = pb.finish() {
            self.stroke(&p, &solid(c, alpha), width, dash);
        }
    }

    /// Text in label cells, clipped to the area.
    fn label(&mut self, x: u16, y: u16, text: &str, style: Style) {
        if y < self.rows() && x < self.cols() {
            let room = usize::from(self.cols() - x);
            let text: String = text.chars().take(room).collect();
            self.labels.set_string(x, y, text, style);
        }
    }

    fn too_small(&mut self) {
        let dim = self.dim();
        self.label(0, 0, "too small to draw", dim);
    }
}

fn rgba(c: Rgb, alpha: u8) -> tiny_skia::Color {
    tiny_skia::Color::from_rgba8(c.0, c.1, c.2, alpha)
}

fn solid(c: Rgb, alpha: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color(rgba(c, alpha));
    p.anti_alias = true;
    p
}

/// A vertical gradient from `top` at `y0` to `bottom` at `y1`.
fn vertical(y0: f32, top: tiny_skia::Color, y1: f32, bottom: tiny_skia::Color) -> Paint<'static> {
    let mut p = Paint { anti_alias: true, ..Paint::default() };
    p.shader = LinearGradient::new(
        Point::from_xy(0.0, y0),
        Point::from_xy(0.0, y1),
        vec![GradientStop::new(0.0, top), GradientStop::new(1.0, bottom)],
        SpreadMode::Pad,
        Transform::identity(),
    )
    .unwrap_or(tiny_skia::Shader::SolidColor(bottom));
    p
}

/// A rectangle with its top corners rounded by `r`.
fn top_rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h).max(0.0);
    let k = r * 0.4477;
    let mut pb = PathBuilder::new();
    pb.move_to(x, y + h);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + k, x + k, y, x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    pb.line_to(x + w, y + h);
    pb.close();
    pb.finish()
}

/// Text centred on column `centre`, unless it would run past the area or into the
/// label ending at `*last_end` on the same row. Updates `*last_end`.
fn centred_label(c: &mut Canvas, centre: f32, y: u16, text: &str, style: Style, last_end: &mut i32) {
    let len = text.chars().count() as i32;
    let x = (centre - len as f32 / 2.0).round() as i32;
    if x < 0 || x + len > i32::from(c.cols()) || x <= *last_end {
        return;
    }
    c.label(x as u16, y, text, style);
    *last_end = x + len;
}

/// Bars with sub-pixel heights and a gradient that brightens toward the top of the plot.
/// Rows: counts above the bars, bars, quantile markers, bucket labels.
pub fn histogram(c: &mut Canvas, hist: &Histogram, unit: Option<&str>, quantiles: &[Quantile]) {
    let n = hist.buckets.len();
    let (cols, rows) = (c.cols(), c.rows());
    if n == 0 || rows < 5 || usize::from(cols) < n {
        return c.too_small();
    }
    let (cw, ch, s) = (c.cw(), c.ch(), c.s());
    let theme = c.theme;
    let width = f32::from(cols) * cw;
    let slot = width / n as f32;
    let gap = if slot >= 8.0 { (slot * 0.18).clamp(2.0, 3.0 * cw) } else { 1.0 };
    let bar_w = slot - gap;
    let plot_top = ch;
    let plot_bot = f32::from(rows - 2) * ch;
    let plot_h = plot_bot - plot_top;
    let max = hist.buckets.iter().map(|b| b.count).fold(0.0, f64::max);
    let mut last_end = vec![-1; usize::from(rows)];

    for (i, b) in hist.buckets.iter().enumerate() {
        let base = color::latency(if n > 1 { i as f64 / (n - 1) as f64 } else { 0.0 });
        let x = i as f32 * slot + gap / 2.0;
        let h = if max > 0.0 && b.count > 0.0 { (b.count / max) as f32 * plot_h } else { 0.0 }.max(if b.count > 0.0 { 1.0 } else { 0.0 });
        if h > 0.0
            && let Some(path) = top_rounded(x, plot_bot - h, bar_w, h, (bar_w * 0.15).min(4.0 * s))
        {
            // Same shading as the text bars: 55% at the base, full color at the top of the plot.
            let paint = vertical(plot_top, rgba(theme.fade(base, 1.0), 255), plot_bot, rgba(theme.fade(base, 0.55), 255));
            c.fill(&path, &paint);
        }
        let centre = (i as f32 + 0.5) * slot / cw;
        let count_row = (((plot_bot - h) / ch).floor() as i32 - 1).max(0) as u16;
        let count_style = Style::default().fg(theme.text(base).to_color());
        centred_label(c, centre, count_row, &view::compact(b.count), count_style, &mut last_end[usize::from(count_row)]);
        let label_row = rows - 1;
        let dim = c.dim();
        centred_label(c, centre, label_row, &view::fmt_bound(b.upper, unit), dim, &mut last_end[usize::from(label_row)]);
    }

    c.line(0.0, plot_bot + 0.5, width, plot_bot + 0.5, theme.border, 255, 1.0, None);

    let (marker_top, marker_bot) = (plot_bot + 2.0 * s, plot_bot + ch - 2.0 * s);
    for q in quantiles {
        let pos = hist.position(q.value);
        let i = pos.floor().min(n as f64 - 1.0);
        let x = (i as f32 * slot + gap / 2.0 + (pos - i) as f32 * bar_w).clamp(1.0, width - 1.0);
        let half = (marker_bot - marker_top) * 0.6;
        let mut pb = PathBuilder::new();
        pb.move_to(x, marker_top);
        pb.line_to(x + half, marker_bot);
        pb.line_to(x - half, marker_bot);
        pb.close();
        if let Some(p) = pb.finish() {
            c.fill(&p, &solid(q.color, 255));
        }
    }
}

/// Buckets top to bottom (slowest at top), time left to right, one pixel rect per sample.
pub fn heatmap(c: &mut Canvas, hm: &Heatmap, unit: Option<&str>) {
    let (nb, nt) = (hm.bounds.len(), hm.times.len());
    let labels: Vec<String> = hm.bounds.iter().map(|b| view::fmt_bound(*b, unit)).collect();
    let axis_w = labels.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16 + 1;
    let (cols, rows) = (c.cols(), c.rows());
    if nb == 0 || nt == 0 || rows < 3 || cols <= axis_w + 4 {
        return c.too_small();
    }
    let theme = c.theme;
    let (cw, ch) = (c.cell.w as usize, c.cell.h as usize);
    let x0 = usize::from(axis_w) * cw;
    let pw = usize::from(cols - axis_w) * cw;
    let ph = usize::from(rows - 1) * ch;
    let max = hm.max();
    let color = |t: usize, b: usize| -> Rgb {
        let v = hm.counts[t][b];
        // sqrt keeps the sparse tail visible next to the busy middle buckets.
        if v <= 0.0 || max <= 0.0 { theme.empty } else { theme.heat(0.15 + 0.85 * (v / max).sqrt()) }
    };
    let col_t: Vec<usize> = (0..pw).map(|x| (x * nt / pw).min(nt - 1)).collect();
    let row_b: Vec<usize> = (0..ph).map(|y| nb - 1 - (y * nb / ph).min(nb - 1)).collect();
    let stride = c.pix.width() as usize * 4;
    let data = c.pix.data_mut();
    for (y, &b) in row_b.iter().enumerate() {
        let line = &mut data[y * stride..(y + 1) * stride];
        let mut last = (usize::MAX, Rgb(0, 0, 0));
        for (x, &t) in col_t.iter().enumerate() {
            if last.0 != t {
                last = (t, color(t, b));
            }
            let i = (x0 + x) * 4;
            line[i..i + 4].copy_from_slice(&[last.1.0, last.1.1, last.1.2, 255]);
        }
    }

    // Y labels at each bucket's centre row, skipping ones that would collide.
    let dim = c.dim();
    let mut last_row = None;
    for b in (0..nb).rev() {
        let centre_px = ((nb - 1 - b) as f32 + 0.5) * ph as f32 / nb as f32;
        let row = (centre_px / ch as f32) as u16;
        if last_row.is_some_and(|r| row <= r) {
            continue;
        }
        let l = &labels[b];
        c.label(axis_w - 1 - l.chars().count() as u16, row, l, dim);
        last_row = Some(row);
    }
    view::time_axis(c.labels, axis_w, cols - axis_w, rows - 1, &hm.times, dim);
}

/// Anti-aliased lines over a soft area fill, with grid lines at the labelled values.
pub fn timeseries(c: &mut Canvas, series: &[Series], data: &[Vec<(f64, f64)>], unit: Option<&str>) {
    let (cols, rows) = (c.cols(), c.rows());
    let points = || data.iter().flatten();
    let (t0, t1) = points().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
    let y_max = points().map(|p| p.1).fold(0.0, f64::max) * 1.1;
    let y_max = if y_max > 0.0 { y_max } else { 1.0 };
    if rows < 5 || cols < 20 || t0 > t1 {
        return c.too_small();
    }
    let theme = c.theme;
    let (cw, ch, s) = (c.cw(), c.ch(), c.s());
    let dim = c.dim();

    // Value v sits at y(v); 0 and y_max land on the centres of the bottom and top plot rows.
    let (top_row, bot_row) = (1u16, rows - 2);
    let mid_row = (top_row + bot_row) / 2;
    let y_top = (f32::from(top_row) + 0.5) * ch;
    let y_bot = (f32::from(bot_row) + 0.5) * ch;
    let y = |v: f64| y_bot - (v / y_max) as f32 * (y_bot - y_top);
    let mid_value = f64::from((y_bot - (f32::from(mid_row) + 0.5) * ch) / (y_bot - y_top)) * y_max;
    let ticks = [(top_row, y_max), (mid_row, mid_value), (bot_row, 0.0)];
    let tick_labels: Vec<String> = ticks.iter().map(|(_, v)| view::fmt_value(*v, unit)).collect();
    let axis_w = tick_labels.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16 + 1;
    let x0 = f32::from(axis_w) * cw;
    let x1 = f32::from(cols) * cw - cw / 2.0;
    let span = (t1 - t0).max(1.0);
    let x = |t: f64| x0 + ((t - t0) / span) as f32 * (x1 - x0);

    for ((row, v), l) in ticks.iter().zip(&tick_labels) {
        c.line(x0, y(*v).round() + 0.5, x1, y(*v).round() + 0.5, theme.border, 160, 1.0, None);
        c.label(axis_w - 1 - l.chars().count() as u16, *row, l, dim);
    }

    for (i, pts) in data.iter().enumerate() {
        let color = theme.series[i % theme.series.len()];
        match pts.as_slice() {
            [] => {}
            [p] => {
                if let Some(dot) = PathBuilder::from_circle(x(p.0), y(p.1), 2.5 * s) {
                    c.fill(&dot, &solid(color, 255));
                }
            }
            _ => {
                let mut line = PathBuilder::new();
                line.move_to(x(pts[0].0), y(pts[0].1));
                for p in &pts[1..] {
                    line.line_to(x(p.0), y(p.1));
                }
                let mut area = line.clone();
                area.line_to(x(pts[pts.len() - 1].0), y_bot);
                area.line_to(x(pts[0].0), y_bot);
                area.close();
                if let Some(a) = area.finish() {
                    let fill = vertical(y_top, rgba(color, 70), y_bot, rgba(color, 4));
                    c.fill(&a, &fill);
                }
                if let Some(l) = line.finish() {
                    c.stroke(&l, &solid(color, 255), 1.6 * s, None);
                }
            }
        }
    }

    // Legend on the top row, while it fits.
    let mut lx = axis_w;
    for (i, ser) in series.iter().enumerate() {
        let color = theme.series[i % theme.series.len()].to_color();
        let need = ser.name.chars().count() as u16 + 4;
        if lx + need > cols {
            break;
        }
        c.label(lx, 0, "━ ", Style::default().fg(color));
        c.label(lx + 2, 0, &ser.name, dim);
        lx += need;
    }
    view::time_axis(c.labels, axis_w, cols - axis_w, rows - 1, &[t0 as i64, t1 as i64], dim);
}

/// The value in large type, the unit smaller beside it, the caption under it and a
/// filled sparkline along the bottom.
pub fn stat(c: &mut Canvas, series: &Series, unit: Option<&str>) {
    let Some(v) = series.last() else {
        let dim = c.dim();
        return c.label(0, 0, "no data", dim);
    };
    let (cols, rows) = (c.cols(), c.rows());
    let theme = c.theme;
    let color = theme.series[0];
    let (ch, s) = (c.ch(), c.s());
    let width = f32::from(cols) * c.cw();
    let text = view::fmt_value(v, unit);
    let split = text.find(|ch: char| !(ch.is_ascii_digit() || ch == '.' || ch == '-')).unwrap_or(text.len());
    let (num, suffix) = text.split_at(split);
    let caption = series.labels.get("caption");

    let spark_h = if rows >= 8 { (rows / 3).max(2) } else { 0 };
    let caption_rows = if caption.is_some() { 2 } else { 0 };
    let band_rows = rows.saturating_sub(spark_h + caption_rows).max(1);
    let band_h = f32::from(band_rows) * ch;

    let drew = match font() {
        Some(font) => {
            // Large digits at up to 70% of the band, shrunk to fit 90% of the width.
            let mut size = (band_h * 0.7).min(ch * 6.0);
            let measure = |size: f32| text_width(font, num, size) + text_width(font, suffix, size * 0.45) + 0.12 * size;
            if measure(size) > width * 0.9 {
                size *= width * 0.9 / measure(size);
            }
            // Centre the digits' own height (the outline of '0'), not the font's line box.
            let digit = font.glyph_id('0').with_scale_and_position(PxScale::from(size), ab_glyph::point(0.0, 0.0));
            let cap = font.outline_glyph(digit).map_or(size * 0.7, |o| -o.px_bounds().min.y);
            let baseline = ((band_h + cap) / 2.0).round();
            let mut x = ((width - measure(size)) / 2.0).round();
            let top = baseline - cap;
            x = draw_text(c.pix, font, num, size, x, baseline, (top, baseline), (theme.fade(color, 1.0), theme.fade(color, 0.75)));
            draw_text(c.pix, font, suffix, size * 0.45, x + 0.12 * size, baseline, (top, baseline), (color, color));
            true
        }
        None => block_digits(c, num, band_h, color),
    };
    if !drew {
        let style = Style::default().fg(color.to_color()).add_modifier(Modifier::BOLD);
        let mut last = -1;
        centred_label(c, f32::from(cols) / 2.0, band_rows / 2, &text, style, &mut last);
    }
    if let Some(caption) = caption {
        let dim = c.dim();
        let mut last = -1;
        centred_label(c, f32::from(cols) / 2.0, band_rows, caption, dim, &mut last);
    }
    if spark_h >= 2 {
        let values: Vec<f64> = series.points.iter().map(|p| p.1).collect();
        let fixed = (unit == Some("percent")).then_some((0.0, 100.0));
        let top = f32::from(rows - spark_h) * ch;
        sparkline(c, top, f32::from(rows) * ch, &values, fixed, color, s);
    }
}

/// Today's 3x5 block digits drawn as pixel squares, for systems without a usable font.
fn block_digits(c: &mut Canvas, num: &str, band_h: f32, color: Rgb) -> bool {
    let width = f32::from(c.cols()) * c.cw();
    let units: f32 = num.chars().map(|ch| if ch == '.' { 2.0 } else { 4.0 }).sum();
    let u = (band_h * 0.7 / 5.0).min(width * 0.9 / units).floor();
    if u < 2.0 {
        return false;
    }
    let mut x = ((width - units * u) / 2.0).round();
    let y0 = ((band_h - 5.0 * u) / 2.0).round();
    for ch in num.chars() {
        let glyph = view::big_glyph(ch);
        for (dy, line) in glyph.iter().enumerate() {
            for (dx, px) in line.chars().enumerate() {
                if px != ' ' {
                    let shade = c.theme.fade(color, 1.0 - 0.1 * dy as f64);
                    c.rect(x + dx as f32 * u, y0 + dy as f32 * u, u - 1.0, u - 1.0, shade, 255);
                }
            }
        }
        x += (glyph[0].chars().count() as f32 + 1.0) * u;
    }
    true
}

/// Filled area under a line between `top` and `bottom` pixels; `bounds` pins the scale.
fn sparkline(c: &mut Canvas, top: f32, bottom: f32, values: &[f64], bounds: Option<(f64, f64)>, base: Rgb, s: f32) {
    if values.is_empty() {
        return;
    }
    let (lo, hi) = bounds
        .unwrap_or_else(|| values.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v))));
    let range = (hi - lo).max(f64::EPSILON);
    let width = f32::from(c.cols()) * c.cw();
    let inner_top = top + 2.0 * s;
    // Keep a sliver at the minimum so the line never disappears.
    let y = |v: f64| bottom - (0.1 + 0.9 * ((v - lo) / range).clamp(0.0, 1.0)) as f32 * (bottom - inner_top);
    let x = |i: usize| if values.len() > 1 { i as f32 * width / (values.len() - 1) as f32 } else { width / 2.0 };
    let mut line = PathBuilder::new();
    if values.len() == 1 {
        line.move_to(0.0, y(values[0]));
        line.line_to(width, y(values[0]));
    } else {
        line.move_to(x(0), y(values[0]));
        for (i, v) in values.iter().enumerate().skip(1) {
            line.line_to(x(i), y(*v));
        }
    }
    let mut area = line.clone();
    area.line_to(width, bottom);
    area.line_to(0.0, bottom);
    area.close();
    let theme = c.theme;
    if let Some(a) = area.finish() {
        let fill = vertical(inner_top, rgba(theme.fade(base, 0.75), 255), bottom, rgba(theme.fade(base, 0.25), 255));
        c.fill(&a, &fill);
    }
    if let Some(l) = line.finish() {
        c.stroke(&l, &solid(base, 255), 1.5 * s, None);
    }
}

// ---- text ------------------------------------------------------------------------------

const FONTS: [&str; 5] = [
    "/System/Library/Fonts/SFNS.ttf",
    "/System/Library/Fonts/Helvetica.ttc",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "/usr/share/fonts/dejavu/DejaVuSans.ttf",
];

/// The stat font: `CHARTOS_FONT`, else the first system font that loads.
fn font() -> Option<&'static FontVec> {
    static FONT: OnceLock<Option<FontVec>> = OnceLock::new();
    FONT.get_or_init(|| {
        let env = std::env::var("CHARTOS_FONT").ok();
        let mut font = env.iter().map(String::as_str).chain(FONTS).find_map(|p| {
            let bytes = std::fs::read(p).ok()?;
            FontVec::try_from_vec_and_index(bytes, 0).ok()
        })?;
        // SF Pro is variable; a semibold weight reads better at display sizes.
        font.set_variation(b"wght", 600.0);
        Some(font)
    })
    .as_ref()
}

fn text_width(font: &FontVec, s: &str, size: f32) -> f32 {
    let sf = font.as_scaled(PxScale::from(size));
    let mut prev = None;
    let mut w = 0.0;
    for ch in s.chars() {
        let g = font.glyph_id(ch);
        if let Some(p) = prev {
            w += sf.kern(p, g);
        }
        w += sf.h_advance(g);
        prev = Some(g);
    }
    w
}

/// Draws `s` from `x` on `baseline` with a vertical color ramp over `band` (top color,
/// bottom color) and returns the x after the last glyph.
#[allow(clippy::too_many_arguments)]
fn draw_text(pix: &mut Pixmap, font: &FontVec, s: &str, size: f32, x: f32, baseline: f32, band: (f32, f32), ramp: (Rgb, Rgb)) -> f32 {
    let scale = PxScale::from(size);
    let sf = font.as_scaled(scale);
    let (pw, ph) = (pix.width() as i32, pix.height() as i32);
    let data = pix.data_mut();
    let mut pen = x;
    let mut prev = None;
    for ch in s.chars() {
        let g = font.glyph_id(ch);
        if let Some(p) = prev {
            pen += sf.kern(p, g);
        }
        let glyph = g.with_scale_and_position(scale, ab_glyph::point(pen, baseline));
        if let Some(outline) = font.outline_glyph(glyph) {
            let b = outline.px_bounds();
            outline.draw(|gx, gy, cov| {
                let (px, py) = (b.min.x as i32 + gx as i32, b.min.y as i32 + gy as i32);
                if px < 0 || py < 0 || px >= pw || py >= ph {
                    return;
                }
                let t = ((py as f32 - band.0) / (band.1 - band.0).max(1.0)) as f64;
                let c = ramp.0.lerp(ramp.1, t);
                let a = (cov.clamp(0.0, 1.0) * 255.0) as u32;
                let i = ((py * pw + px) * 4) as usize;
                // Source-over in premultiplied alpha.
                let over = |src: u8, dst: u8| ((u32::from(src) * a + u32::from(dst) * (255 - a)) / 255) as u8;
                data[i] = over(c.0, data[i]);
                data[i + 1] = over(c.1, data[i + 1]);
                data[i + 2] = over(c.2, data[i + 2]);
                data[i + 3] = (a + u32::from(data[i + 3]) * (255 - a) / 255) as u8;
            });
        }
        pen += sf.h_advance(g);
        prev = Some(g);
    }
    pen
}

/// A label buffer for `cols` x `rows` cells, every cell unset.
pub fn label_buffer(cols: u16, rows: u16) -> Buffer {
    let mut cell = ratatui::buffer::Cell::default();
    cell.set_symbol(UNSET);
    Buffer::filled(Rect::new(0, 0, cols, rows), cell)
}

/// Copies the set label cells onto `area` of `buf`.
pub fn overlay(labels: &Buffer, buf: &mut Buffer, area: Rect) {
    for y in 0..labels.area.height.min(area.height) {
        for x in 0..labels.area.width.min(area.width) {
            let cell = &labels[(x, y)];
            if cell.symbol() != UNSET {
                buf[(area.x + x, area.y + y)] = cell.clone();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::histogram::Bucket;

    fn canvas_parts(cols: u16, rows: u16, cell: Cell) -> (Pixmap, Buffer) {
        (Pixmap::new(u32::from(cols) * cell.w, u32::from(rows) * cell.h).unwrap(), label_buffer(cols, rows))
    }

    fn alpha(pix: &Pixmap, x: u32, y: u32) -> u8 {
        pix.pixel(x, y).unwrap().alpha()
    }

    #[test]
    fn tallest_bar_reaches_top_of_plot() {
        let cell = Cell { w: 8, h: 16 };
        let hist = Histogram { buckets: vec![Bucket { upper: 0.1, count: 10.0 }, Bucket { upper: 1.0, count: 5.0 }] };
        let (mut pix, mut labels) = canvas_parts(20, 8, cell);
        let mut c = Canvas { pix: &mut pix, labels: &mut labels, cell, theme: &color::DARK };
        histogram(&mut c, &hist, Some("s"), &[]);
        // Plot spans rows 1..6 (pixels 16..96). Bar 0 is full height, bar 1 half.
        let (x0, x1) = (40, 120);
        assert_eq!(alpha(&pix, x0, 20), 255, "tall bar near the plot top");
        assert_eq!(alpha(&pix, x1, 20), 0, "short bar stays below");
        assert_eq!(alpha(&pix, x1, 90), 255);
        assert_eq!(labels[(10, 0)].symbol(), UNSET, "count label row of a full bar is row 0");
        let row: String = (0..20).map(|x| labels[(x, 7)].symbol().replace(UNSET, " ")).collect();
        assert!(row.contains("100ms") && row.contains("1s"), "{row}");
    }

    #[test]
    fn heatmap_busy_cell_is_hottest() {
        let cell = Cell { w: 4, h: 8 };
        let hm = Heatmap { bounds: vec![0.1, 1.0], times: vec![0, 60_000], counts: vec![vec![0.0, 4.0], vec![0.0, 4.0]] };
        let (mut pix, mut labels) = canvas_parts(20, 3, cell);
        let mut c = Canvas { pix: &mut pix, labels: &mut labels, cell, theme: &color::DARK };
        heatmap(&mut c, &hm, Some("s"));
        let hot = color::DARK.heat(1.0);
        let top = pix.pixel(60, 2).unwrap();
        assert_eq!((top.red(), top.green(), top.blue()), (hot.0, hot.1, hot.2), "1s bucket on top");
        let bottom = pix.pixel(60, 14).unwrap();
        let empty = color::DARK.empty;
        assert_eq!((bottom.red(), bottom.green(), bottom.blue()), (empty.0, empty.1, empty.2));
    }

    #[test]
    fn overlay_copies_only_set_cells() {
        let mut labels = label_buffer(4, 1);
        labels.set_string(1, 0, "ab", Style::default());
        let mut buf = Buffer::empty(Rect::new(0, 0, 6, 2));
        buf.set_string(0, 1, "zzzzzz", Style::default());
        overlay(&labels, &mut buf, Rect::new(2, 1, 4, 1));
        let row: String = (0..6).map(|x| buf[(x, 1)].symbol().to_string()).collect();
        assert_eq!(row, "zzzabz");
    }
}

#[cfg(test)]
mod heatmap_cover {
    use super::*;

    #[test]
    fn heatmap_fills_every_pixel_row() {
        let cell = Cell { w: 14, h: 32 };
        let bounds: Vec<f64> = (1..=15).map(f64::from).collect();
        let hm = Heatmap { bounds: bounds.clone(), times: vec![0, 1, 2], counts: vec![vec![1.0; 15]; 3] };
        let (cols, rows) = (91u16, 16u16);
        let mut pix = Pixmap::new(u32::from(cols) * cell.w, u32::from(rows) * cell.h).unwrap();
        let mut labels = label_buffer(cols, rows);
        let mut c = Canvas { pix: &mut pix, labels: &mut labels, cell, theme: &color::DARK };
        heatmap(&mut c, &hm, None);
        let gaps: Vec<u32> = (0..(u32::from(rows) - 1) * cell.h).filter(|y| pix.pixel(600, *y).unwrap().alpha() != 255).collect();
        assert!(gaps.is_empty(), "{gaps:?}");
    }
}
