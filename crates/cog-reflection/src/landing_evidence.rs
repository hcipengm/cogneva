//! The second leg of a delivery verdict: the self-hosted cells, read for one rev.
//!
//! The CI check-runs say the hosted jobs passed. They do not say the cells that
//! need the live cluster ran: `ci.yml` skips those by lane, and the deployer used
//! to ask only the check-runs. A rev is deliverable only when both legs are
//! green, and "the self-hosted leg was not judged" holds the delivery instead of
//! reading as green — the same rule the script itself follows (exit 2 is not a
//! pass).
//!
//! The reading is taken by the same combined delivery gate the delivery path
//! runs — `check-a45-delivery.sh --rev <rev> --evidence-only` — and this module
//! only reads its exit code: 0 = green, 1 = red, 2/other = unjudged (hold).
//! There is one script, one parser (the evidence script it calls), and one
//! answer; this module does not re-combine verdicts of its own.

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
        .args(["--rev", rev, "--evidence-only"])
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

    /// The module asks the combined gate in evidence-only mode for this exact
    /// rev: the rev is the identity of the answer, and only exit 0 is green.
    #[tokio::test]
    async fn it_asks_the_combined_gate_the_evidence_only_question_for_the_rev() {
        let dir = tempfile::tempdir().unwrap();
        let args_file = dir.path().join("args");
        let script = stub(
            dir.path(),
            "gate",
            &format!(
                "#!/usr/bin/env bash\nprintf '%s\\n' \"$@\" > '{}'\nexit 0\n",
                args_file.display()
            ),
        );
        let rev = "a".repeat(40);
        assert_eq!(read(&script, &rev).await, LandingEvidence::Green);
        let seen = std::fs::read_to_string(&args_file).unwrap();
        assert_eq!(
            seen.trim().lines().collect::<Vec<_>>(),
            ["--rev", rev.as_str(), "--evidence-only"]
        );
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
