<div align="center">

# 📊 ChartOS

**Dashboards in the terminal: Grafana, Claude Code usage, or JSON from any program, drawn as real pixels or 24-bit text.**

![Release](https://img.shields.io/github/v/release/feryadialoi/chartos?color=61afef)
![Rust 2024](https://img.shields.io/badge/rust-2024-b7410e?logo=rust)
![macOS and Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Linux-lightgrey?logo=apple)
![Kitty graphics](https://img.shields.io/badge/kitty%20graphics-pixel%20charts-8a63d2)

[Why ChartOS](#-why-chartos) · [Showcase](#-showcase) · [Install](#-install) · [First steps](#-first-steps) · [Sources](#-sources) · [Pixel charts](#-pixel-charts) · [For AI agents](#-for-ai-agents)

<img src="docs/images/hero.png" alt="Histogram, heatmap, time series and stat panels drawn as pixels in the Rex terminal" width="900">

</div>

## ✨ Why ChartOS

Look at a dashboard without leaving the terminal, over SSH too. ChartOS draws one panel per
pane and refreshes it live, from Grafana, from Claude Code's own usage, or from any script that
writes JSON.

| Capability | What you get |
|---|---|
| 📊 **Four chart types** | Histograms with p50, p95 and p99 markers, heatmaps, time series and large-number stats with a sparkline |
| 🔌 **Any data** | Grafana dashboards (any datasource Grafana can query), Claude Code token usage and limits, or JSON from a file or stdin |
| 🖼️ **Pixels or text** | Anti-aliased pixel charts through the kitty graphics protocol, or 24-bit text charts in any terminal; `g` switches live |
| ⚡ **Light on the wire** | Only the chart tiles whose pixels changed are sent again: about 20 KB per refresh for a full-pane histogram |
| 🔁 **Live** | Panels refresh on a timer; a JSON file is read again on every refresh, so a script that rewrites it gives a live chart |
| 🤖 **Made for agents** | An agent skill teaches Claude Code, Codex, OpenCode and Pi to chart numbers instead of writing plotting scripts |

## 📸 Showcase

<table>
<tr>
<td width="50%"><img src="docs/images/histogram.png" alt="Latency histogram"><br><b>Histogram.</b> Prometheus <code>le</code> buckets as bars, colored by latency, with p50, p95 and p99 markers and the quantiles in the footer.</td>
<td width="50%"><img src="docs/images/heatmap.png" alt="Latency heatmap"><br><b>Heatmap.</b> Buckets over time, one pixel rect per sample, square-root scaled so the slow tail stays visible.</td>
</tr>
<tr>
<td width="50%"><img src="docs/images/timeseries.png" alt="Latency quantiles over time"><br><b>Time series.</b> Anti-aliased lines over a soft fill, grid lines at the labelled values, a legend on top.</td>
<td width="50%"><img src="docs/images/stat.png" alt="p99 latency stat"><br><b>Stat.</b> The latest value in large type with its unit, and a filled sparkline of the range.</td>
</tr>
<tr>
<td colspan="2"><img src="docs/images/text-histogram.png" alt="The histogram drawn as text" width="50%"><br><b>Text when there are no pixels.</b> In a terminal without the kitty graphics protocol, the same panel in eighth blocks and 24-bit color. <code>g</code> switches between the two.</td>
</tr>
</table>

## 🚀 Install

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh | sh
```

This installs a prebuilt binary (macOS and Linux, arm64 and x86_64, checked against its SHA-256
sum) into the folder chartos is already in, or `~/.local/bin`. Add `--skill` for the agent skill.

`chartos update` installs the latest release the same way when it is newer than yours (`--check`
only says whether there is one), and refreshes the agent skill where it is installed.

`chartos uninstall` removes it again: the binary and the skill folders. It lists what it removes
and asks first (`--yes` skips the question).

| Option (`sh -s -- ...`) | Does |
|---|---|
| `--skill` | Also install the agent skill to `~/.claude/skills/chartos` (Claude Code) and `~/.agents/skills/chartos` (Codex, OpenCode, Pi) |
| `--skill-only` | Install only the agent skill |
| `--build` | Build `main` from source with cargo instead of downloading a binary |
| `--dir DIR` | Install into DIR (or set `CHARTOS_INSTALL_DIR`) |

From a clone, `./install.sh` builds the local checkout.

## 👣 First steps

```sh
chartos --source claude panels usage          # list the panels of a dashboard
chartos --source claude panel usage 3         # draw one, refreshing live
chartos panel <grafana-dashboard-uid> 5 --once  # one frame below the prompt, then exit
```

| Key | Does |
|---|---|
| `r` | Refresh now |
| `t` | Dark or light colors |
| `g` | Pixel or text chart (when the terminal supports pixels) |
| `q`, `Esc` | Quit |

To view a whole dashboard, run one `chartos panel` per terminal pane.

## 🔌 Sources

| `--source` | Dashboard argument | Data |
|---|---|---|
| `grafana` (default) | the dashboard uid, the part of the URL after `/d/` | Each panel's queries run through Grafana (`/api/ds/query`), so any Grafana datasource works. Needs a service account token (Viewer is enough) in `GRAFANA_TOKEN`, `--token` or `--token-file` |
| `claude` | `usage` | Claude Code token usage from `~/.claude/projects` transcripts, and the 5 hour and weekly limits |
| `json` | a file path, or `-` for stdin | Any program's numbers; the file is read again on every refresh |

### JSON

```json
{ "title": "Build times",
  "panels": [
    { "id": 1, "type": "timeseries", "title": "Duration", "unit": "s",
      "series": [ { "name": "main", "points": [[1765950000000, 41.2], [1765950060000, 39.8]] } ] },
    { "id": 2, "type": "stat", "title": "Queue", "series": [ { "name": "jobs", "value": 12 } ] },
    { "id": 3, "type": "histogram", "title": "Latency", "unit": "s",
      "buckets": { "0.1": 20, "0.5": 40, "1": 30, "+Inf": 10 } } ] }
```

```sh
chartos --source json panels build.json
chartos --source json panel build.json 1
echo '{"buckets": {"10": 3, "50": 12, "+Inf": 2}}' | chartos --source json panel - 1
```

- `type`: `timeseries`, `stat`, `histogram` or `heatmap` (Grafana names such as `graph` and `gauge` work too). Default `timeseries`, or `histogram` when the panel has `buckets`.
- A point is `[time, value]`, time in unix millis or RFC 3339, or a bare value; bare values are spaced one second apart, ending now. `"value": 12` is one point at now.
- `buckets` holds the count in each bucket by its upper bound (not cumulative). Series with an `le` label, cumulative like Prometheus, also work for `histogram` and `heatmap`.
- `unit`: `s`, `percent`, `reqps`, `short`, or none.
- A document with `series` or `buckets` and no `panels` is one panel with id 1.
- The data decides the time range; `--from` and `--to` are not applied.
- To chart live data, have a script rewrite the file, writing to a temporary file and renaming it so a refresh never reads half a file. Stdin is read once.

## 🧩 Pixel charts

In a terminal that speaks the kitty graphics protocol with Unicode placeholders (tested in Rex),
charts are drawn as pixels: anti-aliased lines, bars at pixel height, one heatmap rect per sample.
With `--render auto` ChartOS asks the terminal at startup and falls back to text charts when it
does not answer; `--render kitty` fails instead.

Only the chart is an image. The border, title, footer, counts and axis labels stay text in the
terminal's own font, so a captured pane still shows the numbers.

The chart is cut into tiles of 24 cells by one row, shown through kitty Unicode placeholders. A
refresh sends only the tiles whose pixels changed, and a redraw with unchanged data sends
nothing. On the dev stack a 91x67 cell histogram costs about 190 KB on its first frame and about
20 KB per refresh.

## 📈 Panel types

| Panel type | Drawn as |
|---|---|
| `histogram`, `bargauge` | Bars from Prometheus `le` buckets, with p50, p95 and p99 markers |
| `heatmap` | Time by bucket grid: one pixel rect per sample, or two per cell (`▀`) as text |
| `stat`, `gauge` | Large digits with a filled sparkline |
| `timeseries`, `graph` | Lines with a legend: anti-aliased pixels, or braille as text |

Other panel types show "not supported yet".

Histogram and heatmap panels need classic Prometheus buckets, for example
`sum by (le) (increase(x_bucket[5m]))`. ChartOS turns the cumulative counts into per-bucket
counts, and quantiles use the same interpolation as PromQL `histogram_quantile`.

Units: `s`, `percent`, `reqps` and `short` are formatted. If a Grafana panel sets no unit and its
query mentions `_seconds`, seconds are assumed.

## 🤖 For AI agents

`skills/chartos/SKILL.md` teaches a coding agent how to find panels, run the live view in a
separate pane instead of blocking its own shell, take `--once` snapshots, report quantiles from
the footer, and chart its own numbers (benchmarks, build times, counts) through
`--source json` instead of writing a plotting script. Install it with `--skill`.

Pixel charts are images, so a captured pane shows placeholder characters where the chart is;
`--render text` gives an agent a chart it can read.

## 🎨 Color

All colors are 24-bit when `COLORTERM` is `truecolor` or `24bit`. Otherwise each color is mapped to the nearest entry in the 256-color palette.

There are dark and light palettes. With `--theme auto` ChartOS asks the terminal for its background color (OSC 11) at startup and uses dark if the terminal does not answer. A theme change in the terminal after startup is not seen; press `t`.

- Histogram bars: teal to red by latency, faded toward the base.
- Heatmap: plasma gradient on dark, yellow to dark red on light, square-root scaled so sparse slow buckets stay visible.
- Series: Grafana's classic palette order, darker shades on light.

## 🔧 Settings

| Option | Environment | Default |
|---|---|---|
| `--source grafana\|claude\|json` | `CHARTOS_SOURCE` | `grafana` |
| `--render auto\|kitty\|text` | `CHARTOS_RENDER` | `auto` |
| `--theme auto\|dark\|light` | `CHARTOS_THEME` | `auto` |
| `--url` | `GRAFANA_URL` | `http://localhost:3000` |
| `--token` | `GRAFANA_TOKEN` | none |
| `--claude-dir` | `CLAUDE_CONFIG_DIR` | `~/.claude` |

| Environment | Effect |
|---|---|
| `CHARTOS_CELL_SIZE=WxH` | Cell size in pixels, for terminals that report none or a wrong one |
| `CHARTOS_KITTY_TRANSFER=file` | Send tiles through temporary files instead of inline (local terminals only) |
| `CHARTOS_KITTY_LOG=PATH` | Append tiles and bytes sent per frame |
| `CHARTOS_FONT=PATH` | Font for the stat panel's large digits (default SF Pro, Helvetica or DejaVu Sans) |

`chartos panel` also takes `--from now-30m`, `--to now` (Grafana time strings), `--refresh 10s`
(ms, s, m or h) and `--once`.

## 🛠️ Development

```sh
cargo test
cargo clippy --all-targets
```

Every push to `main` is released by `.github/workflows/release.yml`: the tests and the builds
of the four binaries run side by side, and the next patch version is published with its binaries. Nobody tags
by hand; bump `version` in `Cargo.toml` to start a new minor or major line.

### Local dev stack

`dev/` holds a Docker Compose project, `chartos-dev`:

| Service | Address | Notes |
|---|---|---|
| Grafana 11.4.0 | http://localhost:3000 | admin / admin; Prometheus datasource and the `chartos-dev` dashboard are provisioned |
| Prometheus v3.1.0 | http://localhost:9090 | scrapes itself, Grafana and the demo exporter every 5s |
| demo | internal :8000 | `dev/demo/exporter.py`, standard library only |

The demo exporter simulates about 60 requests per second over three routes with log-normal latencies. The median drifts on a 10-minute cycle and a slow tail spikes for 30 seconds every 4 minutes, so histograms and heatmaps have shape and movement.

Stop the stack with `docker compose down` from `dev/`.

```sh
cd dev && docker compose up -d && cd ..
dev/token.sh > dev/.grafana-token        # read-only service account token (gitignored)
cargo run -- --token-file dev/.grafana-token panel chartos-dev 5
```

### Code layout

| File | Purpose |
|---|---|
| `src/main.rs` | CLI, panel type dispatch, live refresh loop |
| `src/source/` | Sources: `grafana.rs`, `claude.rs` (with `claude_limits.rs`), `json.rs` |
| `src/histogram.rs` | Bucket counts and quantiles at one point in time |
| `src/heatmap.rs` | Bucket counts over time |
| `src/view.rs` | Text widgets: histogram, heatmap, stat, timeseries |
| `src/pixel.rs` | Pixel charts for the kitty graphics protocol |
| `src/install.rs` | `chartos update` and `chartos uninstall` |
| `src/kitty/` | Kitty protocol probe, uploads, Unicode placeholders, changed-tile diff |
| `src/color.rs` | Gradients, palette, 256-color fallback |
| `tests/fixtures/` | Real Grafana responses used by unit tests |

## 🗺️ Not done yet

- One command that lays out a whole dashboard using Grafana's grid positions
- Dashboard template variables
- Loki and log panels, tables
