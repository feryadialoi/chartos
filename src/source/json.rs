//! Dashboards from JSON: a file, re-read on every refresh so a script can rewrite it, or
//! stdin (`-`), read once. Lets any program be charted without a new adapter.
//!
//! ```json
//! { "title": "Build times",
//!   "panels": [
//!     { "id": 1, "type": "timeseries", "title": "Duration", "unit": "s",
//!       "series": [ { "name": "main", "points": [[1765950000000, 41.2], [1765950060000, 39.8]] } ] },
//!     { "id": 2, "type": "stat", "title": "Queue", "series": [ { "name": "jobs", "value": 12 } ] },
//!     { "id": 3, "type": "histogram", "title": "Latency", "unit": "s",
//!       "buckets": { "0.1": 20, "0.5": 40, "1": 30, "+Inf": 10 } } ] }
//! ```
//!
//! A point is `[time, value]` (unix millis or an RFC 3339 string) or a bare value; bare
//! values are spaced one second apart ending now. `value` is one point at now.
//! `buckets` holds per-bucket counts by upper bound. A file with `series` or `buckets`
//! and no `panels` is one panel with id 1. The data decides the time range; `--from` and
//! `--to` are not applied.

use super::{Dashboard, Kind, Panel, Series, Source, now_millis};
use crate::histogram::parse_le;
use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::OnceLock;

#[derive(Default)]
pub struct Json {
    /// Stdin's document, read once; files are read on every call.
    stdin: OnceLock<Value>,
}

impl Json {
    fn load(&self, path: &str) -> Result<Value> {
        if path == "-" {
            if let Some(doc) = self.stdin.get() {
                return Ok(doc.clone());
            }
            let mut text = String::new();
            std::io::stdin().read_to_string(&mut text).context("read stdin")?;
            let doc: Value = serde_json::from_str(&text).context("parse JSON from stdin")?;
            return Ok(self.stdin.get_or_init(|| doc).clone());
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("read {path}"))?;
        serde_json::from_str(&text).with_context(|| format!("parse JSON in {path}"))
    }
}

/// The panels of a document: its `panels`, or the document itself as panel 1.
fn panels(doc: &Value) -> Vec<&Value> {
    match doc.get("panels").and_then(Value::as_array) {
        Some(list) => list.iter().collect(),
        None => vec![doc],
    }
}

fn panel_id(p: &Value, index: usize) -> u32 {
    p.get("id").and_then(Value::as_u64).map_or(index as u32 + 1, |id| id as u32)
}

fn parse_dashboard(path: &str, doc: &Value) -> Result<Dashboard> {
    if !doc.is_object() {
        bail!("{path}: expected a JSON object with `panels`, `series` or `buckets`");
    }
    let panels = panels(doc)
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let id = panel_id(p, i);
            let default = if p.get("buckets").is_some() { "histogram" } else { "timeseries" };
            let kind = Kind::from_name(p.get("type").and_then(Value::as_str).unwrap_or(default));
            let title = p.get("title").and_then(Value::as_str).map_or_else(|| format!("panel {id}"), str::to_string);
            let unit = p.get("unit").and_then(Value::as_str).map(str::to_string);
            Panel { id, kind, title, unit, query: serde_json::json!({ "path": path, "id": id }) }
        })
        .collect();
    // A one-panel document's `title` names the panel, so the dashboard is named by its source.
    let source = if path == "-" { "stdin" } else { path };
    let title = match doc.get("panels") {
        Some(_) => doc.get("title").and_then(Value::as_str).unwrap_or(source),
        None => source,
    };
    Ok(Dashboard { id: path.to_string(), title: title.to_string(), panels })
}

/// The series of one panel, with bare values and `value` given times ending at `now`.
fn parse_series(p: &Value, now: i64) -> Result<Vec<Series>> {
    if let Some(buckets) = p.get("buckets") {
        return buckets_series(buckets, now);
    }
    let list = p.get("series").and_then(Value::as_array).ok_or_else(|| anyhow!("panel has no `series` or `buckets`"))?;
    list.iter()
        .enumerate()
        .map(|(i, s)| {
            let name = s.get("name").and_then(Value::as_str).map_or_else(|| format!("series {}", i + 1), str::to_string);
            let labels = match s.get("labels") {
                Some(Value::Object(m)) => m
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string)))
                    .collect(),
                _ => BTreeMap::new(),
            };
            let points = match (s.get("points"), s.get("value")) {
                (Some(Value::Array(pts)), _) => points(pts, now).with_context(|| format!("series '{name}'"))?,
                (None, Some(v)) => vec![(now, number(v).with_context(|| format!("series '{name}' value"))?)],
                _ => bail!("series '{name}' has no `points` or `value`"),
            };
            Ok(Series { name, labels, points })
        })
        .collect()
}

fn points(pts: &[Value], now: i64) -> Result<Vec<(i64, f64)>> {
    let n = pts.len() as i64;
    let mut out = pts
        .iter()
        .enumerate()
        .map(|(i, p)| match p {
            Value::Array(pair) if pair.len() == 2 => Ok((time(&pair[0])?, number(&pair[1])?)),
            // Bare values: one second apart, the last one now.
            v => Ok((now - (n - 1 - i as i64) * 1000, number(v)?)),
        })
        .collect::<Result<Vec<_>>>()?;
    out.sort_by_key(|p| p.0);
    Ok(out)
}

fn time(v: &Value) -> Result<i64> {
    match v {
        Value::Number(n) => n.as_f64().map(|t| t as i64).ok_or_else(|| anyhow!("bad time {n}")),
        Value::String(s) => {
            super::claude::parse_rfc3339_millis(s).ok_or_else(|| anyhow!("bad time '{s}', use unix millis or RFC 3339"))
        }
        other => bail!("bad time {other}, use unix millis or RFC 3339"),
    }
}

fn number(v: &Value) -> Result<f64> {
    match v {
        Value::Number(n) => n.as_f64().ok_or_else(|| anyhow!("bad number {n}")),
        Value::String(s) => s.trim().parse().map_err(|_| anyhow!("bad number '{s}'")),
        other => bail!("bad number {other}"),
    }
}

/// `{ "0.1": 20, "+Inf": 3 }` or `[[0.1, 20], ["+Inf", 3]]` per-bucket counts as the
/// cumulative `le` series the histogram and heatmap views read.
fn buckets_series(b: &Value, now: i64) -> Result<Vec<Series>> {
    let pairs: Vec<(String, &Value)> = match b {
        Value::Object(m) => m.iter().map(|(k, v)| (k.clone(), v)).collect(),
        Value::Array(list) => list
            .iter()
            .map(|e| match e.as_array().map(Vec::as_slice) {
                Some([le, count]) => Ok((le.as_str().map_or_else(|| le.to_string(), str::to_string), count)),
                _ => bail!("a bucket is [upper bound, count]"),
            })
            .collect::<Result<_>>()?,
        _ => bail!("`buckets` is an object or a list of [upper bound, count]"),
    };
    let mut parsed = pairs
        .into_iter()
        .map(|(le, count)| Ok((parse_le(&le).ok_or_else(|| anyhow!("bad bucket bound '{le}'"))?, le, number(count)?)))
        .collect::<Result<Vec<_>>>()?;
    parsed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut cum = 0.0;
    Ok(parsed
        .into_iter()
        .map(|(_, le, count)| {
            cum += count;
            Series { name: le.clone(), labels: [("le".to_string(), le)].into(), points: vec![(now, cum)] }
        })
        .collect())
}

impl Source for Json {
    fn default_from(&self) -> &'static str {
        "now-30m"
    }

    fn dashboard(&self, id: &str) -> Result<Dashboard> {
        parse_dashboard(id, &self.load(id)?)
    }

    fn query(&mut self, panel: &Panel, _from: &str, _to: &str, _width: u32) -> Result<Vec<Series>> {
        let path = panel.query["path"].as_str().unwrap_or("-");
        let doc = self.load(path)?;
        let p = panels(&doc)
            .into_iter()
            .enumerate()
            .find(|(i, p)| panel_id(p, *i) == panel.id)
            .map(|(_, p)| p)
            .ok_or_else(|| anyhow!("{path} no longer has panel {}", panel.id))?;
        parse_series(p, now_millis()).with_context(|| format!("{path} panel {i}", i = panel.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn dashboard_and_series() {
        let doc = json!({ "title": "T", "panels": [
            { "id": 4, "type": "stat", "title": "Queue", "unit": "short", "series": [ { "name": "jobs", "value": 12 } ] },
            { "series": [ { "name": "a", "labels": { "host": "x" }, "points": [[2000, 1], ["1970-01-01T00:00:01Z", "3"]] } ] } ] });
        let d = parse_dashboard("f.json", &doc).unwrap();
        assert_eq!(d.title, "T");
        assert_eq!((d.panels[0].id, &d.panels[0].kind, d.panels[0].unit.as_deref()), (4, &Kind::Stat, Some("short")));
        assert_eq!((d.panels[1].id, &d.panels[1].kind, d.panels[1].title.as_str()), (2, &Kind::Timeseries, "panel 2"));
        let stat = parse_series(panels(&doc)[0], 9_000).unwrap();
        assert_eq!(stat[0].points, [(9_000, 12.0)]);
        let ts = parse_series(panels(&doc)[1], 9_000).unwrap();
        assert_eq!(ts[0].points, [(1_000, 3.0), (2_000, 1.0)], "sorted by time, RFC 3339 and string numbers read");
        assert_eq!(ts[0].labels["host"], "x");
    }

    #[test]
    fn bare_values_end_now() {
        let doc = json!({ "series": [ { "points": [1, 2, 3] } ] });
        let s = parse_series(&doc, 10_000).unwrap();
        assert_eq!(s[0].points, [(8_000, 1.0), (9_000, 2.0), (10_000, 3.0)]);
        assert_eq!(s[0].name, "series 1");
    }

    #[test]
    fn buckets_become_a_histogram() {
        let doc = json!({ "buckets": { "1": 30, "0.1": 20, "+Inf": 10 } });
        let d = parse_dashboard("-", &doc).unwrap();
        assert_eq!(d.panels[0].kind, Kind::Histogram);
        assert_eq!(d.title, "stdin");
        let h = crate::histogram::Histogram::from_series(&parse_series(&doc, 0).unwrap()).unwrap();
        let counts: Vec<f64> = h.buckets.iter().map(|b| b.count).collect();
        assert_eq!(counts, [20.0, 30.0, 10.0]);
        let list = json!({ "buckets": [[0.5, 2], ["+Inf", 1]] });
        assert_eq!(parse_series(&list, 0).unwrap().len(), 2);
    }

    #[test]
    fn errors_name_the_problem() {
        let e = parse_series(&json!({ "series": [ { "name": "x", "points": [[1, "abc"]] } ] }), 0).unwrap_err();
        assert!(format!("{e:#}").contains("series 'x'") && format!("{e:#}").contains("bad number"), "{e:#}");
        assert!(parse_series(&json!({ "title": "no data" }), 0).is_err());
        assert!(parse_dashboard("f", &json!([1, 2])).is_err());
    }

    #[test]
    fn file_is_reread_on_every_query() {
        let dir = std::env::temp_dir().join(format!("chartos-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.json");
        let path_s = path.to_str().unwrap();
        std::fs::write(&path, r#"{"series":[{"value":1}]}"#).unwrap();
        let mut src = Json::default();
        let panel = src.dashboard(path_s).unwrap().panels.remove(0);
        assert_eq!(src.query(&panel, "now-1h", "now", 100).unwrap()[0].last(), Some(1.0));
        std::fs::write(&path, r#"{"series":[{"value":2}]}"#).unwrap();
        assert_eq!(src.query(&panel, "now-1h", "now", 100).unwrap()[0].last(), Some(2.0));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
