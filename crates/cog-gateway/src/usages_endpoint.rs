//! Upstream `/usages` as a candidate five-hour-window ruler.
//!
//! The endpoint is experimental evidence, not a contract: parsing keeps every
//! absent / empty / unparseable field as `None` with a named reason, never as
//! zero or a default.
//!
//! What the endpoint publishes is a **quota reading**, not a token capacity:
//! measured live (Kimi, 2026-12-24) it answers `limit: "100"`, `used: "17"`,
//! `remaining: "83"` — percentages of the window on a 100-point scale. A
//! percentage of a window does not say how many tokens the window holds, so
//! this module never turns a percentage reading into a token capacity; the
//! capacity keeps coming from the ledger's measured burn. The endpoint
//! contributes only what it does state: the window length and the reset
//! instant, as a boundary observation whose provenance is `usages_endpoint_measured`.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

// cap: fixed — 每次探测是带凭据的上游 GET；同一上游每分钟最多一次，避免把配额探针变成持续流量
const PROBE_MIN_INTERVAL: Duration = Duration::from_secs(60);

fn last_probes() -> &'static Mutex<HashMap<String, Instant>> {
    static LAST: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(HashMap::new()))
}

fn should_probe(key: &str, now: Instant) -> bool {
    let mut map = last_probes()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    match map.get(key) {
        Some(last) if now.duration_since(*last) < PROBE_MIN_INTERVAL => false,
        _ => {
            map.insert(key.to_string(), now);
            true
        }
    }
}

/// Which unit a quota triple (`limit`, `used`, `remaining`) is denominated in.
///
/// The endpoint does not send a unit field. A 100-point limit is the
/// percentage scale: `limit: "100"` means "100%", `used: "17"` means "17% of
/// the window", `remaining: "83"` means "83% left". Any other limit is read as
/// a token count. Only [`QuotaScale::Tokens`] may ever be turned into a token
/// capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QuotaScale {
    #[default]
    Unstated,
    Percent,
    Tokens,
}

/// Whether a parsed quota triple is percentages or token counts.
///
/// A triple whose limit is 100 and whose readings stay within 0..=100 is the
/// percentage scale; a limit anywhere else is a token count. `limit: "100"`
/// with `used: 17`, `remaining: 83` is the live shape (Kimi): treating 100 as
/// 100 tokens overwrites a measured multi-million-token window with a
/// capacity no job could ever fit under.
pub fn classify_quota_scale(
    limit: Option<u64>,
    used: Option<u64>,
    remaining: Option<u64>,
) -> QuotaScale {
    let Some(limit) = limit else {
        return QuotaScale::Unstated;
    };
    let within_percent = |value: Option<u64>| value.is_none_or(|v| v <= 100);
    if limit == 100 && within_percent(used) && within_percent(remaining) {
        QuotaScale::Percent
    } else {
        QuotaScale::Tokens
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsagesRuler {
    pub window_secs: Option<u64>,
    pub limit: Option<u64>,
    pub used: Option<u64>,
    pub remaining: Option<u64>,
    pub reset_unix: Option<i64>,
    pub scale: QuotaScale,
    pub weekly_limit: Option<u64>,
    pub weekly_used: Option<u64>,
    pub weekly_remaining: Option<u64>,
    pub weekly_reset_unix: Option<i64>,
    pub weekly_scale: QuotaScale,
    pub issues: Vec<&'static str>,
}

impl UsagesRuler {
    /// Token capacity the upstream stated, only when its numbers are token
    /// counts. Percentage readings return `None`: 100% is not 100 tokens, and
    /// an unknown scale states no token count either.
    pub fn token_capacity(&self) -> Option<u64> {
        match self.scale {
            QuotaScale::Tokens => self.limit,
            QuotaScale::Percent | QuotaScale::Unstated => None,
        }
    }

    /// The boundary evidence this reading carries: window length and reset
    /// instant, both present. This is what pacing may use from `/usages`;
    /// capacity is measured from the ledger, never taken from here.
    pub fn boundary_evidence(&self) -> Option<(u64, i64)> {
        let window_secs = self.window_secs?;
        let reset = self.reset_unix?;
        (window_secs > 0 && reset > 0).then_some((window_secs, reset))
    }
}

fn get<'a>(obj: &'a Value, names: &[&str]) -> Option<&'a Value> {
    let map = obj.as_object()?;
    for name in names {
        if let Some(value) = map.get(*name) {
            if !value.is_null() {
                return Some(value);
            }
        }
    }
    None
}

fn positive_u64(
    value: Option<&Value>,
    issue: &'static str,
    issues: &mut Vec<&'static str>,
) -> Option<u64> {
    let value = value?;
    let parsed = match value {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                trimmed.parse::<u64>().ok()
            }
        }
        _ => None,
    };
    if parsed == Some(0) || parsed.is_none() {
        issues.push(issue);
        None
    } else {
        parsed
    }
}

fn parse_reset(
    value: Option<&Value>,
    issue: &'static str,
    issues: &mut Vec<&'static str>,
) -> Option<i64> {
    let value = value?;
    let Some(raw) = value.as_str() else {
        issues.push(issue);
        return None;
    };
    let raw = raw.trim();
    if raw.is_empty() {
        issues.push(issue);
        return None;
    }
    match DateTime::parse_from_rfc3339(raw) {
        Ok(at) => Some(at.with_timezone(&Utc).timestamp()),
        Err(_) => {
            issues.push(issue);
            None
        }
    }
}

fn window_secs_from(obj: &Value, issues: &mut Vec<&'static str>) -> Option<u64> {
    let window = get(obj, &["window"])?;
    let duration = positive_u64(get(window, &["duration"]), "duration_unparseable", issues)?;
    let unit_val = get(window, &["timeUnit", "time_unit"]);
    let unit = match unit_val.and_then(Value::as_str) {
        Some(u) if !u.trim().is_empty() => u.trim(),
        _ => {
            issues.push("time_unit_missing");
            return None;
        }
    };
    let mult = match unit {
        "TIME_UNIT_SECOND" => 1,
        "TIME_UNIT_MINUTE" => 60,
        "TIME_UNIT_HOUR" => 3600,
        "TIME_UNIT_DAY" => 86400,
        _ => {
            issues.push("time_unit_unknown");
            return None;
        }
    };
    duration.checked_mul(mult)
}

fn parse_detail(obj: &Value, out: &mut UsagesRuler) {
    let Some(detail) = get(obj, &["detail"]) else {
        return;
    };
    out.limit = positive_u64(
        get(detail, &["limit"]),
        "limit_unparseable",
        &mut out.issues,
    );
    out.used = positive_u64(get(detail, &["used"]), "used_unparseable", &mut out.issues);
    out.remaining = positive_u64(
        get(detail, &["remaining"]),
        "remaining_unparseable",
        &mut out.issues,
    );
    out.reset_unix = parse_reset(
        get(detail, &["resetTime", "resetAt", "reset_at", "reset_time"]),
        "reset_unparseable",
        &mut out.issues,
    );
    out.scale = classify_quota_scale(out.limit, out.used, out.remaining);
}

pub fn parse_usages(body: &str) -> UsagesRuler {
    let mut out = UsagesRuler::default();
    let Ok(root) = serde_json::from_str::<Value>(body) else {
        out.issues.push("body_unparseable");
        return out;
    };
    if root.as_object().is_none() {
        out.issues.push("body_not_object");
        return out;
    }
    let entry = get(&root, &["limits"])
        .and_then(Value::as_array)
        .and_then(|limits| limits.first())
        .unwrap_or(&root);
    out.window_secs = window_secs_from(entry, &mut out.issues);
    parse_detail(entry, &mut out);
    if let Some(usage) = get(&root, &["usage"]) {
        out.weekly_limit = positive_u64(
            get(usage, &["limit"]),
            "weekly_limit_unparseable",
            &mut out.issues,
        );
        out.weekly_used = positive_u64(
            get(usage, &["used"]),
            "weekly_used_unparseable",
            &mut out.issues,
        );
        out.weekly_remaining = positive_u64(
            get(usage, &["remaining"]),
            "weekly_remaining_unparseable",
            &mut out.issues,
        );
        out.weekly_reset_unix = parse_reset(
            get(usage, &["resetTime", "resetAt", "reset_at", "reset_time"]),
            "weekly_reset_unparseable",
            &mut out.issues,
        );
        out.weekly_scale =
            classify_quota_scale(out.weekly_limit, out.weekly_used, out.weekly_remaining);
    }
    out
}

fn last_evidences() -> &'static Mutex<HashMap<String, (u64, i64)>> {
    static LAST: OnceLock<Mutex<HashMap<String, (u64, i64)>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The boundary evidence last fetched for `key` (window length, reset unix).
///
/// `probe` is rate-limited to one request per minute, but pacing runs every
/// beat: the last successful reading is what fills the beats in between. A
/// reset instant that has already passed is filtered by the caller's
/// plausibility window, and a process restart simply re-probes.
pub fn latest_evidence(key: &str) -> Option<(u64, i64)> {
    last_evidences()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(key)
        .copied()
}

/// Fetch and parse one upstream's `/usages` body. Returns `None` for a
/// non-2xx answer, an unreadable body, or a rate-limited beat; a successful
/// parse refreshes the boundary evidence the caller reads between probes.
pub async fn probe(
    client: &reqwest::Client,
    key: &str,
    base_url: &str,
    api_key: &str,
    api_style: &str,
) -> Option<UsagesRuler> {
    if !should_probe(key, Instant::now()) {
        return None;
    }
    let url = format!("{}/usages", base_url.trim_end_matches('/'));
    let request = client.get(url);
    let request = if api_style == "anthropic" {
        request.header("x-api-key", api_key)
    } else {
        request.bearer_auth(api_key)
    };
    let response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    let parsed = parse_usages(&body);
    {
        let mut evidences = last_evidences()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match parsed.boundary_evidence() {
            Some(evidence) => {
                evidences.insert(key.to_string(), evidence);
            }
            None => {
                evidences.remove(key);
            }
        }
    }
    (parsed.window_secs.is_some() || parsed.limit.is_some() || parsed.reset_unix.is_some())
        .then_some(parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_a_limits_array_without_top_level_usage() {
        let body = r#"{"limits":[{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},
            "detail":{"limit":"100","used":"20","remaining":"80",
                      "resetTime":"2026-07-17T18:45:55.083587Z"}}]}"#;
        let r = parse_usages(body);
        assert_eq!(r.window_secs, Some(18000));
        assert_eq!(
            (r.limit, r.used, r.remaining),
            (Some(100), Some(20), Some(80))
        );
        assert_eq!(r.scale, QuotaScale::Percent);
        assert_eq!(r.token_capacity(), None);
        assert_eq!(r.reset_unix, Some(1784313955));
        assert_eq!(
            (
                r.weekly_limit,
                r.weekly_used,
                r.weekly_remaining,
                r.weekly_reset_unix
            ),
            (None, None, None, None)
        );
    }

    #[test]
    fn shape_b_numeric_strings_and_missing_detail_are_none() {
        let body = r#"{"window":{"duration":"300","timeUnit":"TIME_UNIT_MINUTE"}}"#;
        let r = parse_usages(body);
        assert_eq!(r.window_secs, Some(18000));
        assert_eq!(
            (r.limit, r.used, r.remaining, r.reset_unix),
            (None, None, None, None)
        );
    }

    #[test]
    fn shape_c_reset_lives_on_detail_not_window() {
        let body = r#"{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},
            "detail":{"resetTime":"2026-07-17T18:45:55.083587Z"}}"#;
        let r = parse_usages(body);
        assert_eq!(r.reset_unix, Some(1784313955));
        assert_eq!(r.limit, None);
    }

    #[test]
    fn empty_zero_and_unparseable_fields_stay_none_with_named_issue() {
        let body = r#"{"window":{"duration":0,"timeUnit":"TIME_UNIT_MINUTE"},
            "detail":{"limit":"","used":"abc","remaining":"0"}}"#;
        let r = parse_usages(body);
        assert_eq!(r.window_secs, None);
        assert_eq!((r.limit, r.used, r.remaining), (None, None, None));
        assert!(r.issues.contains(&"duration_unparseable"));
        assert!(r.issues.contains(&"limit_unparseable"));
        assert!(r.issues.contains(&"used_unparseable"));
        assert!(r.issues.contains(&"remaining_unparseable"));
    }

    #[test]
    fn live_percentage_shape_yields_boundary_evidence_never_a_token_capacity() {
        let body = r#"{"usage":{"limit":"100","remaining":"100",
                "resetTime":"2026-12-27T03:07:41.211964Z"},
            "limits":[{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},
                "detail":{"limit":"100","used":"17","remaining":"83",
                          "resetTime":"2026-12-24T04:07:41.211964Z"}}]}"#;
        let r = parse_usages(body);
        assert_eq!(r.scale, QuotaScale::Percent);
        assert_eq!(r.weekly_scale, QuotaScale::Percent);
        assert_eq!(
            r.token_capacity(),
            None,
            "limit 100 is 100%, so it must never become a 100-token capacity"
        );
        assert_eq!(r.boundary_evidence(), Some((18000, 1_798_085_261)));
    }

    #[test]
    fn a_token_denominated_limit_is_still_evidence_only_for_pacing() {
        let body = r#"{"limits":[{"window":{"duration":5,"timeUnit":"TIME_UNIT_HOUR"},
            "detail":{"limit":"4830000","used":"1200000","remaining":"3630000",
                      "resetTime":"2026-12-24T04:07:41Z"}}]}"#;
        let r = parse_usages(body);
        assert_eq!(r.scale, QuotaScale::Tokens);
        assert_eq!(r.token_capacity(), Some(4_830_000));
        assert_eq!(r.boundary_evidence().map(|(secs, _)| secs), Some(18000));
    }

    #[test]
    fn a_percentage_shaped_limit_that_leaves_the_scale_is_not_a_percentage() {
        assert_eq!(
            classify_quota_scale(Some(100), Some(17), Some(83)),
            QuotaScale::Percent
        );
        assert_eq!(
            classify_quota_scale(Some(100), Some(120), Some(0)),
            QuotaScale::Tokens
        );
        assert_eq!(
            classify_quota_scale(Some(4_830_000), Some(1), Some(1)),
            QuotaScale::Tokens
        );
        assert_eq!(classify_quota_scale(None, None, None), QuotaScale::Unstated);
    }
}
