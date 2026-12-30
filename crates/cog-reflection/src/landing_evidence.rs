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

// cap: fixed — verify-landing-evidence.sh 的 CI 读（curl --max-time 20）加各 self-hosted 格跑完的预算；900s 是一次子进程的余量，不是跟随读数的界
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

/// Path of the combined delivery gate inside a revision tree.
pub const DELIVERY_GATE_REL: &str = "deploy/scripts/check-a45-delivery.sh";

/// Run the landing-evidence script for `rev`.
///
/// The timeout is the script's own budget plus a margin: it asks GitHub and runs
/// the self-hosted cells in-band. A timeout is [`LandingEvidence::Unjudged`],
/// never a failure of the revision.
pub async fn read(script: &Path, rev: &str) -> LandingEvidence {
    if !script.is_file() {
        return LandingEvidence::Unjudged;
    }
    run_gate(script, rev, None, false).await
}

/// Run the delivery gate that belongs to `rev` itself, checked out from the
/// bare repository into a detached worktree. The mutable deployer workspace
/// can lag or lead the candidate revision, and a host wrapper's `cd` would
/// judge the wrong tree; this path always judges the exact revision and lets
/// the in-tree self-hosted cells run from that tree.
pub async fn read_exact_revision(bare_repo: &Path, rev: &str) -> LandingEvidence {
    let holder = match tempfile::Builder::new()
        .prefix("cogneva-landing-")
        .tempdir()
    {
        Ok(holder) => holder,
        Err(_) => return LandingEvidence::Unjudged,
    };
    let tree = holder.path().join("tree");
    let added = tokio::process::Command::new("git")
        .arg("--git-dir")
        .arg(bare_repo)
        .arg("worktree")
        .arg("add")
        .arg("--detach")
        .arg("--quiet")
        .arg(&tree)
        .arg(rev)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    if !matches!(added, Ok(status) if status.success()) {
        return LandingEvidence::Unjudged;
    }
    let script = tree.join(DELIVERY_GATE_REL);
    let verdict = if script.is_file() {
        run_gate(&script, rev, Some(&tree), true).await
    } else {
        LandingEvidence::Unjudged
    };
    let _ = tokio::process::Command::new("git")
        .arg("--git-dir")
        .arg(bare_repo)
        .arg("worktree")
        .arg("remove")
        .arg("--force")
        .arg(&tree)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    let _ = tokio::process::Command::new("git")
        .arg("--git-dir")
        .arg(bare_repo)
        .arg("worktree")
        .arg("prune")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .await;
    verdict
}

async fn run_gate(
    script: &Path,
    rev: &str,
    cwd: Option<&Path>,
    isolate_revision_tree: bool,
) -> LandingEvidence {
    let mut command = tokio::process::Command::new("bash");
    command
        .arg(script)
        .args(["--rev", rev, "--evidence-only"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    // A timed-out gate must not keep running after its worktree is removed.
    command.kill_on_drop(true);
    if isolate_revision_tree {
        // The deployer may inherit wrappers installed for an older workspace;
        // judging the exact revision means its own in-tree gate and cells.
        command
            .env_remove("COGNEVA_SELFHOSTED_CELLS")
            .env_remove("COGNEVA_VERIFY_LANDING_EVIDENCE")
            .env_remove(cog_core::env::LANDING_EVIDENCE_SCRIPT);
    }
    let run = command.status();
    // wall: 等=CI 与按 lane 发现的 self-hosted 格跑完 / 等不到=900s 后按「未判」hold，不改已存状态 / 续跑=能，下一拍用同一 rev 重问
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

    #[tokio::test]
    async fn the_gate_is_read_from_the_exact_revision_worktree() {
        use std::process::Command;
        let dir = tempfile::tempdir().unwrap();
        let bare = dir.path().join("bare.git");
        let work = dir.path().join("work");
        let git = |cwd: &Path, args: &[&str]| -> String {
            let out = Command::new("git")
                .current_dir(cwd)
                .args(args)
                .output()
                .expect("git runs");
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(dir.path(), &["init", "-q", "--bare", "bare.git"]);
        std::fs::create_dir_all(work.join("deploy/scripts")).unwrap();
        git(&work, &["init", "-q"]);
        git(&work, &["config", "user.email", "test@example.com"]);
        git(&work, &["config", "user.name", "test"]);
        let gate = work.join(DELIVERY_GATE_REL);
        std::fs::write(
            &gate,
            "#!/usr/bin/env bash\nset -eu\n[ \"$(cat rev.txt)\" = \"one\" ]\n",
        )
        .unwrap();
        std::fs::write(work.join("rev.txt"), "one\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "one"]);
        let one = git(&work, &["rev-parse", "HEAD"]);
        git(&work, &["push", "-q", "../bare.git", "HEAD:main"]);
        std::fs::write(work.join("rev.txt"), "two\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "two"]);
        git(&work, &["push", "-q", "../bare.git", "HEAD:main"]);

        assert_eq!(
            read_exact_revision(&bare, &one).await,
            LandingEvidence::Green,
            "the script runs in the revision's own worktree"
        );
        let tree_count = git(&bare, &["worktree", "list", "--porcelain"])
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count();
        assert_eq!(tree_count, 1, "the temporary worktree is removed");
    }
}
