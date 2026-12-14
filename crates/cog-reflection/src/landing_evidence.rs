//! The second leg of a delivery verdict: the self-hosted cells, read for one rev.
//!
//! The CI check-runs say the hosted jobs passed. They do not say the cells that
//! need the live cluster ran: `ci.yml` skips those by lane, and the deployer used
//! to ask only the check-runs. A rev is deliverable only when both legs are
//! green, and "the self-hosted leg was not judged" holds the delivery instead of
//! reading as green — the same rule the script itself follows (exit 2 is not a
//! pass).
//!
//! The reading is taken by `scripts/hooks/verify-landing-evidence.sh <rev>`:
//! exit 0 = both legs green, 1 = a cell is red, 2/4/other = unjudged (the rev
//! either has no CI run, the cluster was unreachable, or the evidence could not
//! be read). Every non-zero answer carries the rev it was asked about, so a
//! verdict can never be reused for a different head.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

// cap: fixed — verify-landing-evidence.sh 的 CI 读（curl --max-time 20）加两格 self-hosted 跑完的预算；900s 是一次子进程的余量，不是跟随读数的界
const LANDING_EVIDENCE_BUDGET_SECS: u64 = 900;

/// What the self-hosted leg said about one rev.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandingEvidence {
    Green,
    Red,
    /// The leg was not judged (no CI run, unreachable cluster, unreadable
    /// evidence, absent script). A delivery holds; it is not a red commit and
    /// not a pass.
    Unjudged,
}

/// Run the landing-evidence script for `rev`.
///
/// The timeout is the script's own budget plus a margin: it asks GitHub and runs
/// the self-hosted cells in-band. A timeout is [`LandingEvidence::Unjudged`],
/// never a failure of the revision.
pub async fn read(script: &Path, rev: &str) -> LandingEvidence {
    if !script.is_file() {
        return LandingEvidence::Unjudged;
    }
    let run = tokio::process::Command::new("bash")
        .arg(script)
        .arg(rev)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    // wall: 等=CI 与两格 self-hosted 脚本跑完 / 等不到=900s 后按「未判」hold，不改已存状态 / 续跑=能，下一拍用同一 rev 重问
    match tokio::time::timeout(Duration::from_secs(LANDING_EVIDENCE_BUDGET_SECS), run).await {
        Ok(Ok(status)) => match status.code() {
            Some(0) => LandingEvidence::Green,
            Some(1) => LandingEvidence::Red,
            _ => LandingEvidence::Unjudged,
        },
        _ => LandingEvidence::Unjudged,
    }
}

/// Combine the hosted-CI verdict with the self-hosted reading.
///
/// `Some(true)` only when both legs are green; `Some(false)` when the hosted leg
/// is green and the self-hosted leg is red; `None` for everything else (no
/// hosted verdict yet, or the self-hosted leg was not judged) — the caller holds
/// the delivery rather than reading an absent verdict as a pass.
pub fn admits(hosted_green: Option<bool>, self_hosted: &LandingEvidence) -> Option<bool> {
    match (hosted_green, self_hosted) {
        (Some(true), LandingEvidence::Green) => Some(true),
        (Some(true), LandingEvidence::Red) => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn stub(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(body.as_bytes()).unwrap();
        path
    }

    /// A CI-green rev with a red self-hosted cell is not deliverable, and an
    /// unjudged self-hosted leg holds instead of passing. The two cases are the
    /// whole point of the second leg.
    #[test]
    fn a_delivery_needs_both_legs_and_an_absent_verdict_holds() {
        assert_eq!(admits(Some(true), &LandingEvidence::Green), Some(true));
        assert_eq!(admits(Some(true), &LandingEvidence::Red), Some(false));
        assert_eq!(admits(Some(true), &LandingEvidence::Unjudged), None);
        assert_eq!(admits(None, &LandingEvidence::Green), None);
        assert_eq!(admits(Some(false), &LandingEvidence::Green), None);
    }

    #[tokio::test]
    async fn the_script_exit_code_is_the_verdict_and_every_other_code_holds() {
        let dir = tempfile::tempdir().unwrap();
        for (name, code, want) in [
            ("green", 0, LandingEvidence::Green),
            ("red", 1, LandingEvidence::Red),
            ("unjudged", 2, LandingEvidence::Unjudged),
            ("absent-code", 4, LandingEvidence::Unjudged),
        ] {
            let script = stub(
                dir.path(),
                name,
                &format!("#!/usr/bin/env bash\nexit {code}\n"),
            );
            assert_eq!(read(&script, "a".repeat(40).as_str()).await, want, "{name}");
        }
        assert_eq!(
            read(&dir.path().join("missing"), "rev").await,
            LandingEvidence::Unjudged,
            "an absent script is unjudged, not green"
        );
    }
}
