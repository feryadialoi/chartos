//! Claude plan limits (the 5 hour session and the weekly window), as shown by
//! Claude Code's `/usage`. They are kept server side, so this asks the same
//! endpoint with the OAuth token Claude Code already stored. The token is only
//! read, never refreshed: refreshing would rotate it under Claude Code.

use super::{Series, now_millis};
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

const URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// Answers are reused this long so several panes do not hammer the endpoint.
const CACHE_MS: i64 = 60_000;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Window {
    pub utilization: f64,
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Limits {
    pub five_hour: Option<Window>,
    pub seven_day: Option<Window>,
}

#[derive(Deserialize)]
struct Credentials {
    #[serde(rename = "claudeAiOauth")]
    oauth: Option<OAuth>,
}

#[derive(Deserialize)]
struct OAuth {
    #[serde(rename = "accessToken")]
    access_token: String,
    #[serde(rename = "expiresAt")]
    expires_at: Option<i64>,
}

#[derive(Default)]
pub struct LimitsClient {
    last: Option<(i64, Limits)>,
    /// Samples taken while this process runs, per window, for the sparkline.
    history: BTreeMap<&'static str, Vec<(i64, f64)>>,
}

impl LimitsClient {
    /// `window` is `five_hour` or `seven_day`.
    pub fn series(&mut self, config_dir: &Path, window: &'static str) -> Result<Vec<Series>> {
        let now = now_millis();
        let limits = match &self.last {
            Some((at, l)) if now - at < CACHE_MS => l.clone(),
            _ => {
                let l = fetch(config_dir)?;
                self.last = Some((now, l.clone()));
                l
            }
        };
        let w = match window {
            "five_hour" => limits.five_hour,
            _ => limits.seven_day,
        }
        .with_context(|| format!("usage endpoint returned no {window} window"))?;
        let history = self.history.entry(window).or_default();
        history.push((now, w.utilization));
        let mut labels = BTreeMap::new();
        if let Some(reset) = w.resets_at.as_deref().and_then(parse_offset_millis) {
            labels.insert("caption".to_string(), format!("resets in {}", fmt_left(reset - now)));
        }
        Ok(vec![Series { name: window.into(), labels, points: history.clone() }])
    }
}

fn fetch(config_dir: &Path) -> Result<Limits> {
    let token = access_token(config_dir)?;
    let resp = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()?
        .get(URL)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("User-Agent", "chartos")
        .send()
        .with_context(|| format!("GET {URL}"))?;
    let status = resp.status();
    if !status.is_success() {
        bail!("GET {URL}: HTTP {status}");
    }
    resp.json().context("parse usage response")
}

/// Claude Code keeps credentials in `~/.claude/.credentials.json` on Linux and in
/// the macOS Keychain item `Claude Code-credentials`.
fn access_token(config_dir: &Path) -> Result<String> {
    let file = config_dir.join(".credentials.json");
    let raw = if file.is_file() {
        std::fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?
    } else if cfg!(target_os = "macos") {
        let out = std::process::Command::new("security")
            .args(["find-generic-password", "-s", "Claude Code-credentials", "-w"])
            .output()
            .context("run security")?;
        if !out.status.success() {
            bail!("no Claude Code login in the Keychain; run `claude` and log in");
        }
        String::from_utf8(out.stdout)?
    } else {
        bail!("no Claude Code credentials at {}", file.display());
    };
    let creds: Credentials = serde_json::from_str(raw.trim()).context("parse Claude Code credentials")?;
    let oauth = creds.oauth.context("Claude Code is not logged in with a Claude account")?;
    if oauth.expires_at.is_some_and(|e| e <= now_millis()) {
        bail!("Claude Code login token has expired; run `claude` once to refresh it");
    }
    Ok(oauth.access_token)
}

/// `2026-11-20T19:20:00.675018+00:00` (or `Z`) to unix millis.
fn parse_offset_millis(s: &str) -> Option<i64> {
    let (base, offset_min) = if let Some(b) = s.strip_suffix('Z') {
        (b, 0)
    } else {
        let at = s.rfind(['+', '-']).filter(|&i| i > 10)?;
        let (b, off) = s.split_at(at);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let (h, m) = off[1..].split_once(':')?;
        (b, sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?))
    };
    // Keep at most millisecond precision for the shared parser.
    let base = match base.split_once('.') {
        Some((head, frac)) => format!("{head}.{}Z", &frac[..frac.len().min(3)]),
        None => format!("{base}Z"),
    };
    Some(super::claude::parse_rfc3339_millis(&base)? - offset_min * 60_000)
}

/// "2h 10m", "3d 4h", "45m".
fn fmt_left(ms: i64) -> String {
    let m = (ms.max(0) + 59_999) / 60_000;
    match m {
        m if m >= 24 * 60 => format!("{}d {}h", m / (24 * 60), m % (24 * 60) / 60),
        m if m >= 60 => format!("{}h {}m", m / 60, m % 60),
        m => format!("{m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_usage_response() {
        let body = r#"{"five_hour":{"utilization":2.0,"resets_at":"2026-11-20T19:20:00.675018+00:00","limit_dollars":null},
            "seven_day":{"utilization":45.0,"resets_at":"2026-11-22T19:00:00.675041+00:00"},"seven_day_opus":null}"#;
        let l: Limits = serde_json::from_str(body).unwrap();
        assert_eq!(l.five_hour.unwrap().utilization, 2.0);
        assert_eq!(l.seven_day.unwrap().utilization, 45.0);
    }

    #[test]
    fn reset_times() {
        assert_eq!(parse_offset_millis("1970-01-01T00:00:01.5+00:00"), Some(1_500));
        assert_eq!(parse_offset_millis("1970-01-01T07:00:00+07:00"), Some(0));
        assert_eq!(parse_offset_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(fmt_left(45 * 60_000), "45m");
        assert_eq!(fmt_left(130 * 60_000), "2h 10m");
        assert_eq!(fmt_left((2 * 24 * 60 + 4 * 60) * 60_000), "2d 4h");
    }
}
