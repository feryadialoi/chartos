---
name: chartos
description: Draw dashboard panels as true color charts in the terminal with the chartos CLI, from Grafana, Claude Code token usage, or JSON written by any program or script. Use when the user wants to look at a Grafana panel, histogram, heatmap, stat or time series from the terminal, check latency percentiles (p50, p95, p99) of a Prometheus histogram, list the panels of a Grafana dashboard, chart Claude Code token usage or limits, chart numbers you or a script produced (benchmarks, build times, counts) without writing a plotting program, or snapshot a panel into a terminal pane while debugging.
---

# chartos

`chartos` draws histograms, heatmaps, stats and time series in the terminal with 24-bit color, as text or as pixels (kitty graphics protocol). The data comes from a source:

| `--source` | Dashboard argument | Data |
|---|---|---|
| `grafana` (default) | dashboard uid | each panel's queries run through Grafana, so any Grafana datasource works |
| `claude` | `usage` | Claude Code token usage from local transcripts, 5 hour and weekly limits |
| `json` | file path, or `-` for stdin | numbers from any program; the file is read again on every refresh |

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/feryadialoi/chartos/main/install.sh | sh
```

Installs a prebuilt binary for macOS or Linux; no Rust needed. Check with `command -v chartos` before installing. `chartos update` installs the latest version (`--check` only reports), `chartos uninstall` removes it and its skills; run either only when the user asks.

## Options

| Option | Environment | Default |
|---|---|---|
| `--source grafana\|claude\|json` | `CHARTOS_SOURCE` | `grafana` |
| `--url` | `GRAFANA_URL` | `http://localhost:3000` |
| `--token` | `GRAFANA_TOKEN` | none |
| `--token-file PATH` | | none |
| `--theme auto\|dark\|light` | `CHARTOS_THEME` | `auto` (asks the terminal for its background) |
| `--render auto\|kitty\|text` | `CHARTOS_RENDER` | `auto` (pixel charts when the terminal supports the kitty graphics protocol) |

`--url` and the token are for the Grafana source only. The token is a Grafana service account token; the Viewer role is enough. Prefer `--token-file` or `GRAFANA_TOKEN` over `--token` so the token stays out of shell history and process lists. Never print the token.

## Commands

```sh
chartos panels <dashboard-uid>                 # list panels: id, type, title
chartos panel <dashboard-uid> <panel-id>       # live view, refreshes every 10s
    --from now-30m   --to now                  # any Grafana time string
    --refresh 10s                              # ms, s, m or h
    --once                                     # draw one frame and exit
```

The dashboard uid is the part of the Grafana URL after `/d/`: `https://grafana.example.com/d/abc123/my-dashboard` has uid `abc123`.

## How to use it as an agent

1. Find the panel: `chartos panels <uid>`. Pick the id by title and type.
2. chartos needs a real terminal. Every draw, `--once` included, fails with `chartos draws to a terminal; stdout is not one` when stdout is a pipe or a non-interactive agent shell.
3. Run it in a separate terminal pane and read that pane's screen. In Rex, open a pane beside your own, then capture it:

```sh
rex split -s "$REX_SESSION" -b "$REX_BLOCK" --focus=false --keep-open --label chartos \
  -- chartos --token-file ~/.grafana-token panel abc123 5 --refresh 5s
rex capture -b <new block id>
```

The live view waits for `q`, so never run it in your own foreground shell. In the live view, `r` refreshes and `t` switches between dark and light colors; if the user changes the terminal theme while a pane is open, send `t` to that pane (for example `rex send-key -b <id> t`). Use `--once` only in a pane the user is looking at, when one frame is enough.

Pixel charts are images, so `rex capture` shows placeholder characters where the chart is; the title, footer, counts and axis labels are still text. Pass `--render text` when you need to read the chart itself from a capture. In the live view `g` switches between pixel and text charts.

Read the footer of histogram panels for the numbers: `n=17k ▲ p50 149ms ▲ p95 2.05s ▲ p99 4.27s`. Report those values exactly; do not estimate from bar heights.

## Charting your own numbers (`--source json`)

Write the numbers as JSON and point chartos at the file. Use this instead of writing a plotting script.

```json
{ "title": "Benchmarks",
  "panels": [
    { "id": 1, "type": "timeseries", "title": "Build time", "unit": "s",
      "series": [ { "name": "main", "points": [["2026-12-17T09:00:00Z", 41.2], ["2026-12-17T10:00:00Z", 39.8]] } ] },
    { "id": 2, "type": "stat", "title": "Failing tests", "series": [ { "name": "failing", "value": 3 } ] },
    { "id": 3, "type": "histogram", "title": "Request latency", "unit": "s",
      "buckets": { "0.1": 20, "0.5": 40, "1": 30, "+Inf": 10 } } ] }
```

```sh
chartos --source json panels /tmp/bench.json
chartos --source json panel /tmp/bench.json 3 --once
echo '{"series": [{"name": "rps", "points": [12, 15, 14, 20]}]}' | chartos --source json panel - 1
```

- `type`: `timeseries` (default), `stat`, `histogram` (default when `buckets` is given) or `heatmap`.
- A point is `[time, value]` with time in unix millis or RFC 3339, or a bare value (one second apart, ending now). `"value": 3` is one point at now.
- `buckets`: count per bucket by upper bound, not cumulative. For a heatmap, give series labelled `le` with cumulative counts over time, like Prometheus.
- `unit`: `s`, `percent`, `reqps`, `short`, or none.
- A document with only `series` or `buckets` (no `panels`) is panel 1.
- The data sets the time range; `--from` and `--to` do nothing here.
- For live data, keep rewriting the file (write a temporary file, then rename it) and run the live view; it reads the file again at each `--refresh`. Stdin is read once.
- An error names the series and the bad value, for example `series 'x': bad number 'abc'`.

## Panel types

| Grafana type | Drawn as |
|---|---|
| `bargauge`, `histogram` | bars from Prometheus `le` buckets with p50, p95, p99 markers |
| `heatmap` | time by bucket grid |
| `stat`, `gauge` | large digits with a sparkline |
| `timeseries`, `graph` | braille line chart with legend |

Anything else shows "not supported yet": tell the user, do not guess the data. With `--source json`, Grafana's names (`graph`, `gauge`, `bargauge`) work as well.

Histogram and heatmap panels need classic bucket queries, for example `sum by (le) (increase(x_bucket[5m]))`. Quantiles use the same interpolation as PromQL `histogram_quantile`.

## Errors

| Message | Meaning |
|---|---|
| `no token: set GRAFANA_TOKEN, --token or --token-file` | grafana source with no credentials |
| `parse JSON in PATH` | the json file is not valid JSON |
| `panel has no \`series\` or \`buckets\`` | a json panel without data |
| `dashboard X has no panel N` | wrong id; run `chartos panels X` |
| HTTP 401 / 403 | token invalid or lacks access to that dashboard |
| connection refused | wrong `--url`, or Grafana is down |

Colors are 24-bit when `COLORTERM` is `truecolor` or `24bit`, otherwise mapped to 256 colors.
