//! Data sources. Each adapter turns its own backend into dashboards of panels
//! and answers panel queries with plain numeric series; the views never see
//! where the numbers came from.

pub mod claude;
pub mod claude_limits;
pub mod grafana;
pub mod json;

use anyhow::{Result, bail};
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// One numeric series.
#[derive(Debug, Clone, PartialEq)]
pub struct Series {
    pub name: String,
    pub labels: BTreeMap<String, String>,
    /// (unix millis, value); null values are dropped.
    pub points: Vec<(i64, f64)>,
}

impl Series {
    pub fn last(&self) -> Option<f64> {
        self.points.last().map(|p| p.1)
    }
}

/// How a panel is drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Stat,
    Timeseries,
    /// Cumulative `le` buckets, latest value per bucket.
    Histogram,
    /// Cumulative `le` buckets over time.
    Heatmap,
    /// A panel type ChartOS cannot draw; holds the source's own name for it.
    Other(String),
}

impl Kind {
    /// The kind for a panel type name, Grafana's names included.
    pub fn from_name(name: &str) -> Kind {
        match name {
            "bargauge" | "histogram" => Kind::Histogram,
            "heatmap" => Kind::Heatmap,
            "stat" | "gauge" => Kind::Stat,
            "timeseries" | "graph" => Kind::Timeseries,
            other => Kind::Other(other.to_string()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Kind::Stat => "stat",
            Kind::Timeseries => "timeseries",
            Kind::Histogram => "histogram",
            Kind::Heatmap => "heatmap",
            Kind::Other(name) => name,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Dashboard {
    pub id: String,
    pub title: String,
    pub panels: Vec<Panel>,
}

#[derive(Debug, Clone)]
pub struct Panel {
    pub id: u32,
    pub kind: Kind,
    pub title: String,
    pub unit: Option<String>,
    /// Owned by the adapter that built the panel; sent back to it on every query.
    pub query: Value,
}

/// A backend ChartOS can draw from.
pub trait Source: Send {
    /// Time range start used when the user passes no `--from`.
    fn default_from(&self) -> &'static str;
    fn dashboard(&self, id: &str) -> Result<Dashboard>;
    /// Runs the panel's query over `from`..`to` (`now`, `now-30m`, or unix millis).
    /// `width` is roughly how many points the view can show.
    fn query(&mut self, panel: &Panel, from: &str, to: &str, width: u32) -> Result<Vec<Series>>;
}

pub fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Resolves `now`, `now-<n><s|m|h|d|w>` or unix millis against `now`.
pub fn parse_time(s: &str, now: i64) -> Result<i64> {
    if let Ok(ms) = s.parse::<i64>() {
        return Ok(ms);
    }
    let Some(rest) = s.strip_prefix("now") else { bail!("bad time '{s}', use now, now-30m or unix millis") };
    if rest.is_empty() {
        return Ok(now);
    }
    let Some(ago) = rest.strip_prefix('-') else { bail!("bad time '{s}', use now, now-30m or unix millis") };
    let split = ago.find(|c: char| !c.is_ascii_digit()).unwrap_or(ago.len());
    let (num, unit) = ago.split_at(split);
    let n: i64 = num.parse().map_err(|_| anyhow::anyhow!("bad time '{s}'"))?;
    let secs = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        "w" => 7 * 86_400,
        _ => bail!("bad time unit in '{s}', use s, m, h, d or w"),
    };
    Ok(now - n * secs * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_times() {
        assert_eq!(parse_time("now", 1_000_000).unwrap(), 1_000_000);
        assert_eq!(parse_time("now-30m", 10_000_000).unwrap(), 10_000_000 - 1_800_000);
        assert_eq!(parse_time("now-7d", 0).unwrap(), -7 * 86_400_000);
        assert_eq!(parse_time("1700000000000", 0).unwrap(), 1_700_000_000_000);
        assert!(parse_time("yesterday", 0).is_err());
        assert!(parse_time("now-3y", 0).is_err());
    }
}
