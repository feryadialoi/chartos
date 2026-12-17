mod color;
mod heatmap;
mod histogram;
mod install;
mod kitty;
mod pixel;
mod source;
mod view;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use color::Theme;
use source::{Dashboard, Kind, Panel, Series, Source};
use heatmap::Heatmap;
use histogram::Histogram;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::{Frame, TerminalOptions, Viewport};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use view::{HeatmapView, HistogramView, Quantile, StatView};

#[derive(Parser)]
#[command(version = install::VERSION, about = "Dashboards as true color charts in the terminal")]
struct Cli {
    /// Where panels come from.
    #[arg(long, env = "CHARTOS_SOURCE", value_enum, default_value_t = SourceArg::Grafana)]
    source: SourceArg,
    /// Grafana base URL.
    #[arg(long, env = "GRAFANA_URL", default_value = "http://localhost:3000")]
    url: String,
    /// Service account token.
    #[arg(long, env = "GRAFANA_TOKEN", hide_env_values = true)]
    token: Option<String>,
    /// File holding the service account token.
    #[arg(long, conflicts_with = "token")]
    token_file: Option<PathBuf>,
    /// Claude Code config directory; transcripts are read from its `projects` folder.
    #[arg(long, env = "CLAUDE_CONFIG_DIR")]
    claude_dir: Option<PathBuf>,
    /// Color theme; auto asks the terminal for its background color.
    #[arg(long, env = "CHARTOS_THEME", value_enum, default_value_t = ThemeArg::Auto)]
    theme: ThemeArg,
    /// How charts are drawn; auto uses kitty pixels when the terminal supports them.
    #[arg(long, env = "CHARTOS_RENDER", value_enum, default_value_t = RenderArg::Auto)]
    render: RenderArg,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum SourceArg {
    /// Grafana dashboards over its HTTP API (needs a token).
    Grafana,
    /// Claude Code token usage from local session transcripts; one dashboard, `usage`.
    Claude,
    /// A JSON file (re-read on every refresh) or `-` for stdin; the dashboard argument is the path.
    Json,
}

#[derive(Clone, Copy, PartialEq, clap::ValueEnum)]
enum RenderArg {
    Auto,
    /// Pixels through the kitty graphics protocol; fails if the terminal does not answer.
    Kitty,
    /// Text cells: blocks, half blocks and braille.
    Text,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum ThemeArg {
    Auto,
    Dark,
    Light,
}

impl ThemeArg {
    fn resolve(self) -> &'static Theme {
        match self {
            ThemeArg::Auto => Theme::detect(),
            ThemeArg::Dark => &color::DARK,
            ThemeArg::Light => &color::LIGHT,
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// List the panels of a dashboard.
    Panels { dashboard: String },
    /// Draw one panel, refreshing live.
    Panel {
        dashboard: String,
        panel_id: u32,
        /// Range start, e.g. now-30m, now-7d; defaults to now-30m for grafana, now-24h for claude.
        #[arg(long)]
        from: Option<String>,
        #[arg(long, default_value = "now")]
        to: String,
        /// Refresh interval, e.g. 10s, 1m.
        #[arg(long, default_value = "10s", value_parser = parse_duration)]
        refresh: Duration,
        /// Draw once below the prompt and exit.
        #[arg(long)]
        once: bool,
    },
    /// Install the latest chartos from GitHub, and its agent skills where they are installed.
    Update {
        /// Only say whether a newer version exists.
        #[arg(long)]
        check: bool,
        /// Reinstall even when up to date, or when chartos was not installed from GitHub.
        #[arg(long)]
        force: bool,
    },
    /// Remove chartos and its agent skills.
    Uninstall {
        /// Do not ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Update { check, force } => return install::update(check, force),
        Cmd::Uninstall { yes } => return install::uninstall(yes),
        _ => {}
    }
    let mut source = open_source(&cli)?;

    match cli.cmd {
        Cmd::Panels { dashboard } => {
            let dash = source.dashboard(&dashboard)?;
            println!("{} ({})", dash.title, dash.id);
            for p in &dash.panels {
                println!("{:>4}  {:<11} {}", p.id, p.kind.name(), p.title);
            }
            Ok(())
        }
        Cmd::Panel { dashboard, panel_id, from, to, refresh, once } => {
            let from = from.unwrap_or_else(|| source.default_from().to_string());
            let dash = source.dashboard(&dashboard)?;
            let panel = dash
                .panels
                .iter()
                .find(|p| p.id == panel_id)
                .cloned()
                .with_context(|| format!("dashboard {dashboard} has no panel {panel_id}"))?;
            let mut app = App::new(dash, panel, refresh);
            app.theme = cli.theme.resolve();
            if cli.render != RenderArg::Text {
                app.cell = kitty::probe();
                if app.cell.is_none() && cli.render == RenderArg::Kitty {
                    bail!("--render kitty: the terminal did not answer the kitty graphics query");
                }
                app.pixels = app.cell.is_some();
            }
            if once {
                let series = source.query(&app.panel, &from, &to, 200);
                app.update(series);
                return run_once(&mut app);
            }
            run_live(source, app, from, to)
        }
        Cmd::Update { .. } | Cmd::Uninstall { .. } => unreachable!("handled before a source is opened"),
    }
}

fn open_source(cli: &Cli) -> Result<Box<dyn Source>> {
    match cli.source {
        SourceArg::Grafana => {
            let token = match (&cli.token, &cli.token_file) {
                (Some(t), _) => t.clone(),
                (None, Some(path)) => std::fs::read_to_string(path)
                    .with_context(|| format!("read {}", path.display()))?
                    .trim()
                    .to_string(),
                (None, None) => bail!("no token: set GRAFANA_TOKEN, --token or --token-file"),
            };
            Ok(Box::new(source::grafana::Client::new(&cli.url, &token)?))
        }
        SourceArg::Json => Ok(Box::new(source::json::Json::default())),
        SourceArg::Claude => {
            let dir = match &cli.claude_dir {
                Some(d) => d.clone(),
                None => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?).join(".claude"),
            };
            Ok(Box::new(source::claude::Claude::new(&dir)))
        }
    }
}

struct App {
    dash: Dashboard,
    panel: Panel,
    unit: Option<String>,
    refresh: Duration,
    data: Option<Data>,
    error: Option<String>,
    updated: Option<Instant>,
    theme: &'static Theme,
    /// Cell size when the terminal speaks the kitty graphics protocol.
    cell: Option<kitty::Cell>,
    /// Draw charts as kitty pixels (needs `cell`); `g` toggles it.
    pixels: bool,
    /// Bumped on every data change, so the pixmap is redrawn only when needed.
    generation: u64,
    kitty: Option<KittyState>,
}

/// The chart drawn as pixels, and what it was drawn from.
struct KittyState {
    tiles: kitty::tiles::Tiles,
    labels: ratatui::buffer::Buffer,
    /// Generation, theme, inner area and cell size of the current pixmap.
    key: Option<(u64, bool, Rect, kitty::Cell)>,
    log: Option<PathBuf>,
}

impl App {
    fn new(dash: Dashboard, panel: Panel, refresh: Duration) -> Self {
        let unit = panel.unit.clone();
        Self {
            dash,
            panel,
            unit,
            refresh,
            data: None,
            error: None,
            updated: None,
            theme: &color::DARK,
            cell: None,
            pixels: false,
            generation: 0,
            kitty: None,
        }
    }

    fn update(&mut self, result: Result<Vec<Series>>) {
        match result.and_then(|series| Data::build(&self.panel.kind, series)) {
            Ok(d) => {
                self.data = Some(d);
                self.error = None;
                self.updated = Some(Instant::now());
                self.generation += 1;
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    /// Border, footer and the chart area inside the border.
    fn areas(area: Rect, status: bool) -> (Rect, Rect, Rect) {
        let [main, footer] = Layout::vertical([Constraint::Min(5), Constraint::Length(u16::from(status))]).areas(area);
        (main, footer, Block::bordered().inner(main))
    }

    /// Whether this frame draws the chart as pixels.
    fn drawing_pixels(&self) -> bool {
        self.pixels && self.data.is_some() && self.kitty.as_ref().is_some_and(|k| k.key.is_some())
    }

    /// Redraws the pixmap when the data, theme or size changed, and returns the kitty
    /// escapes to write before the frame: deletes of a resized grid, then changed tiles.
    fn prepare(&mut self, area: Rect, status: bool) -> Vec<u8> {
        let (Some(cell), true, Some(data)) = (self.cell, self.pixels, &self.data) else {
            // Text mode: free any tiles left from pixel mode.
            return self.release();
        };
        let (_, _, inner) = Self::areas(area, status);
        let state = self.kitty.get_or_insert_with(|| KittyState {
            tiles: kitty::tiles::Tiles::new(kitty::Transfer::detect()),
            labels: pixel::label_buffer(0, 0),
            key: None,
            log: std::env::var_os("CHARTOS_KITTY_LOG").map(PathBuf::from),
        });
        let key = (self.generation, self.theme.light, inner, cell);
        if state.key == Some(key) {
            return Vec::new();
        }
        // Slot ids are reused, so a resize's deletes must reach the terminal before the uploads.
        let mut out = state.tiles.resize(inner.width, inner.height, cell);
        state.labels = pixel::label_buffer(inner.width, inner.height);
        let quantiles = quantiles(data, self.theme);
        let unit = self.unit.as_deref();
        let mut canvas = pixel::Canvas { pix: &mut state.tiles.pix, labels: &mut state.labels, cell, theme: self.theme };
        match data {
            Data::Histogram(h) => pixel::histogram(&mut canvas, h, unit, &quantiles),
            Data::Heatmap(hm) => pixel::heatmap(&mut canvas, hm, unit),
            Data::Stat(s) => pixel::stat(&mut canvas, s, unit),
            Data::Timeseries(series, points) => pixel::timeseries(&mut canvas, series, points, unit),
        }
        let (uploads, count) = state.tiles.diff();
        out.extend(uploads);
        state.key = Some(key);
        if let Some(path) = &state.log {
            let line = format!(
                "frame {}x{} cells of {}x{} px, {count} tiles, {} bytes\n",
                inner.width,
                inner.height,
                cell.w,
                cell.h,
                out.len()
            );
            let _ = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        }
        out
    }

    /// Frees every uploaded tile.
    fn release(&mut self) -> Vec<u8> {
        match &mut self.kitty {
            Some(k) => {
                k.key = None;
                k.tiles.release()
            }
            None => Vec::new(),
        }
    }

    fn quantiles(&self) -> Vec<Quantile> {
        self.data.as_ref().map(|d| quantiles(d, self.theme)).unwrap_or_default()
    }

    fn draw(&self, frame: &mut Frame, status: bool) {
        let (main, footer, _) = Self::areas(frame.area(), status);
        let quantiles = self.quantiles();
        let unit = self.unit.as_deref();
        let theme = self.theme;

        let mut legend = vec![Span::raw(" ")];
        if let Some(Data::Histogram(h)) = &self.data {
            legend.push(Span::raw(format!("n={} ", view::compact(h.total()))));
        }
        for q in &quantiles {
            legend.push(Span::styled("▲ ", Style::default().fg(q.color.to_color())));
            legend.push(Span::raw(format!("{} {}  ", q.label, view::fmt_value(q.value, unit))));
        }
        let block = Block::bordered()
            .border_style(Style::default().fg(theme.border.to_color()))
            .title(Line::from(vec![
                Span::raw(" "),
                Span::styled(&self.dash.title, Style::default().fg(theme.dim.to_color())),
                Span::raw(" / "),
                Span::styled(&self.panel.title, Style::default().add_modifier(Modifier::BOLD)),
                Span::raw(" "),
            ]))
            .title_bottom(Line::from(legend));
        let inner = block.inner(main);
        frame.render_widget(block, main);

        match &self.data {
            Some(_) if self.drawing_pixels() => {
                let k = self.kitty.as_ref().expect("drawing_pixels checks kitty");
                k.tiles.place(frame.buffer_mut(), inner);
                pixel::overlay(&k.labels, frame.buffer_mut(), inner);
            }
            Some(Data::Histogram(hist)) => {
                frame.render_widget(HistogramView { hist, unit, quantiles: &quantiles, theme }, inner)
            }
            Some(Data::Heatmap(hm)) => frame.render_widget(HeatmapView { hm, unit, theme }, inner),
            Some(Data::Stat(s)) => frame.render_widget(StatView { series: s, unit, theme }, inner),
            Some(Data::Timeseries(series, points)) => {
                frame.render_widget(view::timeseries(series, points, unit, theme), inner)
            }
            None if self.error.is_none() => frame.render_widget(Paragraph::new("loading…"), inner),
            None => {}
        }

        let mut line = vec![];
        if let Some(err) = &self.error {
            line.push(Span::styled(format!("{err}  "), Style::default().fg(theme.error.to_color())));
        }
        if status {
            let age = self.updated.map(|t| format!("updated {}s ago", t.elapsed().as_secs())).unwrap_or_default();
            let render = match (self.cell, self.pixels) {
                (None, _) => "",
                (Some(_), true) => " · g text",
                (Some(_), false) => " · g pixels",
            };
            line.push(Span::styled(
                format!("{age} · every {}s · r refresh · t theme{render} · q quit", self.refresh.as_secs()),
                Style::default().fg(theme.dim.to_color()),
            ));
            frame.render_widget(Paragraph::new(Line::from(line)), footer);
        } else if !line.is_empty() {
            frame.render_widget(Paragraph::new(Line::from(line)), inner);
        }
    }
}

/// p50, p95 and p99 markers of a histogram; none for other panels.
fn quantiles(data: &Data, theme: &Theme) -> Vec<Quantile> {
    let Data::Histogram(h) = data else { return vec![] };
    ["p50", "p95", "p99"]
        .into_iter()
        .zip(theme.quantiles)
        .filter_map(|(label, color)| {
            let q: f64 = label[1..].parse::<f64>().ok()? / 100.0;
            Some(Quantile { label, value: h.quantile(q)?, color })
        })
        .collect()
}

/// What a panel draws, decided by its kind.
enum Data {
    Histogram(Histogram),
    Heatmap(Heatmap),
    Stat(Series),
    /// Series plus their points as (millis, value) for the chart widget.
    Timeseries(Vec<Series>, Vec<Vec<(f64, f64)>>),
}

impl Data {
    fn build(kind: &Kind, series: Vec<Series>) -> Result<Self> {
        let name = kind.name();
        let none = || anyhow::anyhow!("panel type '{name}': query returned no data");
        let no_le = || anyhow::anyhow!("panel type '{name}' needs histogram buckets (`le` label)");
        Ok(match kind {
            Kind::Histogram => Data::Histogram(Histogram::from_series(&series).ok_or_else(no_le)?),
            Kind::Heatmap => Data::Heatmap(Heatmap::from_series(&series).ok_or_else(no_le)?),
            Kind::Stat => Data::Stat(series.into_iter().next().ok_or_else(none)?),
            Kind::Timeseries => {
                if series.is_empty() {
                    return Err(none());
                }
                let points = series.iter().map(|s| s.points.iter().map(|p| (p.0 as f64, p.1)).collect()).collect();
                Data::Timeseries(series, points)
            }
            Kind::Other(other) => bail!("panel type '{other}' is not supported yet"),
        })
    }
}

/// Writes kitty escapes straight to the terminal, outside ratatui's buffer.
fn send(terminal: &mut ratatui::DefaultTerminal, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if bytes.is_empty() {
        return Ok(());
    }
    let out = terminal.backend_mut();
    out.write_all(bytes)?;
    out.flush()
}

/// One frame: kitty tile changes first, so the frame's placeholder cells find their images.
fn frame(terminal: &mut ratatui::DefaultTerminal, app: &mut App, status: bool) -> Result<()> {
    terminal.autoresize()?;
    if app.cell.is_some()
        && let Some(cell) = kitty::cell_now()
    {
        app.cell = Some(cell);
    }
    let area = terminal.get_frame().area();
    let escapes = app.prepare(area, status);
    send(terminal, &escapes)?;
    terminal.draw(|f| app.draw(f, status))?;
    Ok(())
}

fn run_once(app: &mut App) -> Result<()> {
    let mut terminal = ratatui::try_init_with_options(TerminalOptions { viewport: Viewport::Inline(20) })
        .context("chartos draws to a terminal; stdout is not one")?;
    // The tiles stay uploaded after exit, so the snapshot keeps showing in the scrollback.
    let drawn = frame(&mut terminal, app, false);
    ratatui::restore();
    println!();
    drawn?;
    match &app.error {
        Some(e) => bail!("{e}"),
        None => Ok(()),
    }
}

fn run_live(mut source: Box<dyn Source>, mut app: App, from: String, to: String) -> Result<()> {
    let (data_tx, data_rx) = mpsc::channel();
    let (kick_tx, kick_rx) = mpsc::channel::<()>();
    let panel = app.panel.clone();
    let every = app.refresh;
    std::thread::spawn(move || loop {
        if data_tx.send(source.query(&panel, &from, &to, 200)).is_err() {
            return;
        }
        match kick_rx.recv_timeout(every) {
            Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    });

    let mut terminal = ratatui::try_init().context("chartos draws to a terminal; stdout is not one")?;
    let result = (|| -> Result<()> {
        loop {
            while let Ok(r) = data_rx.try_recv() {
                app.update(r);
            }
            frame(&mut terminal, &mut app, true)?;
            if event::poll(Duration::from_millis(250))?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                match k.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Char('r') => {
                        let _ = kick_tx.send(());
                    }
                    KeyCode::Char('t') => app.theme = app.theme.toggled(),
                    KeyCode::Char('g') if app.cell.is_some() => app.pixels = !app.pixels,
                    _ => {}
                }
            }
        }
    })();
    let deletes = app.release();
    let _ = send(&mut terminal, &deletes);
    ratatui::restore();
    result
}

fn parse_duration(s: &str) -> Result<Duration, String> {
    let split = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let n: u64 = num.parse().map_err(|_| format!("bad duration '{s}'"))?;
    match unit {
        "ms" => Ok(Duration::from_millis(n)),
        "s" | "" => Ok(Duration::from_secs(n)),
        "m" => Ok(Duration::from_secs(n * 60)),
        "h" => Ok(Duration::from_secs(n * 3600)),
        _ => Err(format!("bad duration unit in '{s}', use ms, s, m or h")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(panel_id: u32) -> App {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dashboard.json");
        let body: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let dash = source::grafana::parse_dashboard(&body).unwrap();
        let panel = dash.panels.iter().find(|p| p.id == panel_id).unwrap().clone();
        App::new(dash, panel, Duration::from_secs(10))
    }

    #[test]
    fn data_follows_panel_type() {
        let mut a = app(3);
        let series = Series {
            name: "0.5".into(),
            labels: [("route".to_string(), "/api/orders".to_string())].into(),
            points: vec![(0, 1.0)],
        };
        a.update(Ok(vec![series]));
        assert!(matches!(a.data, Some(Data::Timeseries(..))));
        let mut h = app(5);
        h.update(Ok(vec![]));
        assert!(h.data.is_none());
        assert!(h.error.unwrap().contains("`le` label"));
    }

    #[test]
    fn histogram_panel_infers_seconds() {
        let a = app(5);
        assert_eq!(a.unit.as_deref(), Some("s"));
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("10s"), Ok(Duration::from_secs(10)));
        assert_eq!(parse_duration("2m"), Ok(Duration::from_secs(120)));
        assert_eq!(parse_duration("500ms"), Ok(Duration::from_millis(500)));
        assert!(parse_duration("10x").is_err());
    }
}
