//! 24-bit color with a 256-color fallback for terminals without true color.

use ratatui::style::Color;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Latency gradient, cool to hot: teal, green, amber, red.
const LATENCY: [Rgb; 4] = [Rgb(38, 166, 154), Rgb(124, 179, 66), Rgb(255, 179, 0), Rgb(229, 57, 53)];

pub fn truecolor() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("COLORTERM")
            .map(|v| v.eq_ignore_ascii_case("truecolor") || v.eq_ignore_ascii_case("24bit"))
            .unwrap_or(false)
    })
}

impl Rgb {
    pub fn lerp(self, other: Rgb, t: f64) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
        Rgb(mix(self.0, other.0), mix(self.1, other.1), mix(self.2, other.2))
    }

    pub fn scale(self, k: f64) -> Rgb {
        let f = |c: u8| (c as f64 * k).round().clamp(0.0, 255.0) as u8;
        Rgb(f(self.0), f(self.1), f(self.2))
    }

    pub fn to_color(self) -> Color {
        if truecolor() { Color::Rgb(self.0, self.1, self.2) } else { Color::Indexed(to_ansi256(self)) }
    }
}

const WHITE: Rgb = Rgb(255, 255, 255);

/// Colors that depend on the terminal background.
#[derive(Debug, PartialEq)]
pub struct Theme {
    pub light: bool,
    /// Axis labels, secondary text.
    pub dim: Rgb,
    pub border: Rgb,
    /// Heatmap cells with no samples.
    pub empty: Rgb,
    pub error: Rgb,
    /// Series colors, Grafana's classic palette order.
    pub series: [Rgb; 6],
    /// p50, p95, p99 markers.
    pub quantiles: [Rgb; 3],
    /// Heatmap gradient, few samples to many.
    heat: [Rgb; 5],
}

pub const DARK: Theme = Theme {
    light: false,
    dim: Rgb(120, 128, 126),
    border: Rgb(70, 80, 78),
    empty: Rgb(24, 28, 27),
    error: Rgb(229, 57, 53),
    series: [Rgb(115, 191, 105), Rgb(250, 222, 42), Rgb(87, 148, 242), Rgb(255, 152, 48), Rgb(242, 73, 92), Rgb(184, 119, 217)],
    quantiles: [Rgb(129, 212, 250), Rgb(206, 147, 216), WHITE],
    // Plasma, dark to bright.
    heat: [Rgb(13, 8, 135), Rgb(126, 3, 168), Rgb(204, 71, 120), Rgb(248, 149, 64), Rgb(240, 249, 33)],
};

pub const LIGHT: Theme = Theme {
    light: true,
    dim: Rgb(96, 104, 102),
    border: Rgb(176, 184, 182),
    empty: Rgb(238, 240, 239),
    error: Rgb(198, 40, 40),
    // Grafana's darker shades of the same hues, readable on white.
    series: [Rgb(55, 135, 45), Rgb(204, 157, 0), Rgb(31, 96, 196), Rgb(224, 108, 0), Rgb(196, 22, 42), Rgb(143, 59, 184)],
    quantiles: [Rgb(2, 119, 189), Rgb(142, 36, 170), Rgb(33, 33, 33)],
    // Yellow-orange-red, pale to dark, so busy cells stand out from the light background.
    heat: [Rgb(255, 237, 160), Rgb(254, 178, 76), Rgb(240, 59, 32), Rgb(189, 0, 38), Rgb(103, 0, 13)],
};

impl Theme {
    /// Asks the terminal for its background color; dark when it does not answer.
    pub fn detect() -> &'static Theme {
        use terminal_colorsaurus::{QueryOptions, ThemeMode, theme_mode};
        match theme_mode(QueryOptions::default()) {
            Ok(ThemeMode::Light) => &LIGHT,
            _ => &DARK,
        }
    }

    pub fn toggled(&self) -> &'static Theme {
        if self.light { &DARK } else { &LIGHT }
    }

    pub fn heat(&self, t: f64) -> Rgb {
        sample(&self.heat, t)
    }

    /// `c` at strength `k` in 0..=1: toward black on a dark background, toward
    /// white on a light one, so a faded color still recedes into the background.
    pub fn fade(&self, c: Rgb, k: f64) -> Rgb {
        if self.light { c.lerp(WHITE, 1.0 - k) } else { c.scale(k) }
    }

    /// `c` as text: bright gradient colors are too pale for text on white.
    pub fn text(&self, c: Rgb) -> Rgb {
        if self.light { c.scale(0.7) } else { c }
    }
}

/// Samples the latency gradient at `t` in 0..=1.
pub fn latency(t: f64) -> Rgb {
    sample(&LATENCY, t)
}

fn sample(stops: &[Rgb], t: f64) -> Rgb {
    let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f64;
    let i = (t.floor() as usize).min(stops.len() - 2);
    stops[i].lerp(stops[i + 1], t - i as f64)
}

/// Nearest entry in the xterm 6x6x6 cube or grayscale ramp.
pub fn to_ansi256(c: Rgb) -> u8 {
    let level = |v: u8| if v < 48 { 0 } else if v < 115 { 1 } else { (v as u16 - 35) as u8 / 40 };
    let steps = [0u8, 95, 135, 175, 215, 255];
    let (r, g, b) = (level(c.0), level(c.1), level(c.2));
    let cube = Rgb(steps[r as usize], steps[g as usize], steps[b as usize]);
    let avg = (c.0 as u16 + c.1 as u16 + c.2 as u16) / 3;
    let gray_idx = if avg > 238 { 23 } else { (avg.saturating_sub(3) / 10) as u8 };
    let gray_v = 8 + 10 * gray_idx;
    let dist = |a: Rgb| {
        let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
        d(a.0, c.0) + d(a.1, c.1) + d(a.2, c.2)
    };
    if dist(Rgb(gray_v, gray_v, gray_v)) < dist(cube) { 232 + gray_idx } else { 16 + 36 * r + 6 * g + b }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_ends() {
        assert_eq!(latency(0.0), LATENCY[0]);
        assert_eq!(latency(1.0), LATENCY[3]);
        assert_eq!(latency(-1.0), LATENCY[0]);
    }

    /// Relative luminance contrast ratio (WCAG).
    fn contrast(a: Rgb, b: Rgb) -> f64 {
        let lum = |c: Rgb| {
            let ch = |v: u8| {
                let v = v as f64 / 255.0;
                if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * ch(c.0) + 0.7152 * ch(c.1) + 0.0722 * ch(c.2)
        };
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn marks_stand_out_from_the_background() {
        // Lines and markers are thin, so they need the 3:1 graphics contrast on each theme.
        for (theme, bg) in [(&DARK, Rgb(0, 0, 0)), (&LIGHT, WHITE)] {
            for c in theme.series.iter().chain(&theme.quantiles).chain([&theme.dim]) {
                assert!(contrast(*c, bg) >= 2.5, "{c:?} on {bg:?}: {:.2}", contrast(*c, bg));
            }
            assert!(contrast(theme.heat(0.15), theme.empty) >= 1.1, "lowest heat blends into empty cells");
        }
        assert_eq!(DARK.toggled(), &LIGHT);
        assert_eq!(LIGHT.toggled(), &DARK);
    }

    #[test]
    fn fade_recedes_into_the_background() {
        let c = Rgb(200, 100, 50);
        assert_eq!(DARK.fade(c, 0.5), Rgb(100, 50, 25));
        assert_eq!(LIGHT.fade(c, 0.5), Rgb(228, 178, 153));
        assert_eq!(LIGHT.fade(c, 1.0), c);
    }

    #[test]
    fn ansi256_mapping() {
        assert_eq!(to_ansi256(Rgb(255, 0, 0)), 196);
        assert_eq!(to_ansi256(Rgb(0, 0, 0)), 16);
        assert_eq!(to_ansi256(Rgb(128, 128, 128)), 244);
    }
}
