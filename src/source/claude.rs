//! Claude Code usage, read from the session transcripts under `~/.claude/projects`.
//! Every assistant response in a transcript carries the API `usage` block; this
//! adapter sums those into one built-in dashboard, `usage`. The plan limit
//! panels come from the server instead; see `claude_limits`.

use super::claude_limits::LimitsClient;
use super::{Dashboard, Kind, Panel, Series, Source, now_millis, parse_time};
use anyhow::{Result, bail};
use serde::Deserialize;
use serde_json::json;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DASHBOARD: &str = "usage";

/// Upper bounds for the output-tokens-per-response histogram.
const OUTPUT_BOUNDS: [f64; 7] = [100.0, 300.0, 1_000.0, 3_000.0, 10_000.0, 30_000.0, f64::INFINITY];

/// One assistant response.
#[derive(Debug, Clone, PartialEq)]
struct Usage {
    at: i64,
    /// API message id; a response is logged once per content block, so it repeats.
    id: String,
    model: String,
    input: f64,
    output: f64,
    cache_read: f64,
    cache_write: f64,
}

impl Usage {
    fn total(&self) -> f64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

struct CachedFile {
    modified: SystemTime,
    len: u64,
    usage: Vec<Usage>,
}

pub struct Claude {
    config_dir: PathBuf,
    projects: PathBuf,
    limits: LimitsClient,
    /// Parsed transcripts, re-read only when their size or mtime changes.
    cache: HashMap<PathBuf, CachedFile>,
}

impl Claude {
    /// `config_dir` is Claude Code's config directory, `~/.claude` by default.
    pub fn new(config_dir: &Path) -> Self {
        Self {
            config_dir: config_dir.to_path_buf(),
            projects: config_dir.join("projects"),
            limits: LimitsClient::default(),
            cache: HashMap::new(),
        }
    }

    /// Every response in `from..=to`, once each, oldest first.
    fn usage(&mut self, from: i64, to: i64) -> Result<Vec<Usage>> {
        if !self.projects.is_dir() {
            bail!("no Claude Code transcripts at {}", self.projects.display());
        }
        let mut files = vec![];
        collect_jsonl(&self.projects, &mut files);
        let from_time = UNIX_EPOCH + std::time::Duration::from_millis(from.max(0) as u64);
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = vec![];
        for path in files {
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let Ok(modified) = meta.modified() else { continue };
            // A transcript last written before the range holds nothing inside it.
            if modified < from_time {
                continue;
            }
            let fresh = self.cache.get(&path).is_some_and(|c| c.modified == modified && c.len == meta.len());
            if !fresh {
                let usage = read_transcript(&path);
                self.cache.insert(path.clone(), CachedFile { modified, len: meta.len(), usage });
            }
            for u in &self.cache[&path].usage {
                if u.at >= from && u.at <= to && seen.insert(u.id.clone()) {
                    out.push(u.clone());
                }
            }
        }
        out.sort_by_key(|u| u.at);
        Ok(out)
    }
}

fn collect_jsonl(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => collect_jsonl(&path, out),
            Ok(t) if t.is_file() && path.extension().is_some_and(|e| e == "jsonl") => out.push(path),
            _ => {}
        }
    }
}

#[derive(Deserialize)]
struct RawLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    timestamp: Option<String>,
    message: Option<RawMessage>,
}

#[derive(Deserialize)]
struct RawMessage {
    id: Option<String>,
    model: Option<String>,
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
}

fn read_transcript(path: &Path) -> Vec<Usage> {
    let Ok(file) = std::fs::File::open(path) else { return vec![] };
    BufReader::new(file).lines().map_while(Result::ok).filter_map(|l| parse_line(&l)).collect()
}

fn parse_line(line: &str) -> Option<Usage> {
    // Most lines are tool results and user turns; skip them before parsing.
    if !line.contains("\"usage\"") {
        return None;
    }
    let raw: RawLine = serde_json::from_str(line).ok()?;
    if raw.kind.as_deref() != Some("assistant") {
        return None;
    }
    let msg = raw.message?;
    let model = msg.model?;
    // Locally generated messages (`<synthetic>`) never reached the API.
    if model.starts_with('<') {
        return None;
    }
    let u = msg.usage?;
    Some(Usage {
        at: parse_rfc3339_millis(&raw.timestamp?)?,
        id: msg.id?,
        model,
        input: u.input_tokens as f64,
        output: u.output_tokens as f64,
        cache_read: u.cache_read_input_tokens as f64,
        cache_write: u.cache_creation_input_tokens as f64,
    })
}

/// `2026-11-20T14:24:51.025Z` to unix millis. Only the UTC `Z` form Claude Code writes.
pub(super) fn parse_rfc3339_millis(s: &str) -> Option<i64> {
    let s = s.strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let (hms, frac) = time.split_once('.').unwrap_or((time, "0"));
    let mut t = hms.splitn(3, ':').map(|p| p.parse::<i64>().ok());
    let (hh, mm, ss) = (t.next()??, t.next()??, t.next()??);
    let millis: i64 = format!("{frac:0<3}")[..3].parse().ok()?;
    // Days from civil date, Howard Hinnant's algorithm.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + hh * 3600 + mm * 60 + ss) * 1000) + millis)
}

/// Time buckets for `from..=to`: at least one minute wide, about `width` of them.
struct Buckets {
    from: i64,
    step: i64,
    n: usize,
}

impl Buckets {
    fn new(from: i64, to: i64, width: u32) -> Self {
        let span = (to - from).max(1);
        let ceil = |a: i64, b: i64| (a + b - 1) / b;
        let step = ceil((span / i64::from(width.max(1))).max(60_000), 60_000) * 60_000;
        Self { from, step, n: ceil(span, step) as usize }
    }

    fn index(&self, at: i64) -> usize {
        (((at - self.from) / self.step) as usize).min(self.n - 1)
    }

    fn time(&self, i: usize) -> i64 {
        self.from + i as i64 * self.step
    }

    /// Sums `value` per bucket, one point per bucket including empty ones.
    fn sum(&self, usage: &[&Usage], value: impl Fn(&Usage) -> f64) -> Vec<(i64, f64)> {
        let mut sums = vec![0.0; self.n];
        for u in usage {
            sums[self.index(u.at)] += value(u);
        }
        sums.into_iter().enumerate().map(|(i, v)| (self.time(i), v)).collect()
    }
}

fn series(name: &str, points: Vec<(i64, f64)>) -> Series {
    Series { name: name.into(), labels: BTreeMap::new(), points }
}

fn running_total(mut points: Vec<(i64, f64)>) -> Vec<(i64, f64)> {
    let mut acc = 0.0;
    for p in &mut points {
        acc += p.1;
        p.1 = acc;
    }
    points
}

fn le_label(bound: f64) -> String {
    if bound.is_infinite() { "+Inf".into() } else { bound.to_string() }
}

/// One series per output-token bound, cumulative across bounds like Prometheus `le` buckets.
fn output_buckets(usage: &[Usage], buckets: Option<&Buckets>, at: i64) -> Vec<Series> {
    OUTPUT_BOUNDS
        .iter()
        .map(|&bound| {
            let within: Vec<&Usage> = usage.iter().filter(|u| u.output <= bound).collect();
            let points = match buckets {
                Some(b) => b.sum(&within, |_| 1.0),
                None => vec![(at, within.len() as f64)],
            };
            Series { name: le_label(bound), labels: BTreeMap::from([("le".into(), le_label(bound))]), points }
        })
        .collect()
}

fn build(metric: &str, usage: &[Usage], b: &Buckets, to: i64) -> Result<Vec<Series>> {
    let all: Vec<&Usage> = usage.iter().collect();
    Ok(match metric {
        "tokens" => vec![series("tokens", running_total(b.sum(&all, Usage::total)))],
        "responses" => vec![series("responses", running_total(b.sum(&all, |_| 1.0)))],
        "tokens_by_type" => vec![
            series("cache read", b.sum(&all, |u| u.cache_read)),
            series("cache write", b.sum(&all, |u| u.cache_write)),
            series("input", b.sum(&all, |u| u.input)),
            series("output", b.sum(&all, |u| u.output)),
        ],
        "output_by_model" => {
            let mut totals: BTreeMap<&str, f64> = BTreeMap::new();
            for u in usage {
                *totals.entry(&u.model).or_default() += u.output;
            }
            let mut models: Vec<(&str, f64)> = totals.into_iter().collect();
            models.sort_by(|a, b| b.1.total_cmp(&a.1));
            models
                .into_iter()
                .map(|(model, _)| {
                    let mine: Vec<&Usage> = usage.iter().filter(|u| u.model == model).collect();
                    series(model, b.sum(&mine, |u| u.output))
                })
                .collect()
        }
        "output_histogram" => output_buckets(usage, None, to),
        "output_heatmap" => output_buckets(usage, Some(b), to),
        other => bail!("unknown Claude usage metric '{other}'"),
    })
}

impl Source for Claude {
    fn default_from(&self) -> &'static str {
        "now-24h"
    }

    fn dashboard(&self, id: &str) -> Result<Dashboard> {
        if id != DASHBOARD {
            bail!("the claude source has one dashboard, '{DASHBOARD}', not '{id}'");
        }
        let panel = |id, kind, title: &str, metric: &str| Panel {
            id,
            kind,
            title: title.into(),
            unit: Some("short".into()),
            query: json!({ "metric": metric }),
        };
        Ok(Dashboard {
            id: DASHBOARD.into(),
            title: "Claude Code usage".into(),
            panels: vec![
                panel(1, Kind::Stat, "Tokens, cache included", "tokens"),
                panel(2, Kind::Stat, "Responses", "responses"),
                panel(3, Kind::Timeseries, "Tokens by type", "tokens_by_type"),
                panel(4, Kind::Timeseries, "Output tokens by model", "output_by_model"),
                panel(5, Kind::Histogram, "Output tokens per response", "output_histogram"),
                panel(6, Kind::Heatmap, "Output tokens per response over time", "output_heatmap"),
                Panel { unit: Some("percent".into()), ..panel(7, Kind::Stat, "5 hour limit", "limit_five_hour") },
                Panel { unit: Some("percent".into()), ..panel(8, Kind::Stat, "Weekly limit", "limit_seven_day") },
            ],
        })
    }

    fn query(&mut self, panel: &Panel, from: &str, to: &str, width: u32) -> Result<Vec<Series>> {
        let now = now_millis();
        let (from, to) = (parse_time(from, now)?, parse_time(to, now)?);
        if from >= to {
            bail!("empty time range");
        }
        let metric = panel.query["metric"].as_str().unwrap_or_default().to_string();
        match metric.as_str() {
            "limit_five_hour" => return self.limits.series(&self.config_dir, "five_hour"),
            "limit_seven_day" => return self.limits.series(&self.config_dir, "seven_day"),
            _ => {}
        }
        let usage = self.usage(from, to)?;
        build(&metric, &usage, &Buckets::new(from, to, width), to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: &str = r#"{"type":"assistant","timestamp":"2026-11-20T14:24:51.025Z","message":{"id":"msg_1","model":"claude-opus-5-5","role":"assistant","content":[{"type":"text","text":"hi"}],"usage":{"input_tokens":2,"cache_creation_input_tokens":48284,"cache_read_input_tokens":24998,"output_tokens":257}}}"#;

    fn u(at: i64, id: &str, model: &str, output: f64) -> Usage {
        Usage { at, id: id.into(), model: model.into(), input: 1.0, output, cache_read: 10.0, cache_write: 0.0 }
    }

    #[test]
    fn parses_assistant_usage() {
        let got = parse_line(LINE).unwrap();
        assert_eq!(got.id, "msg_1");
        assert_eq!(got.model, "claude-opus-5-5");
        assert_eq!((got.input, got.output, got.cache_read, got.cache_write), (2.0, 257.0, 24998.0, 48284.0));
        assert_eq!(got.at, 1_795_184_691_025);
    }

    #[test]
    fn skips_non_api_lines() {
        assert!(parse_line(&LINE.replace("claude-opus-5-5", "<synthetic>")).is_none());
        assert!(parse_line(&LINE.replace(r#""type":"assistant""#, r#""type":"user""#)).is_none());
        assert!(parse_line(r#"{"type":"user","message":{"content":"x"}}"#).is_none());
    }

    #[test]
    fn rfc3339() {
        assert_eq!(parse_rfc3339_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_millis("2000-03-01T00:00:01.5Z"), Some(951_868_801_500));
        assert_eq!(parse_rfc3339_millis("2026-11-20T14:24:51+07:00"), None);
    }

    #[test]
    fn reads_tree_once_per_response() {
        let dir = std::env::temp_dir().join(format!("chartos-claude-{}", std::process::id()));
        let sub = dir.join("projects/p/session/subagents");
        std::fs::create_dir_all(&sub).unwrap();
        // The same response logged twice (one line per content block) and once more in a subagent file.
        std::fs::write(dir.join("projects/p/s.jsonl"), format!("{LINE}\n{LINE}\nnot json\n")).unwrap();
        std::fs::write(sub.join("a.jsonl"), format!("{LINE}\n{}\n", LINE.replace("msg_1", "msg_2"))).unwrap();
        let mut c = Claude::new(&dir);
        let usage = c.usage(0, i64::MAX).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let ids: Vec<&str> = usage.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"msg_1") && ids.contains(&"msg_2"));
    }

    #[test]
    fn buckets_cover_range() {
        let b = Buckets::new(0, 3_600_000, 30);
        assert_eq!((b.step, b.n), (120_000, 30));
        assert_eq!(b.index(3_600_000), 29);
        // Never narrower than a minute.
        assert_eq!(Buckets::new(0, 600_000, 200).step, 60_000);
    }

    #[test]
    fn builds_panels() {
        let usage = vec![u(0, "a", "opus", 50.0), u(60_000, "b", "haiku", 500.0), u(61_000, "c", "opus", 5_000.0)];
        let b = Buckets::new(0, 120_000, 200);
        let tokens = build("tokens", &usage, &b, 120_000).unwrap();
        assert_eq!(tokens[0].last(), Some(50.0 + 500.0 + 5_000.0 + 3.0 * 11.0));
        let by_model = build("output_by_model", &usage, &b, 120_000).unwrap();
        assert_eq!(by_model.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["opus", "haiku"]);
        let hist = build("output_histogram", &usage, &b, 120_000).unwrap();
        let cum: Vec<f64> = hist.iter().map(|s| s.last().unwrap()).collect();
        assert_eq!(cum, [1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 3.0]);
        assert!(build("nope", &usage, &b, 0).is_err());
    }
}
