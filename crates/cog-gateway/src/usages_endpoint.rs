//! Upstream `/usages` as a candidate five-hour-window ruler.
//!
//! The endpoint is experimental evidence, not a contract: parsing keeps every
//! absent / empty / unparseable field as `None` with a named reason, never as
//! zero or a default. A reading becomes a stored window only when both the
//! window length and reset instant are present; the row's `source` is
//! `usages_endpoint`, distinct from the three refusal/resume observations.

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

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UsagesRuler {
    pub window_secs: Option<u64>,
    pub limit: Option<u64>,
    pub used: Option<u64>,
    pub remaining: Option<u64>,
    pub reset_unix: Option<i64>,
    pub weekly_limit: Option<u64>,
    pub weekly_used: Option<u64>,
    pub weekly_remaining: Option<u64>,
    pub weekly_reset_unix: Option<i64>,
    pub issues: Vec<&'static str>,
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
    let Some(value) = value else { return None };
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
    let Some(value) = value else { return None };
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
    }
    out
}

/// Fetch and parse one upstream's `/usages` body. Returns `None` for a
/// non-2xx answer, an unreadable body, or a body with none of the three
/// candidate fields; the caller only stores a row when window + reset + limit
/// are all present.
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
    (parsed.window_secs.is_some() || parsed.limit.is_some() || parsed.reset_unix.is_some())
        .then_some(parsed)
}

/// A usable ruler is one where the upstream itself named the window length,
/// capacity and reset instant; any missing field keeps it evidence-only.
pub fn usable_ruler(ruler: &UsagesRuler) -> Option<(u64, u64, i64)> {
    let window_secs = ruler.window_secs?;
    let limit = ruler.limit?;
    let reset = ruler.reset_unix?;
    (window_secs > 0 && limit > 0 && reset > 0).then_some((window_secs, limit, reset))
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
}
