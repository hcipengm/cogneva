//! principle: feedback_a_promise_shared_by_two_knobs_is_not_proven_by_a_test_on_one_of_them
//! principle: feedback_a_gate_never_fired_because_its_input_has_no_producer
//! Deployment stage of L2 self-evolution.
//!
//! Responsibilities:
//! - Commit applied changes to the local git repository.
//! - Build a new release binary with `cargo build --release --bin cogneva`.
//! - If the build fails, roll back the git commit.
//! - Stage the new binary for the supervisor's binary switcher.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cog_core::{EvolutionIntent, SFError, SFResult};
use tracing::{info, warn};

use crate::evolution_build_readings::{BuildEnding, EvolutionBuildReadings};

/// Artifact produced by a successful build.
#[derive(Debug, Clone)]
pub struct BuildArtifact {
    pub change_id: String,
    pub commit_hash: String,
    pub new_binary_path: PathBuf,
    pub build_duration_secs: u64,
}

/// What the last build reported: how it ended, and how much resident memory it
/// peaked at while it ran.
///
/// One struct rather than two fields because these are one attempt. The peak is
/// optional and the ending is not: a build nothing could sample still ended a
/// particular way, and that is a different statement from "no build ran".
#[derive(Debug, Clone, Copy)]
struct BuildReport {
    ending: BuildEnding,
    peak_rss_bytes: Option<u64>,
}

/// The environment this deployer's `cargo build --release` runs under.
///
/// Apart rather from the command because the two share one `CARGO_TARGET_DIR`
/// and the shell they inherit is not the same: `CARGO_HOME` decides which copy
/// of a registry crate a build sees, and cargo keys a registry package by the
/// directory it was read from, so the same crate out of two cargo homes is two
/// packages and neither build can reuse what the other wrote into the shared
/// target. Measured on this host: the mainline deployer built from
/// `/opt/cogneva/sandbox/cargo-home` while this one built from the image's
/// `/usr/local/cargo`, so every switch between them recompiled registry crates
/// that had already been compiled. Kept as data so a test can read it without
/// starting a build.
fn release_build_env(target_dir: Option<&Path>) -> Vec<(&'static str, std::ffi::OsString)> {
    let mut env: Vec<(&'static str, std::ffi::OsString)> = Vec::new();
    if let Some(target) = target_dir {
        env.push(("CARGO_TARGET_DIR", target.as_os_str().to_owned()));
    }
    env.push((
        "CARGO_HOME",
        std::ffi::OsString::from(crate::mainline_deployer::CARGO_HOME_PVC),
    ));
    env
}

/// Deployer that turns tested source changes into a staged release binary.
#[derive(Debug, Clone)]
pub struct EvolutionDeployer {
    project_root: PathBuf,
    binary_dir: PathBuf,
    backup_dir: PathBuf,
    binary_name: String,
    git_name: String,
    git_email: String,
    /// 共享 CARGO_TARGET_DIR：产物不进临时工作树，工作树用完即弃不丢缓存。
    target_dir: Option<PathBuf>,
    /// Where the builds this deployer bounds report what they did against the
    /// budget. Absent for a deployer nothing observes.
    budget: Option<Arc<crate::verification_budget::VerificationBudget>>,
    /// Where the builds this deployer runs report what they cost. Absent for a
    /// deployer nothing observes.
    build_readings: Option<Arc<EvolutionBuildReadings>>,
    /// 最近一次构建的结局，连同它的内存峰值。判定在这里做出——只有跑到 cargo 的
    /// 那段代码知道它是被预算杀的、自己失败的、还是压根没起来——所以读数也留在这里，
    /// 由调用方取走。执行搬进一个一过性 Job 之后，调用方就是那条边界上的回程：
    /// 不把它留出来，搬到别的进程里的构建就没有任何结局可记。
    ///
    /// 两半放在一个槽里、而不是各占一个：读的人会把「这次怎么结束的」和「它花了
    /// 多少内存」配成一行，两个槽就会在两个构建并发时配出一次并不存在的尝试。
    last_report: std::sync::Arc<std::sync::Mutex<Option<BuildReport>>>,
}

/// 这一笔只动了文档吗。
///
/// 判据只有一条方向：**只有能证明与二进制无关的路径才算文档**——`.md`，以及
/// 仓库外的文档目录（那里的文件不是编译输入）。其余
/// 一律按「要重建」处理，包括 `Cargo.toml`、`build.rs`、任何 `.rs`、以及任何没有
/// 扩展名的路径。判错的方向必须是多编一次，不能是少编一次：少编一次意味着部署出去
/// 的二进制里没有这一笔的代码，而它在读数上与「这一笔没有改代码」一模一样。
fn documentation_only(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths.iter().all(|path| {
            let path = path.trim_start_matches("./");
            path.ends_with(".md")
                || path.starts_with("internal-docs/")
                || path.starts_with("specs/")
                || path.starts_with("memory/")
        })
}

impl EvolutionDeployer {
    pub fn new(
        project_root: impl Into<PathBuf>,
        binary_dir: impl Into<PathBuf>,
        backup_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            binary_dir: binary_dir.into(),
            backup_dir: backup_dir.into(),
            binary_name: cog_core::paths::APP_BINARY_NAME.to_string(),
            git_name: "Cogneva Self-Evolution".to_string(),
            git_email: "self-evolution@cogneva.ai".to_string(),
            target_dir: None,
            budget: None,
            build_readings: None,
            last_report: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Attach the observation sink the cost of each build is reported to.
    ///
    /// It no longer carries a wall, because this deployer no longer has one:
    /// a build is judged by whether it is still moving, not by how long it has
    /// been running. The sink still gets the measured duration of every build
    /// that ran, which is what the pipeline's divisor is made of.
    pub fn with_verification_budget(
        mut self,
        budget: Arc<crate::verification_budget::VerificationBudget>,
    ) -> Self {
        self.budget = Some(budget);
        self
    }

    /// Attach the sink the builds report their cost to. One instance is shared
    /// by every surface that deploys through this deployer, so the reading
    /// covers the builds of the automatic cycle and the admin-triggered ones
    /// alike.
    pub fn with_build_readings(mut self, readings: Arc<EvolutionBuildReadings>) -> Self {
        self.build_readings = Some(readings);
        self
    }

    /// 最近一次构建的结局；这条部署器还没构建过就是 `None`。`None` 与
    /// 「构建过但结局未知」不是一回事，所以这里不拿某个默认结局顶上。
    pub fn last_build_ending(&self) -> Option<BuildEnding> {
        self.last_report
            .lock()
            .map(|slot| slot.map(|report| report.ending))
            .unwrap_or_default()
    }

    /// The peak the same build reported, when something could measure it.
    ///
    /// Read out of the same slot as the ending rather than a second one: the
    /// two are one attempt, and a reader pairing them must not be able to pair
    /// the ending of one build with the memory of another.
    pub fn last_build_peak_rss_bytes(&self) -> Option<u64> {
        self.last_report
            .lock()
            .map(|slot| slot.and_then(|report| report.peak_rss_bytes))
            .unwrap_or_default()
    }

    fn record_build(
        &self,
        change_id: &str,
        intent: Option<EvolutionIntent>,
        ending: BuildEnding,
        peak_rss_bytes: Option<u64>,
    ) {
        if let Ok(mut slot) = self.last_report.lock() {
            *slot = Some(BuildReport {
                ending,
                peak_rss_bytes,
            });
        }
        if let Some(readings) = &self.build_readings {
            readings.record(change_id, intent, ending, peak_rss_bytes);
        }
    }

    /// 这几次构建报给了哪一族读数；没挂就是 `None`，与「挂了但一次没构建过」
    /// 不是一件事，所以这里不拿一个空容器顶上。
    pub fn build_readings(&self) -> Option<&Arc<EvolutionBuildReadings>> {
        self.build_readings.as_ref()
    }

    pub fn with_target_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.target_dir = Some(dir.into());
        self
    }

    /// 构建产物目录：显式配置的共享 target，否则退回工作树内的 target。
    fn resolved_target_dir(&self, workdir: &Path) -> PathBuf {
        self.target_dir
            .clone()
            .unwrap_or_else(|| workdir.join("target"))
    }

    pub fn with_binary_name(mut self, name: impl Into<String>) -> Self {
        self.binary_name = name.into();
        self
    }

    pub fn with_git_identity(mut self, name: impl Into<String>, email: impl Into<String>) -> Self {
        self.git_name = name.into();
        self.git_email = email.into();
        self
    }

    /// Commit all current working-tree changes, build a release binary,
    /// and stage it for the supervisor switcher.
    ///
    /// On build failure the git commit is rolled back with `git reset --hard HEAD~1`.
    pub async fn commit_and_build(&self, change_id: &str) -> SFResult<BuildArtifact> {
        self.commit_and_build_in(change_id, &self.project_root, None)
            .await
    }

    /// 在指定工作树里提交并构建。每轮演进用自己的临时工作树，构建产物仍落
    /// 共享 target 目录。
    ///
    /// `intent` is which entry point the change came from, for the reading that
    /// splits build cost by change kind. The call site is the only place that
    /// knows it, and a change that arrives without one is recorded as
    /// unattributed rather than under a kind someone guessed.
    pub async fn commit_and_build_in(
        &self,
        change_id: &str,
        workdir: &Path,
        intent: Option<EvolutionIntent>,
    ) -> SFResult<BuildArtifact> {
        // The build slot is taken before the commit, not inside the build: a
        // refusal has to leave the tree untouched. Taken after the commit, a
        // host that was busy for the whole wait budget would end up in the
        // rollback arm below -- the change would be destroyed and the host's
        // load would be on its record.
        //
        // A refusal is that arm's whole error path, and it ends here: the gate
        // refuses with the one error it has, and nothing after this point can
        // produce it, so a refused build never reaches the rollback. It is
        // recorded as a build that never ran, which is what it was.
        let build_slot = match crate::build_gate::acquire("evolution build").await {
            Ok(slot) => slot,
            Err(e) => {
                warn!(
                    change_id = %change_id,
                    error = %e,
                    "Release build got no slot; commit kept, nothing judged"
                );
                self.record_build(change_id, intent, BuildEnding::Unstarted, None);
                return Err(e);
            }
        };

        info!(change_id = %change_id, "Committing evolution changes");
        self.git_add_all(workdir).await?;
        let commit_hash = self.git_commit(workdir, change_id).await?;

        // 只改了文档的一笔不重建：输入没变，重建付的是同一份验证的第二遍钱，
        // 而产出的字节与原子的那个二进制一模一样。这份判断由路径算，不由人报。
        let paths = self.changed_paths(workdir, &commit_hash).await?;
        if documentation_only(&paths) {
            info!(
                change_id = %change_id,
                files = paths.len(),
                "Only documentation changed; reusing the staged binary"
            );
            self.record_build(change_id, intent, BuildEnding::Unstarted, None);
            let new_binary_path = self.stage_new_binary(workdir).await?;
            return Ok(BuildArtifact {
                change_id: change_id.to_string(),
                commit_hash,
                new_binary_path,
                // not-a-bound: 0 是「还没量到构建耗时」的哨兵
                build_duration_secs: 0,
            });
        }
        info!(change_id = %change_id, "Building release binary");
        let start = Instant::now();
        let build_result = self
            .run_cargo_build(workdir, build_slot, change_id, intent)
            .await;
        let duration = start.elapsed();

        match build_result {
            Ok(()) => {
                info!(change_id = %change_id, "Release binary built successfully");
                let new_binary_path = self.stage_new_binary(workdir).await?;
                Ok(BuildArtifact {
                    change_id: change_id.to_string(),
                    commit_hash,
                    new_binary_path,
                    build_duration_secs: duration.as_secs(),
                })
            }
            // Everything that reaches here is a build that ran and did not
            // produce a binary. A refusal cannot: the slot was taken before the
            // commit, so a refused build never got this far.
            Err(e) => {
                warn!(
                    change_id = %change_id,
                    error = %e,
                    "Release build failed; rolling back commit"
                );
                self.git_reset_hard_parent(workdir).await?;
                Err(SFError::Agent(format!(
                    "Build failed and commit rolled back: {}",
                    e
                )))
            }
        }
    }

    async fn git_add_all(&self, workdir: &Path) -> SFResult<()> {
        let output = tokio::process::Command::new("git")
            .args(["add", "-A"])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git add: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!("git add failed: {}", stderr)));
        }
        Ok(())
    }

    /// 这次提交改到的那些路径。
    async fn changed_paths(&self, workdir: &Path, commit: &str) -> SFResult<Vec<String>> {
        let output = tokio::process::Command::new("git")
            .args(["show", "--name-only", "--pretty=format:", commit])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to list the commit's paths: {}", e)))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!(
                "git show --name-only failed: {stderr}"
            )));
        }
        Ok(String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }

    async fn git_commit(&self, workdir: &Path, change_id: &str) -> SFResult<String> {
        let message = self_evolution_commit_message(change_id);

        let output = tokio::process::Command::new("git")
            .args([
                "-c",
                &format!("user.name={}", self.git_name),
                "-c",
                &format!("user.email={}", self.git_email),
                "commit",
                "-m",
                &message,
            ])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git commit: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!("git commit failed: {}", stderr)));
        }

        // Full hash: the artifact hash travels out of this process (landing
        // pins it as a ref, promotion republishes it), and an abbreviation is
        // only unambiguous against one object store at one point in time.
        let hash_output = tokio::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to read commit hash: {}", e)))?;

        Ok(String::from_utf8_lossy(&hash_output.stdout)
            .trim()
            .to_string())
    }

    async fn git_reset_hard_parent(&self, workdir: &Path) -> SFResult<()> {
        let output = tokio::process::Command::new("git")
            .args(["reset", "--hard", "HEAD~1"])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to roll back commit: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!("git reset failed: {}", stderr)));
        }
        Ok(())
    }

    /// The slot is passed in rather than taken here: the build must run under a
    /// slot its caller already holds, and a caller that holds none cannot reach
    /// this function.
    async fn run_cargo_build(
        &self,
        workdir: &Path,
        _slot: Option<crate::build_gate::BuildPermit>,
        change_id: &str,
        intent: Option<EvolutionIntent>,
    ) -> SFResult<()> {
        let mut cmd = tokio::process::Command::new("cargo");
        cmd.args(["build", "--release", "--bin", &self.binary_name])
            .current_dir(workdir)
            .kill_on_drop(true);
        // 谁先跑，谁负责把镜像里的 sparse 镜像配置带进这个 cargo home。
        crate::mainline_deployer::ensure_cargo_home_mirror_config().await;
        for (name, value) in release_build_env(self.target_dir.as_deref()) {
            cmd.env(name, value);
        }
        // 每道构建的并行宽度取构建闸这一拍量出来的份额（宿主核数 ÷ 一个构建的
        // 需求），与主线构建同一份测量。闸没装或还没量到宿主时保留进程环境里的
        // 声明值——那是这台部署给出的种子，不是第二处默认。
        if let Some(jobs) = crate::build_gate::cargo_jobs() {
            cmd.env("CARGO_BUILD_JOBS", jobs.to_string());
        }
        let started = Instant::now();
        // 这段构建不再有一个按秒的预算。判据是它还在不在动：每写出一段输出是一拍，
        // CPU 时间在涨也是一拍——后者是「沉默的编译」唯一的「还在动」证据，而没有
        // 它，最忙的那一分钟最像停住。判据与编排侧的回收、执行器的看门狗是同一条
        // （`cog_core::progress`），三处不会漂移。
        //
        // pid 要交出去：内存采样器看的是这个进程，而一个等到进程结束才返回的调用
        // 里拿不到它。
        let watcher: std::sync::Arc<
            std::sync::Mutex<
                Option<tokio::task::JoinHandle<Option<crate::build_rss_peak::RssPeak>>>,
            >,
        > = std::sync::Arc::new(std::sync::Mutex::new(None));
        let watcher_from_spawn = watcher.clone();
        let build_id = format!(
            "evolution-build:{change_id}:{}",
            started.elapsed().as_nanos()
        );
        // 构建没有第二个观察者：判停之后没人会再看一眼。所以这里给出回答者——
        // 归因说它在一个会自己结束的等待里就继续等（界由正常结束的那段静默涨），
        // 说它热的、却没有对象可等就收掉，结局记成 `Stalled` 而不是 `Failed`。
        let decide = std::sync::Arc::new(|stall: &cog_core::progress::Stall| {
            cog_core::progress::action_for(&stall.cause)
        });
        let waited = cog_core::progress::run_child_watched_with_pid_decided(
            cmd,
            &build_id,
            move |pid| {
                let handle = tokio::spawn(crate::build_rss_peak::watch(
                    PathBuf::from("/proc"),
                    pid,
                    crate::build_rss_peak::SAMPLE_PERIOD,
                ));
                *watcher_from_spawn.lock().unwrap_or_else(|p| p.into_inner()) = Some(handle);
            },
            decide,
        )
        .await;
        let watcher = watcher.lock().unwrap_or_else(|p| p.into_inner()).take();
        // Read before the arms below, because two of them return: the number
        // belongs to this build and there is no later point at which it could
        // be attributed to this one rather than to whatever runs next. The wait
        // is bounded — the sampler stops within one period of the tree going
        // away — so a process the kernel will not reap costs a reading, not the
        // build.
        let peak_rss_bytes = match watcher {
            Some(handle) => {
                // roundtrip: 一次峰值采样排空的等待
                match tokio::time::timeout(crate::build_rss_peak::DRAIN_WAIT, handle).await {
                    Ok(Ok(peak)) => peak.map(|p| p.bytes),
                    _ => None,
                }
            }
            None => None,
        };
        // Handed to the gate before the arms below, because a build that was
        // judged stopped still measured what it took: the divisor is about what
        // a build costs, and a build that stopped moving cost that much
        // regardless of how it ended.
        if let Some(bytes) = peak_rss_bytes {
            crate::build_gate::observe_build_memory(bytes);
        }
        let (output, stopped) = match waited {
            Ok((cog_core::progress::ChildOutcome::Exited(output), stopped)) => {
                if let Some(budget) = &self.budget {
                    budget.record_run(
                        crate::verification_budget::KIND_BUILD,
                        started.elapsed().as_secs(),
                    );
                }
                (output, stopped)
            }
            Err(e) => {
                // cargo could not be spawned at all, so no build happened: same
                // class as a build the gate refused, and no duration is
                // reported for it.
                self.record_build(change_id, intent, BuildEnding::Unstarted, None);
                return Err(SFError::IO(format!("Failed to run cargo build: {}", e)));
            }
        };

        // 被按归因收掉的构建：它没有跑完，也没有结论。结局里带着那段静默，读的人
        // 分得出「这一版坏了」与「它卡住了、没人再等」。
        if let Some(stall) = stopped {
            self.record_build(
                change_id,
                intent,
                BuildEnding::Stalled {
                    silent: stall.silent,
                    window: stall.window,
                },
                peak_rss_bytes,
            );
            return Err(SFError::Agent(format!(
                "cargo build was stopped: {} (silent {:?}, measured window {:?})",
                stall.cause.describe(),
                stall.silent,
                stall.window
            )));
        }
        if !output.status.success() {
            self.record_build(
                change_id,
                intent,
                BuildEnding::Failed(started.elapsed()),
                peak_rss_bytes,
            );
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::Agent(format!(
                "cargo build --release failed:\n{}{}",
                stdout, stderr
            )));
        }
        self.record_build(
            change_id,
            intent,
            BuildEnding::Built(started.elapsed()),
            peak_rss_bytes,
        );
        Ok(())
    }

    async fn stage_new_binary(&self, workdir: &Path) -> SFResult<PathBuf> {
        tokio::fs::create_dir_all(&self.binary_dir)
            .await
            .map_err(|e| {
                SFError::IO(format!(
                    "Failed to create binary dir {}: {}",
                    self.binary_dir.display(),
                    e
                ))
            })?;

        tokio::fs::create_dir_all(&self.backup_dir)
            .await
            .map_err(|e| {
                SFError::IO(format!(
                    "Failed to create backup dir {}: {}",
                    self.backup_dir.display(),
                    e
                ))
            })?;

        let source = self
            .resolved_target_dir(workdir)
            .join("release")
            .join(&self.binary_name);
        let staged = self.binary_dir.join(format!("{}.new", self.binary_name));

        tokio::fs::copy(&source, &staged).await.map_err(|e| {
            SFError::IO(format!(
                "Failed to copy {} to {}: {}",
                source.display(),
                staged.display(),
                e
            ))
        })?;

        info!(
            source = %source.display(),
            staged = %staged.display(),
            "Staged new binary"
        );
        Ok(staged)
    }
}

/// The message a self-generated change lands under.
///
/// No `Co-Authored-By:` trailer: this repository forbids AI attribution in a
/// commit message, the author identity already says who wrote the commit, and
/// the subject already says it was self-generated -- a trailer would repeat
/// that in the one form the rule forbids. A trailer added here would live in
/// the history the release tag and every clone carry, where the only repair is
/// a rewrite, which is why the check happens at the message and not later.
///
/// The landing trailer is the opposite case and is required. It is the only
/// writer of the fact the change ledger reads back to answer "which commit
/// delivered this row": the reader walks the log for [`cog_core::LANDING_TRAILER`]
/// and records the first revision that names a handover id. Nothing else on the
/// production path emits one -- only fixtures did -- so the account held a
/// delivery column that could only ever be filled by hand. With the trailer
/// absent the column reads as "never delivered" for every change the platform
/// landed itself, which is indistinguishable from having landed none.
///
/// The id is safe to publish: it is the handover's own task id, a hash of the
/// change identity, so it names nothing the reader did not already hold. The
/// form is taken from the constant the reader matches on rather than written
/// out here, because a second spelling of the same trailer would be a reader and
/// a writer that agree today and are free to disagree later.
fn self_evolution_commit_message(change_id: &str) -> String {
    format!(
        "feat(evolution): apply self-generated change {change_id}\n\n{}{change_id}",
        cog_core::LANDING_TRAILER
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只改了文档的一笔不重建；判错的方向只能是多编一次。
    #[test]
    fn only_paths_that_cannot_reach_the_binary_are_documentation() {
        let paths = |list: &[&str]| list.iter().map(|p| p.to_string()).collect::<Vec<_>>();
        // 文档：`.md` 与三个文档目录。
        assert!(documentation_only(&paths(&["specs/a.md"])));
        assert!(documentation_only(&paths(&["internal-docs/2026-11-26.md"])));
        assert!(documentation_only(&paths(&["crates/a/README.md"])));
        assert!(documentation_only(&paths(&["specs/a.md", "memory/x.md"])));
        // 编译输入与认不出的路径：一律重建。
        assert!(!documentation_only(&paths(&["crates/a/src/lib.rs"])));
        assert!(!documentation_only(&paths(&["Cargo.toml"])));
        assert!(!documentation_only(&paths(&["crates/a/build.rs"])));
        assert!(!documentation_only(&paths(&[
            "deploy/helm/cogneva/values.yaml"
        ])));
        assert!(!documentation_only(&paths(&[
            "specs/a.md",
            "crates/a/src/lib.rs"
        ])));
        // 一笔什么都没改（空提交）不算文档单：没有证据时重建。
        assert!(!documentation_only(&[]));
    }

    use std::time::Duration;

    /// 一个在构建阶段就睡着的 crate：`build.rs` 睡够，`cargo build --release`
    /// 必定超过一秒的预算，而慢的原因握在测试手里，与机器快慢无关。
    fn write_slow_build_crate(root: &std::path::Path) {
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"budget-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
             \n[[bin]]\nname = \"budget-probe\"\npath = \"src/main.rs\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        std::fs::write(
            root.join("build.rs"),
            "fn main() {\n    std::thread::sleep(std::time::Duration::from_secs(30));\n}\n",
        )
        .unwrap();
    }

    /// 一条停在半路、既不输出也烧不动 CPU 的构建：静默是一条**归因**，不是一次判决。
    ///
    /// 静默不杀之后（属主 2026-11-23），执行器不会因为它安静而收掉它——它跑完就是
    /// 跑完，结局是 `Built` 而不是 `Stalled`。归因那一侧（卡在什么状态、等在哪、该
    /// 做什么）由 `cog-core` 的 `a_child_that_goes_quiet_is_described_not_stopped`
    /// 钉住；这条用例钉的是执行器这一侧不再拿时钟把它砍掉。
    ///
    /// 真跑一次 `cargo build --release`：夹具的 `build.rs` 睡 30 秒，期间一个字节都不
    /// 输出、CPU 时间一 tick 都不涨。种子只种在这个测试里，并持着进程级的那把锁。
    ///
    /// 槽位传 `None`：这个测试量的是判据本身，不是闸门。
    #[tokio::test]
    async fn a_build_that_goes_quiet_is_waited_on_instead_of_killed() {
        let _guard = cog_core::progress::async_test_lock().await;
        cog_core::progress::reset_for_tests();
        cog_core::progress::seed_gaps_for_tests(
            Duration::from_millis(50),
            cog_core::progress::SAMPLE_FLOOR,
        );

        let root = tempfile::tempdir().unwrap();
        write_slow_build_crate(root.path());

        let deployer = EvolutionDeployer::new(root.path(), root.path(), root.path())
            .with_binary_name("budget-probe");

        deployer
            .run_cargo_build(root.path(), None, "change-quiet-probe", None)
            .await
            .expect("安静不是判停的理由：构建跑完就是跑完");
        assert!(
            matches!(deployer.last_build_ending(), Some(BuildEnding::Built(_))),
            "安静地跑完的构建，结局是 Built，不是被砍掉：{:?}",
            deployer.last_build_ending()
        );
        cog_core::progress::reset_for_tests();
    }

    /// The self-generated commit is the one this repository would otherwise
    /// make about itself in a form it forbids: the trailer is invisible until
    /// the commit is already in the history the release tag carries.
    #[test]
    fn a_self_generated_commit_carries_no_attribution_trailer() {
        let message = self_evolution_commit_message("change-abc123");
        assert!(
            message.starts_with("feat(evolution): apply self-generated change change-abc123"),
            "the subject has to name the change it applies: {message}"
        );
        let lowered = message.to_lowercase();
        for forbidden in ["co-authored-by", "generated with", "claude", "anthropic"] {
            assert!(
                !lowered.contains(forbidden),
                "a self-generated commit must not carry {forbidden:?}: {message}"
            );
        }
    }

    /// The other half: the message must carry the landing trailer, because
    /// nothing else on the production path writes one.
    ///
    /// Read the way the reading reads it -- a line whose trimmed text starts
    /// with the trailer constant, taking the next whitespace-delimited token as
    /// the id -- rather than substring-matching the id somewhere in the body.
    /// A message that mentioned the id only inside the subject would pass a
    /// substring check and still deliver nothing.
    #[test]
    fn a_self_generated_commit_names_the_change_it_lands() {
        let message = self_evolution_commit_message("change-ledger-367c97da26b1a416-3f9a2b1c");
        let named: Vec<&str> = message
            .lines()
            .filter_map(|line| line.trim().strip_prefix(cog_core::LANDING_TRAILER))
            .filter_map(|rest| rest.split_whitespace().next())
            .collect();
        assert_eq!(
            named,
            vec!["change-ledger-367c97da26b1a416-3f9a2b1c"],
            "the change ledger finds a delivery only through this trailer: {message}"
        );
    }

    /// 两个写同一个 `CARGO_TARGET_DIR` 的构建器必须用同一个 `CARGO_HOME`。
    ///
    /// cargo 按来源目录给注册表包编身份：同一个 crate 从两个 cargo home 取来就是
    /// 两个包，谁也不认谁在共享 target 里的产物。实测两条路分别是
    /// `/opt/cogneva/sandbox/cargo-home` 与镜像里的 `/usr/local/cargo`，于是每次
    /// 轮到进化这一侧，aws-lc-sys、cranelift_codegen 这些早就编过的 crate 又重编
    /// 一遍——共享 target 名存实亡，而那一次构建占的是唯一那把构建槽。
    #[test]
    fn the_release_build_uses_the_cargo_home_the_mainline_builder_uses() {
        let env = release_build_env(Some(Path::new("/shared/target")));
        let home = env
            .iter()
            .find(|(name, _)| *name == "CARGO_HOME")
            .map(|(_, value)| value.clone())
            .expect("release 构建必须钉住 CARGO_HOME，否则它继承的是镜像那个");
        assert_eq!(
            home,
            std::ffi::OsString::from(crate::mainline_deployer::CARGO_HOME_PVC),
            "两个构建器各用一个 cargo home，共享 target 里就各有一份同一个 crate"
        );
        assert!(
            env.iter().any(|(name, value)| *name == "CARGO_TARGET_DIR"
                && value == std::ffi::OsStr::new("/shared/target")),
            "共享 target 仍然要传：钉 CARGO_HOME 不是把这一项换掉"
        );
    }

    #[test]
    fn build_artifact_fields() {
        let artifact = BuildArtifact {
            change_id: "change-123".into(),
            commit_hash: "abc123".into(),
            new_binary_path: PathBuf::from("/tmp/cogneva.new"),
            build_duration_secs: 42,
        };
        assert_eq!(artifact.change_id, "change-123");
        assert_eq!(artifact.commit_hash, "abc123");
    }
}
