//! Consumer face of the full-gate ledger.
//!
//! Build and deployment only accept a revision whose full-gate state is `pass`.
//! A revision without a row is read as `queued`, never as `pass`; revisions
//! before the recorded watermark (`recorded_since <epoch> <rev>`) that have no
//! row are `legacy` and are accepted only when the revision is the baseline or
//! one of its ancestors. The other closed states (`queued`, `running`, `fail`,
//! `stalled`) are refused.

use std::collections::HashMap;
use std::path::Path;

/// Closed full-gate state set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullGateState {
    Queued,
    Running,
    Pass,
    Fail,
    Stalled,
}

impl FullGateState {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "queued" => Ok(Self::Queued),
            "running" => Ok(Self::Running),
            "pass" => Ok(Self::Pass),
            "fail" => Ok(Self::Fail),
            "stalled" => Ok(Self::Stalled),
            other => Err(format!("unknown full-gate state: {other}")),
        }
    }
}

/// One revision's copied verdict, with the recorded watermark.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FullGateLedger {
    pub recorded_since_rev: Option<String>,
    rows: HashMap<String, FullGateState>,
}

impl FullGateLedger {
    /// Parse the TSV ledger. Unknown states fail closed (error) rather than
    /// being treated as pass.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut ledger = Self::default();
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("recorded_since ") {
                let mut parts = rest.split_whitespace();
                let _epoch = parts.next();
                ledger.recorded_since_rev = parts.next().map(str::to_string);
                continue;
            }
            if line == "rev\tstate" || line.starts_with("rev\tstate\t") {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 2 {
                return Err(format!("short full-gate ledger row: {line}"));
            }
            let state = FullGateState::parse(parts[1])?;
            ledger.rows.insert(parts[0].to_string(), state);
        }
        Ok(ledger)
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::parse(&text)
    }

    /// A missing row is `queued`, not `pass`.
    pub fn state_for(&self, rev: &str) -> FullGateState {
        self.rows.get(rev).copied().unwrap_or(FullGateState::Queued)
    }

    /// Whether the consumer accepts this revision. A no-row revision is
    /// accepted only as legacy when it is at or before the recorded baseline.
    pub fn accepts(&self, rev: &str, baseline_ancestor: bool) -> bool {
        match self.rows.get(rev) {
            Some(FullGateState::Pass) => true,
            Some(_) => false,
            None => baseline_ancestor,
        }
    }
}

/// Read the ledger from `COGNEVA_FULL_GATE_TSV`. An unset path means the
/// consumer face is not configured (returns `Ok(None)`); an unreadable or
/// malformed configured ledger is an error so the caller can fail closed.
pub fn ledger_from_env() -> Result<Option<FullGateLedger>, String> {
    ledger_from_env_value(std::env::var_os("COGNEVA_FULL_GATE_TSV"))
}

/// Parse a configured path separately from the process environment so the
/// fail-closed rules are testable: unset is not configured, an empty path is a
/// malformed configuration (refused), and an unreadable path is an error.
pub fn ledger_from_env_value(
    value: Option<std::ffi::OsString>,
) -> Result<Option<FullGateLedger>, String> {
    let Some(path) = value else {
        return Ok(None);
    };
    if path.is_empty() {
        return Err("COGNEVA_FULL_GATE_TSV is empty".into());
    }
    FullGateLedger::read(Path::new(&path)).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consumer_refuses_a_rev_without_a_pass_verdict() {
        let ledger = FullGateLedger::parse(
            "recorded_since 100 base\n\
             rev\tstate\n\
             passrev\tpass\n\
             failrev\tfail\n\
             stalledrev\tstalled\n\
             runningrev\trunning\n\
             queuedrev\tqueued\n",
        )
        .unwrap();
        assert!(ledger.accepts("passrev", false));
        for rev in ["failrev", "stalledrev", "runningrev", "queuedrev"] {
            assert!(!ledger.accepts(rev, false), "{rev} must be refused");
        }
        assert!(
            !ledger.accepts("missing", false),
            "a revision with no row is queued, not pass"
        );
        assert!(
            ledger.accepts("missing", true),
            "watermark ancestors without rows are legacy"
        );
        assert_eq!(ledger.state_for("missing"), FullGateState::Queued);
    }

    #[test]
    fn an_unknown_state_fails_closed() {
        assert!(FullGateLedger::parse("recorded_since 1 abc\nrev\tmystery\n").is_err());
    }

    #[test]
    fn configured_ledger_errors_fail_closed_but_unset_preserves_behavior() {
        assert!(ledger_from_env_value(None).unwrap().is_none());
        assert!(ledger_from_env_value(Some(std::ffi::OsString::from(""))).is_err());
        assert!(
            ledger_from_env_value(Some("/nonexistent/full-gate.tsv".into())).is_err(),
            "an unreadable configured ledger must not accept"
        );
    }
}
