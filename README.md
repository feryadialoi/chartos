<div align="center">

# ChartOS

**Dashboards in your terminal: Grafana, Claude Code usage, or JSON from any program, drawn as 24-bit text or as real pixels.**

![Rust](https://img.shields.io/badge/Rust-2024-orange?logo=rust)
![Kitty graphics](https://img.shields.io/badge/kitty%20graphics-pixel%20charts-purple)

[Install](#install) · [Sources](#sources) · [Pixel charts](#pixel-charts-kitty-graphics-protocol) · [Usage](#usage) · [Agent skill](#agent-skill)

<img src="docs/pixel-charts.png" alt="Histogram, heatmap, time series and stat panels drawn as pixels in Rex" width="900">

</div>

## What it does

| | |
|---|---|
| 📊 **Four chart types** | Histograms with p50, p95 and p99 markers, heatmaps, time series and big-number stats |
| 🔌 **Any data** | Grafana dashboards (any datasource Grafana can query), Claude Code token usage and limits, or JSON written by any script |
| 🖼️ **Pixels or text** | Anti-aliased pixel charts through the kitty graphics protocol, or 24-bit text charts in any terminal; `g` switches live |
| ⚡ **Light on the wire** | Only the chart tiles whose pixels changed are re-sent: about 20 KB per refresh instead of the full chart, which matters over SSH |
| 🔁 **Live** | Panels refresh on a timer; a JSON file is read again on every refresh, so a script that rewrites it gives a live chart |
| 🤖 **Agent skill** | Teaches Claude Code, Codex, OpenCode and Pi to chart numbers instead of writing plotting scripts |

## Install

Requires Rust (`cargo`).

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh | sh
```

| Flag | Effect |
|---|---|
| `--skill` | Also install the agent skill to `~/.claude/skills/chartos` (Claude Code) and `~/.agents/skills/chartos` (Codex, OpenCode, Pi and other agents that read `~/.agents/skills`) |
| `--skill-only` | Install only the agent skill |
| `--ref REF` | Install from a branch or tag instead of `main` |

Pass flags with `sh -s --`, for example `... | sh -s -- --skill`. From a clone, `./install.sh` builds the local checkout.

### Update and uninstall

```sh
chartos update            # install the latest main from GitHub, and refresh installed skills
chartos update --check    # only say whether a newer version exists
chartos uninstall         # remove chartos and its skills, after asking (--yes to skip)
```

`chartos update` compares the commit cargo recorded at install time with the latest commit on `main`, and when they differ runs `install.sh` into the same install root. Skills are refreshed only if a skill folder already exists. A chartos built from a local checkout is not replaced unless you pass `--force`.

`chartos uninstall` lists what it removes first: the binary (through `cargo uninstall`, so cargo's record is cleaned too) and the skill folders in `~/.claude/skills/chartos` and `~/.agents/skills/chartos`.

## Agent skill

`skills/chartos/SKILL.md` teaches a coding agent (Claude Code and others that read `SKILL.md`) how to find panels, take `--once` snapshots instead of blocking on the live view, report quantiles from the footer, and chart its own numbers through `--source json`.

## Quick start

Requires Rust (edition 2024) and Docker for the local stack.

```sh
# 1. Local Grafana + Prometheus + synthetic latency data
cd dev && docker compose up -d && cd ..

# 2. Read-only service account token, saved to dev/.grafana-token (gitignored)
dev/token.sh > dev/.grafana-token

# 3. Build and run
cargo build --release
./target/release/chartos --token-file dev/.grafana-token panels chartos-dev
./target/release/chartos --token-file dev/.grafana-token panel chartos-dev 5
```

## Usage

```
chartos [--source grafana|claude|json] [--render auto|kitty|text] [--theme auto|dark|light] <command>

chartos panels <dashboard>                     List panels: id, type, title
chartos panel <dashboard> <panel-id>           Draw one panel, refreshing live
    --from now-30m      Start of the time range (any Grafana time string)
    --to now            End of the time range
    --refresh 10s       Refresh interval: ms, s, m or h
    --once              Draw one frame below the prompt and exit
chartos update [--check] [--force]             Install the latest version
chartos uninstall [--yes]                      Remove chartos and its skills
```

| Option | Environment | Default |
|---|---|---|
| `--source grafana\|claude\|json` | `CHARTOS_SOURCE` | `grafana` |
| `--url` | `GRAFANA_URL` | `http://localhost:3000` |
| `--token` | `GRAFANA_TOKEN` | none |
| `--theme auto\|dark\|light` | `CHARTOS_THEME` | `auto` |
| `--render auto\|kitty\|text` | `CHARTOS_RENDER` | `auto` |

Keys in the live view: `r` refreshes now, `t` switches between dark and light colors, `g` switches between pixel and text charts (shown when the terminal supports pixels), `q` or `Esc` quits.

## Sources

| Source | Dashboard argument | Data |
|---|---|---|
| `grafana` | the dashboard uid | Each panel's queries run through Grafana (`/api/ds/query`), so any Grafana datasource works |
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

## Pixel charts (kitty graphics protocol)

In a terminal that speaks the kitty graphics protocol with Unicode placeholders (tested in Rex), charts are drawn as pixels: anti-aliased lines, bars at pixel height, one heatmap rect per sample. With `--render auto` ChartOS asks the terminal at startup and falls back to text charts when it does not answer; `--render kitty` fails instead.

Only the chart is an image. The border, title, footer, counts and axis labels stay text in the terminal's own font.

The chart is cut into tiles of 24 cells by one row, shown through kitty Unicode placeholders. A refresh re-sends only the tiles whose pixels changed, and a redraw with unchanged data sends nothing. On the dev stack a 91x67 cell histogram costs about 190 KB on its first frame and about 20 KB per refresh.

| Environment | Effect |
|---|---|
| `CHARTOS_CELL_SIZE=WxH` | Cell size in pixels, for terminals that report none or a wrong one |
| `CHARTOS_KITTY_TRANSFER=file` | Send tiles through temporary files instead of inline (local terminals only) |
| `CHARTOS_KITTY_LOG=PATH` | Append tiles and bytes sent per frame |
| `CHARTOS_FONT=PATH` | Font for the stat panel's large digits (default SF Pro, Helvetica or DejaVu Sans) |

To view a whole dashboard, run one `chartos panel` per terminal pane.

## Panel support

| Grafana panel type | Drawn as |
|---|---|
| `bargauge`, `histogram` | Bars from Prometheus `le` buckets, with p50, p95 and p99 markers |
| `heatmap` | Time by bucket grid, two pixels per cell (`▀` with separate fg and bg colors) |
| `stat`, `gauge` | Large digits with a filled sparkline |
| `timeseries`, `graph` | Braille line chart with a legend |

Other panel types show "not supported yet".

Histogram and heatmap panels need queries that return classic Prometheus buckets, for example `sum by (le) (increase(x_bucket[5m]))`. ChartOS turns the cumulative counts into per-bucket counts. Quantiles use the same interpolation as PromQL `histogram_quantile`.

Units: `s` and `reqps` are formatted. If a panel sets no unit and its query mentions `_seconds`, seconds are assumed.

## Color

All colors are 24-bit when `COLORTERM` is `truecolor` or `24bit`. Otherwise each color is mapped to the nearest entry in the 256-color palette.

There are dark and light palettes. With `--theme auto` ChartOS asks the terminal for its background color (OSC 11) at startup and uses dark if the terminal does not answer. A theme change in the terminal after startup is not seen; press `t`.

- Histogram bars: teal to red by latency, faded toward the base.
- Heatmap: plasma gradient on dark, yellow to dark red on light, square-root scaled so sparse slow buckets stay visible.
- Series: Grafana's classic palette order, darker shades on light.

## Local dev stack

`dev/` holds a Docker Compose project, `chartos-dev`:

| Service | Address | Notes |
|---|---|---|
| Grafana 11.4.0 | http://localhost:3000 | admin / admin; Prometheus datasource and the `chartos-dev` dashboard are provisioned |
| Prometheus v3.1.0 | http://localhost:9090 | scrapes itself, Grafana and the demo exporter every 5s |
| demo | internal :8000 | `dev/demo/exporter.py`, standard library only |

The demo exporter simulates about 60 requests per second over three routes with log-normal latencies. The median drifts on a 10-minute cycle and a slow tail spikes for 30 seconds every 4 minutes, so histograms and heatmaps have shape and movement.

Stop the stack with `docker compose down` from `dev/`.

## Code layout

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

## Development

```sh
cargo test
cargo clippy --all-targets
```

## Not done yet

- One command that lays out a whole dashboard using Grafana's grid positions
- Dashboard template variables
- Loki and log panels, tables
