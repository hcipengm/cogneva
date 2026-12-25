//! Change application pipeline for L2 self-evolution.
//!
//! A refused build slot stays an error: the tests never ran, the change was never judged, and the caller retries it.
//! Responsibilities:
//! - Scan `change_dir` for `.diff` files (unified diff format).
//! - Validate every affected path: must exist, must live inside the workspace,
//!   and must not point to build/config/deployment files.
//! - Apply changes with `git apply`, run the configured test command (the
//!   default judges this Rust workspace), and roll back on failure.
//! - Report results by updating the evolution status.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cog_core::{CandidateOutcome, ChangeCandidate, ChangeCandidateStore, SFError, SFResult};
use tracing::{info, warn};

use crate::types::{EvolutionKind, EvolutionResult, EvolutionStatus};
use crate::EvolutionEngine;

/// Environment the verification test process is allowed to inherit.
///
/// The verdict has to be a function of the change alone. An inherited
/// environment lets the deployment's own configuration reach the assertions
/// (its endpoints, claim names, feature flags), so the same change is accepted
/// on one deployment and rejected on another. Everything listed here is what
/// it takes to launch the toolchain and find its caches; nothing that
/// describes a deployment.
///
/// A compiler *wrapper* is deliberately not on the list even though it belongs
/// to neither category. A wrapper is a substitution of the compiler, so what
/// the verification builds would be whatever the parent process's build
/// configuration says it is — and a wrapper that only serves the build that
/// set it does not merely change the answer, it fails outright: a missing
/// compiler makes every verification fail, so every change is rejected for a
/// reason that has nothing to do with the change. The pipeline cannot tell a
/// transparent cache from a substitution, and this is not a place to guess.
/// Compile speed for a verification comes from the shared target directory
/// instead, which the pipeline sets itself.
const VERIFICATION_ENV_PASSTHROUGH: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "LANG",
    "LC_ALL",
    "LANGUAGE",
    "TZ",
    "TERM",
    "TMPDIR",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    // 工具链从哪里取：刷新那两趟（`rustup check` 与按版本号装那一趟）要用它们。
    // 不传的话镜像从镜像源装的工具链，判的时候却去打官方源——CN 侧那一次就是
    // 几十秒起、超时就退化成"没刷成"。它们说的是工具链来源，不是这次验证要判的东西。
    "RUSTUP_DIST_SERVER",
    "RUSTUP_UPDATE_ROOT",
    "RUSTFLAGS",
    "SCCACHE_DIR",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    // 编译宽度。它不是「部署的配置进判据」那条规则的例外对象——它不改变判什么，
    // 只改变判的时候同时开几个 rustc。要传它是因为它是这台机器上唯一能把一次验证的
    // 内存峰值压下来的旋钮：实测 2026-11-07，进化 Pod 六小时工作集峰值 15.96 GiB 顶着
    // 16 GiB 的容器上限（实测 2026-11-07），构建占去了大半个窗口（闸门被持有时占
    // 78%），于是第二个变更任务接上去就是 OOM 而不是排队。收窄宽度会让验证变慢，
    // 而慢只是占闸门久一点，闸门余量 32% 还够；顶到内存上限则是两条在跑的一起死。
    "CARGO_BUILD_JOBS",
];

/// The formatter this workspace's deployments ran while the stage was
/// hardcoded, in the three forms the stage needs: a probe that settles whether
/// there is a formatter to ask at all, a check that answers whether the tree is
/// what it produces, and the rewrite that makes it so.
///
/// A deployment that is not a Rust workspace declares its own in
/// `self_evolution.fmt_check_command` — one command, the check, because a
/// declared formatter is not assumed to be able to rewrite anything. The probe
/// has no declared counterpart: a command that cannot be started is already the
/// answer it exists to give.
const BUILTIN_FMT_PROBE: &[&str] = &["cargo", "fmt", "--version"];
const BUILTIN_FMT_CHECK: &[&str] = &["cargo", "fmt", "--all", "--", "--check"];
const BUILTIN_FMT_CONFORM: &[&str] = &["cargo", "fmt", "--all"];

/// 一条变更要跑几条 WebUI 准入命令：声明里通常只有一条（装依赖 + 打包）。
///
/// 这是一个**条数**，不是一个时长：每一条自己按「还在不在动」判，时长来自实测
/// 窗口（[`progress_window_secs`]）。
// cap: fixed — 条数不是时长：每条命令各自按动静判，时长由实测窗口供给；这个数只数「要跑几条」
// keep: 删掉后一次变更的准入预算少了这一条，滚动会在跑到一半时超预算；由「只数要跑几条」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const WEB_ADMISSION_RUNS_PER_CHANGE: u64 = 1;

/// 一条变更跑几趟工具链供给（`rustup install`）。
// cap: fixed — 同上，是条数：几趟供给各占一个自己的实测窗口，不按钟收尾
// keep: 删掉后工具链那趟不计入预算，预算在最后一趟才被撞破；由「几趟供给各占一个自己的实测窗口」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const TOOLCHAIN_RUNS_PER_CHANGE: u64 = 1;

/// The linter this workspace's deployments ran while the stage was hardcoded.
/// `--message-format=json` is what makes its findings comparable against the
/// lines a change wrote, and it changes what the run says, not what it finds.
///
/// Every other argument is the CI check job's, `--all-targets` included, and
/// that one is not a detail: without it the run checks only the library and
/// binary targets and leaves the test targets out of the compile, so a change
/// whose only offence is in a test target passes the stage and dies in the job
/// -- which is the whole of what this stage exists to prevent. The two commands
/// are held equal by [`tests::the_stages_linter_is_the_ci_jobs_linter`] rather
/// than by this comment: a comment cannot go red.
const BUILTIN_LINT: &[&str] = &[
    "cargo",
    "check",
    "--keep-going",
    "--workspace",
    "--message-format=json",
    "--all-targets",
];

/// The compiler-level warning policy of the built-in check, passed through
/// `RUSTFLAGS` because `cargo check` does not take rustc flags after `--`.
/// Warnings promoted here are the compiler's own (dead code, unused paths);
/// clippy-only lints stay on the remote CI job.
const BUILTIN_LINT_RUSTFLAGS: &str = "-D warnings";

/// The sentence a change's own record carries when its deployment declares no
/// linter.
///
/// A linter that never ran and a linter that ran and found nothing are
/// different readings, and only one of them is true here: declaring none is
/// that fact, written where the verdict is read, rather than left to be
/// inferred from a run that was never refused.
const NO_LINTER_NOTE: &str =
    "This deployment declares no linter: the change was not checked against one.";

/// The built-in linter as it is named in a change's evidence: the command a
/// reader recognises, not the full argv that carries `--message-format=json`
/// and `--keep-going`.
///
/// The scope stays in: a reader of the evidence is being told which files were
/// judged, and "test targets too" is part of that answer. What is dropped is
/// only what this stage adds to the *report* -- the machine-readable format and
/// the keep-going flag.
const BUILTIN_LINT_LINE: &str = "cargo check --workspace --all-targets";

/// [`ChangePipeline::run_cargo_fmt`] 里最多几趟命令：探针、判、改写、复判。
/// 判干净就提前返回，所以这是上界不是次数。
// cap: fixed — 探针、判、改写、复判四趟；判干净就提前返回，所以是上界不是次数
// keep: 删掉后格式那几趟只剩一个估数，预算低估出三趟命令的钱；由「探针、判、改写、复判四趟」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const FMT_CMDS_PER_RUN_FMT: u64 = 4;

/// 判这笔改动的格式化之前，先把这一侧的工具链对到 stable 的最新一次发布。
///
/// 为什么刷新的必须是**判据这一侧**：这个镜像自己就是上一版 stable 编出来的，而它只在
/// 「有变更落地」时才重建。stable 一发布，判据就落后了——旧的 rustfmt 改写出来的形状
/// 新的判它红，于是没有变更落得住，没有落地就没有重建，判据一直旧下去。2026-11-06 实测
/// 卡在这条环上：镜像里 rustfmt 1.9.0、CI 判的是 1.10.0，Format 每一笔都红，红的原因
/// 与提交内容无关。刷一趟把环打开：改写这笔改动的那把 rustfmt 与 CI 那把是同一次发布。
///
/// 刷新**不能**用 `rustup update stable`。stable 那份工具链在镜像的只读下层，update 的
/// rollback 要把一个个下层**目录** rename 到别处，overlay 给 `EXDEV`：实测
/// `could not rename 'component' file …: Invalid cross-device link (os error 18)`。
/// 于是这条刷新自上线起一次都没成功过——它判的是「命令跑完了没有」，而命令每次都
/// 以一句 rollback 错误结束，那句错误被写进证据、然后被当成「这一侧环境不行」放行。
/// 判据因此一直停在镜像那一版 1.98.1（2026-09-01），而 CI（`dtolnay/rust-toolchain@stable`）
/// 判 1.99.1：rustfmt 与 clippy 各差一次发布。症状不是「格式偶尔判错」，是**每一笔
/// 改动都可能在上游被判红**，红的原因与提交内容无关，红了就回退——revert 率就是这么来的。
///
/// 所以改成按版本号装一份**新的**工具链：目录是新建的（不在下层），没有 rename；
/// 判的时候用 `RUSTUP_TOOLCHAIN` 指到它。版本号不钉死——每次判之前从 `rustup check`
/// 读当前 stable 是哪一版，CI 拿到哪一版，这一侧就是哪一版。
const BUILTIN_TOOLCHAIN_CHECK: &[&str] = &["rustup", "check"];

/// `run_cargo_fmt` 之外直接跑的格式化命令有几趟。
///
/// 两趟，都在它之前：apply 之前读一次「这棵树本来就是格式化过的样子吗」，以及更早
/// 那一趟定工具链的刷新（[`ChangePipeline::refresh_builtin_toolchain`]）。
///
/// 刷新必须排在基线检查之前，不只是「也在前面」：基线读的是一个比较——
/// `cargo fmt --all -- --check` 在这棵树上是绿还是红——而比较的两边得是同一把
/// rustfmt。用镜像那一把读基线、用装好的那一把改写，改写过的每一行都会出现在
/// diff 里，于是 linter 落在这些行上的报告会被记成这条变更写的。
// cap: fixed — 基线检查一趟，定工具链的刷新一趟
// keep: 删掉后基线检查与工具链刷新两趟不计入，预算在变更之外先被花掉；由「基线一趟、定工具链一趟」兜住
const FMT_CMDS_OUTSIDE_RUN_FMT: u64 = 2;

/// `run_cargo_fmt` 在一条变更里最多被调用几次：apply 之后那趟，加上测试失败后
/// 读基线失败集合的那趟，门禁失败后读基线的那趟，再加 linter 红了读基线的那趟。
///
/// 四段基线各跑各的：测试红了要读一次，门禁红了要读一次，linter 报了东西也要读
/// 一次（摘掉改动之后同一棵树要能重新编译），而这三次不一定在同一条变更上发生。
/// 数的是上界，所以按加起来算。
// cap: fixed — apply 之后那趟，加测试、门禁、linter 三处读基线各一趟
// keep: 删掉后 apply 之后的格式趟不计入，加测试、门禁、linter 三处读基线的支出一并失踪；由「apply 后那趟加三处读基线」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const FMT_RUNS_PER_CHANGE: u64 = 4;

/// 格式化这一段一条变更跑几趟命令：`run_cargo_fmt` 里那几趟，加外面那两趟
/// （基线检查、定工具链的刷新）。
///
/// `the_one_change_wall_counts_every_call_site_it_names` 数着源码里的调用点守着
/// 这几个数，免得加了新调用点而界还停在旧值上。
pub(crate) const FMT_COMMANDS_PER_CHANGE: u64 =
    FMT_CMDS_OUTSIDE_RUN_FMT + FMT_RUNS_PER_CHANGE * FMT_CMDS_PER_RUN_FMT;

/// 一段活最长能持续多久：静默超过「这个部署见过的最长一步」它就已被判停、已被
/// 杀了（`cog_core::declared_wall::stall`），所以一段活不可能比它更长。
///
/// 量不到（样本还没到 `SAMPLE_FLOOR`）时退回一个看门狗周期：那时什么都判不了，
/// 而「什么都不判」在存活读数上不能读成 0——0 会让每一轮健康的工作都越界。
pub(crate) fn progress_window_secs() -> u64 {
    cog_core::progress::longest_gap()
        .map(|gap| gap.as_secs())
        .unwrap_or(0)
        .max(cog_core::progress::WATCH_TICK.as_secs())
}

/// 一条变更要跑几条**测试那一类**的命令：`run_cargo_clippy` 一条，
/// `run_test_command` 两条（套件一条，测试失败后读基线失败集合再一条），
/// 加上 linter 报了东西之后要读的那趟基线（把改动摘掉、同一条命令再跑一遍）。
/// 最后这一条只在红的路上付，租约按上界算，所以也算进来。
// cap: fixed — clippy 一条加测试命令两条，加读 linter 基线那一条
// keep: 删掉后 clippy 与测试命令的开支不进入预算，变更跑到测试那一格才知道超了；由「clippy 一条、测试两条、读 linter 基线一条」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const TEST_RUNS_PER_CHANGE: u64 = 4;

/// **构建那一类**里的那一条：发布构建，它的 acquire 在 `evolution_deployer` 里。
// cap: fixed — 这一类的命令只有发布构建那一条
// keep: 删掉后发布构建这一条不进入预算，最贵的一趟成了预算外支出；由「这一类的命令只有发布构建那一条」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const BUILD_RUNS_PER_CHANGE: u64 = 1;

/// 一条变更跑几段门禁：判定那一段，以及红了之后读基线的那一段。
// cap: fixed — 判定一段 + 门禁失败后读基线一段
// keep: 删掉后门禁的两段支出不计入预算，失败后读基线那一段变成预算外；由「判定一段＋失败后读基线一段」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const REPO_GATE_RUNS_PER_CHANGE: u64 = 2;

/// CI 工作流文件，门禁清单的唯一来源。
const CI_WORKFLOW_FILE: &str = ".github/workflows/ci.yml";

/// 工作流里一条门禁命令的启动器。壳脚本、python 判据、node 判据都算：门是什么
/// 语言写的一句都不是，它判的是不是整棵树才是一句。
const CI_GATE_LAUNCHERS: &[&str] = &["bash", "sh", "python3", "python", "node"];

/// 判据脚本的路径标记：名字以 `check-` 开头、住在某个 `scripts/` 目录下的脚本。
///
/// 不写死 `deploy/scripts/`：判据住在 `deploy/scripts/` 和 `.github/scripts/` 两处，
/// 只认前者时后者那几条永远只在 CI 里开口——而它们判的同样是整棵树（私有标识、
/// 厂商名平等、README 的 trait 成员）。
const CI_GATE_SCRIPT_MARKER: &str = "scripts/check-";

/// 「只判不写」的调用旗标。`sync-static-manifests.sh --check` 这类脚本名里没有
/// `check-`，可它跑起来做的正是同一件事：把树里的东西与源比一遍，红了也不写。
const CI_GATE_JUDGE_FLAG: &str = "--check";

/// 一条变更上不受节拍约束的那几段活能有多长——一个心跳到下一个心跳之间最长的
/// 一段。加的是两块：
///
/// - 每条 gated 命令各排一次宿主构建槽。闸门每次排队给的界是 `gate_wait_secs`；
///   闸门关着时调用方传 0，那时 acquire 不排队。
/// - 每条命令各占用一段时间。命令本身没有按秒的界了：它跑到静默超过实测窗口才被
///   判停，所以一条命令最多占一个 [`progress_window_secs`]。段里几条命令就乘几。
///
/// 谁在读它：`reflection_change_verification` 把它声明成
/// [`cog_core::loop_health::Cadence::PeriodicWithWork`] 的工期界。**声明节拍的人
/// 和拿这个数当存活界的人，量的必须是同一段活**——所以这里加的全是强制那几段活
/// 的数，不是挑一个整数把规则按住。
pub(crate) fn one_change_wall_secs(gate_wait_secs: u64) -> u64 {
    // 每条 gated 命令恰好 acquire 一次，所以排队次数就是命令条数。
    let gate_waits = TEST_RUNS_PER_CHANGE + BUILD_RUNS_PER_CHANGE;
    let commands = TEST_RUNS_PER_CHANGE
        + BUILD_RUNS_PER_CHANGE
        + REPO_GATE_RUNS_PER_CHANGE
        + FMT_COMMANDS_PER_CHANGE
        + WEB_ADMISSION_RUNS_PER_CHANGE
        + TOOLCHAIN_RUNS_PER_CHANGE;
    gate_waits * gate_wait_secs + commands * progress_window_secs()
}

/// `rustup check` 对 stable 那一行的回答。
#[derive(Debug, PartialEq, Eq)]
enum StableRelease {
    /// 本机那份 stable 就是最新发布，判据与 CI 已经是同一把。
    Current,
    /// 最新发布是这一版，而它不在本机的 `stable` 里——要按这个版本号装一份新的。
    Install(String),
}

/// `rustup check` 说 stable 现在是哪一版。
///
/// 读的是 stable 那一行，不是整个输出：同一份输出里还有 beta 与 nightly 两行，把
/// 它们里的版本号当成 stable 就会装错版本，而装错版本的判据与 CI 仍然不是同一把。
///
/// 两种形状都要认，因为它们的答案不同：`Up to date : 1.99.1` 说的是「不用装」，
/// `Update available : 1.98.1 -> 1.99.1` 说的是「装箭头**后面**那个」。取错一边
/// 会把已经装着的旧版本再装一遍，然后拿它当判据——正是这条要修的那个病。
///
/// 认不出就回 `None`：「读不到」不是「已经是最新」，它要说成一句话进证据。
fn stable_release_from_check(output: &str) -> Option<StableRelease> {
    for line in output.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("stable") else {
            continue;
        };
        // `stable-x86_64-…` 与 `stable -` 两种写法都算这一行；`stablefoo` 不算。
        if !rest.starts_with('-') && !rest.starts_with(' ') {
            continue;
        }
        // 大小写照用的那两次实测都对：rustup 打的是小写 `update available:` /
        // `up to date :`，而人们的转述常写成大写。按小写比一次，两种都认。
        let lowered = line.to_lowercase();
        if lowered.contains("up to date") {
            return Some(StableRelease::Current);
        }
        if let Some((before, after)) = line.split_once("->") {
            let after = version_token(after)?;
            // 箭头两边同版：本机的 stable 就是「最新发布」，rustup 只是把同一次
            // 发布又列了一遍，装出来的东西与 stable 逐字节同源。2026-11-19 实测
            // 的现场：`stable-x86_64… - update available: 1.100.0 (0ef1bc386)
            // -> 1.100.0 (0ef1bc386)`，而本机 `rustc --version` 正是 1.100.0。
            // 按「装箭头后面那个」走会重新下载几百兆，装出来的仍与 stable 同一把。
            if version_token(before).as_deref() == Some(after.as_str()) {
                return Some(StableRelease::Current);
            }
            return Some(StableRelease::Install(after));
        }
        return None;
    }
    None
}

/// 一段文字里第一个形如 `1.99.1` 的词。
fn version_token(text: &str) -> Option<String> {
    text.split_whitespace()
        .map(|word| word.trim_matches(|c: char| !(c.is_ascii_digit() || c == '.')))
        .find(|word| {
            let mut parts = word.split('.');
            parts.clone().count() == 3
                && parts.all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_string)
}

/// 本机的 `RUSTUP_HOME` 里有没有这个发布的那份工具链，且**带着判据要用的那两个组件**。
///
/// 有就不再装：这条路径上一次下载是几百兆，而同一个 Pod 里判的每一笔变更都会走到这里。
/// 目录名带着目标三元组（`1.99.1-x86_64-unknown-linux-gnu`），所以按「以版本号加
/// 一个横杠开头」认，不按全名认。
///
/// 光有目录不算数。`rustup toolchain install` 默认只给 `cargo` 与 `rustc`，rustfmt 与
/// clippy 是要点名装的组件；一个残缺的目录在这里被读成「已经装好了」，指过去之后每一条
/// 格式化命令都起不来，而判据会把「这一侧没有 rustfmt」判成「这笔改动的格式不对」。
/// 装的那一趟本来就是幂等的（缺什么补什么），所以缺组件就让它再跑一趟。
///
/// 组件文件在也不算数：安装被超时或取消打断时，`bin/rustfmt` 与 `bin/cargo-clippy`
/// 都已经落盘，缺的却是 rustc 那份共享库——2026-11-19 门禁实测的现场是
/// `librustc_driver-*.so: cannot open shared object file`，而 `rustup component list`
/// 同一份目录上报 `missing manifest`。judge 把 `RUSTUP_TOOLCHAIN` 指过去之后，每一条
/// 格式化命令都起不来，14 条与格式无关的测试被读成「是这笔改动弄坏了它们」。
/// 判它起得来，只能真起一次。
fn provisioned_toolchain(release: &str) -> Option<PathBuf> {
    let home = std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".rustup")))?;
    provisioned_toolchain_in(&home, release)
}

/// [`provisioned_toolchain`] 的本体，`RUSTUP_HOME` 由调用者给。
///
/// 分成两层是为了让「装好了」这件事可以被数：往一个临时目录里摆一份工具链目录，
/// 就能问出这个函数认的是什么——不必去动进程的环境变量（那条路会让并行的测试互相
/// 踩，而且踩出来的失败与这条判据无关）。
/// 工具链目录里判据要用的那两个组件二进制。
///
/// 名字各写一遍：这份判断与真正起它的那一处必须指的是同一段路径，两次各写一份时
/// 改一处不会让另一处红——读不出来的那一侧只会安静地换成一棵空目录。
const TOOLCHAIN_BIN_DIR: &str = "bin";
const TOOLCHAIN_RUSTFMT: &str = "rustfmt";
const TOOLCHAIN_CLIPPY: &str = "cargo-clippy";

fn provisioned_toolchain_in(home: &Path, release: &str) -> Option<PathBuf> {
    let prefix = format!("{release}-");
    std::fs::read_dir(home.join("toolchains"))
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            let named = path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(&prefix));
            // 组件只写一遍：两处各写一份时，改一边而漏掉另一边，这里就会读成
            // 「装好了」或「没装」——两边都是对同一棵树的两个说法。
            let bin = path.join(TOOLCHAIN_BIN_DIR);
            named
                && bin.join(TOOLCHAIN_RUSTFMT).exists()
                && bin.join(TOOLCHAIN_CLIPPY).exists()
                && toolchain_starts(path)
        })
}

/// 这一份工具链起得来吗。
///
/// 起一次 `rustfmt --version` 看退出码：这是唯一不依赖 rustup 内部布局（manifest、
/// 组件目录、共享库放在哪）的判法，而判据后续要跑的正是这一把二进制。
fn toolchain_starts(dir: &Path) -> bool {
    std::process::Command::new(dir.join(TOOLCHAIN_BIN_DIR).join(TOOLCHAIN_RUSTFMT))
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Resolve the environment for the verification test process: the passthrough
/// set as reported by `get`, plus an explicit target directory.
///
/// Split out from the command so the rule can be checked without spawning
/// anything: a variable that describes the deployment must never reach an
/// assertion.
fn verification_env(
    get: impl Fn(&str) -> Option<String>,
    target_dir: Option<&Path>,
) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = VERIFICATION_ENV_PASSTHROUGH
        .iter()
        .filter_map(|key| get(key).map(|value| (key.to_string(), value)))
        .collect();
    if let Some(dir) = target_dir {
        env.push(("CARGO_TARGET_DIR".to_string(), dir.display().to_string()));
    }
    env
}

/// The workspace as cargo resolved it: `(package name, directory relative to
/// the worktree root)` for every member, which member is the assembly, and
/// `(dependent, dependency)` for every dependency edge between two members.
struct WorkspaceLayout {
    members: Vec<(String, String)>,
    assembly: Option<String>,
    /// Every kind of dependency, not just the normal ones: a dev-dependency
    /// links two members for `cargo test` exactly as a normal one links them
    /// for `cargo check`, and a change to the package on the left of the arrow
    /// is a change the package on the right is compiled against.
    edges: Vec<(String, String)>,
}

/// The packages a change's verification is confined to, or `None` for the whole
/// workspace.
///
/// The question this answers is the one every out-of-band change answers the
/// same way: a change that edits one crate is judged by that crate and by the
/// crates that depend on it, and the tree neither of those reaches is judged
/// after it lands. A pipeline that runs the whole workspace for each of them
/// makes the tree's size, not the change's size, the cost of every change — and
/// the tree only grows.
///
/// `members` is the workspace as cargo resolved it: `(package name, directory
/// relative to the worktree root)`. Every affected path has to belong to one of
/// them. A path outside all of them — the root manifest, `deploy/`, `prompts/`,
/// a root document — returns `None`, because those files are read by the build
/// of the whole tree rather than by one package's suite, and a scoped run would
/// not judge them at all. `None` is always the safe answer: it is exactly what
/// ran before there was a scope.
///
/// This is the direct owners only; [`with_dependents`] is what makes the scope
/// the one that catches a broken call site.
fn verification_packages(
    affected: &[String],
    members: &[(String, String)],
) -> Result<Vec<String>, String> {
    if members.is_empty() {
        return Err("workspace members could not be read".into());
    }
    if affected.is_empty() {
        return Ok(Vec::new());
    }
    let mut packages: Vec<String> = Vec::new();
    for path in affected {
        let normalized = path.strip_prefix("./").unwrap_or(path).replace('\\', "/");
        if normalized.starts_with('/') || normalized.split('/').any(|seg| seg == "..") {
            return Err(format!("path {path:?} is outside the workspace tree"));
        }
        // The longest member whose directory contains this path: nested members
        // are legal in a workspace, and the inner one is the package the file
        // is compiled into.
        let owner = members
            .iter()
            .filter(|(_, dir)| {
                dir.is_empty() || normalized == *dir || normalized.starts_with(&format!("{dir}/"))
            })
            .max_by_key(|(_, dir)| dir.len());
        let Some(owner) = owner else {
            // Paths outside any crate (deploy/, prompts/, root documents, root
            // manifests) have no cargo package of their own; local verification
            // skips the cargo stages and GitHub CI judges the full tree. A path
            // that looks like a crate but belongs to no member is unreadable
            // ownership, not an empty scope.
            if normalized.starts_with("crates/") {
                return Err(format!(
                    "path {path:?} is under crates/ but no workspace member owns it"
                ));
            }
            continue;
        };
        if !packages.iter().any(|known| known == &owner.0) {
            packages.push(owner.0.clone());
        }
    }
    Ok(packages)
}

/// Which workspace member a declared dependency points at, if any.
///
/// The path is what cargo resolved, so a renamed dependency (`cog-x = { package
/// = "cog-y" }`) still lands on the package it names. The name is the fallback
/// for the case where the worktree this run reads is reached through a symlink
/// cargo already followed, and both names are compared with `-` and `_` folded
/// together because cargo accepts either spelling. A dependency outside the
/// workspace — a crate from the registry, a path dependency in another tree —
/// is not a member and yields `None`: it is not a package this scope can ask
/// `-p` for.
fn dependency_target(
    dependency: &serde_json::Value,
    root: &Path,
    members: &[(String, String)],
) -> Option<String> {
    if let Some(path) = dependency.get("path").and_then(serde_json::Value::as_str) {
        if let Ok(relative) = Path::new(path).strip_prefix(root) {
            let dir = relative.to_string_lossy().replace('\\', "/");
            if let Some((name, _)) = members.iter().find(|(_, member)| *member == dir) {
                return Some(name.clone());
            }
        }
    }
    let name = dependency.get("name")?.as_str()?;
    members
        .iter()
        .find(|(member, _)| member.replace('_', "-") == name.replace('_', "-"))
        .map(|(member, _)| member.clone())
}

/// Widen `packages` to everything that depends on them, transitively.
///
/// This is the half a scope of "the packages the change edits" cannot answer:
/// a change to a public signature breaks its dependents' *compilation*, and
/// nothing in the edited package's own suite compiles them. The tree-wide CI
/// comes back red on a call site the change never opened, and the change has
/// already landed by then. Walking the edges forward is what makes the local
/// judgement the same judgement.
///
/// The closure is over all dependency kinds (see [`WorkspaceLayout::edges`]).
/// Order is stable: the direct owners first, in the order the change names
/// them, then dependents in the order cargo lists them.
fn with_dependents(packages: &mut Vec<String>, edges: &[(String, String)]) {
    let mut frontier = packages.clone();
    while let Some(dependency) = frontier.pop() {
        for (dependent, target) in edges {
            if *target != dependency || packages.iter().any(|known| known == dependent) {
                continue;
            }
            packages.push(dependent.clone());
            frontier.push(dependent.clone());
        }
    }
}

/// 一条变更的两组判据口径，按阶段分开。
///
/// 两组都是「改动落在的包 + 依赖了它们的包（传递闭包）」，这一批是所有问
/// 「这棵树还能不能编译、还能不能跑」的判据的最窄面：改一个函数的签名，红的是
/// 调用点，而调用点在依赖它的那些包里，被改的包自己的套件一条都不编译它们。
///
/// 两组仍然分开，因为测试面还要加装配件：源码树上的普查（一个值不许有两个名字、
/// 一个容量数字要写出来源、一个角色名只许拼在一个地方）住在装配件的测试套件里，
/// 按路径去读整个 `crates/`。它与被改的 crate 之间没有依赖边可走，走不到依赖方
/// 那一批里；不加它，这些人一条都不会执行，要等落地之后由 CI 判，而那时主干
/// 已经往前走了好几个版本，红的账记在别人头上。
struct VerificationScopes {
    /// 改动落在哪几个包上，加上依赖它们的包。空 = 这次改动不落在任何 cargo 包上。
    lint: Vec<String>,
    /// 改动的包本身；`Some([])` 表示没有要跑的本地 cargo 套件，`None` 表示这不是
    /// 一个 cargo 项目，按部署声明的测试命令原样跑（没有 `-p` 可收窄）。
    suite: Option<Vec<String>>,
}

impl VerificationScopes {
    fn empty() -> Self {
        Self {
            lint: Vec::new(),
            suite: Some(Vec::new()),
        }
    }

    fn unscoped_project() -> Self {
        Self {
            lint: Vec::new(),
            suite: None,
        }
    }
}

/// 这条变更欠不欠一次「先把红跑出来」。
///
/// 普通变更的判据只是「改完是绿的」：它不声称自己修的是某条特定的红，绿就是全部。
/// 而一条修上游 CI 红的变更带着一个额外的断言——「红的这一条我能在这台机器上先
/// 跑出来，改完再用同一条命令跑绿它」。这个断言今天只在题面里写着，没有任何东西
/// 验它；于是六个修订上可以是同一条红，每一个都交出了本地没跑过的版本。
///
/// 欠复现时，红与绿两半都在同一个便宜范围内跑：改动包按同一条命令去掉改动看红、
/// 加上改动看绿。全量套件是 GitHub CI 的判据，不在集群重跑。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedReproduction {
    /// 不欠：判据是改完绿。
    NotRequired,
    /// 欠：判据是去掉改动红、加上改动绿，同一条命令。
    Required,
}

impl RedReproduction {
    /// 哪个入口欠这一次复现。
    ///
    /// 按入口判，不按变更自己声明：一条会写「我不要这一条」的声明只能证明它希望
    /// 被怎么判，而这条门要的正是它管不了的那个读数。修上游 CI 红是唯一一个入口，
    /// 它的活就是从一条点名了的红出发——不欠它的那些入口本来就只说得出「改完是
    /// 绿的」，对它们要这一对读数就是把判据换成另一件事。
    pub fn for_intent(intent: Option<cog_core::EvolutionIntent>) -> Self {
        match intent {
            Some(cog_core::EvolutionIntent::CiFix) => Self::Required,
            _ => Self::NotRequired,
        }
    }
}

/// 工作流里的一条门禁命令。
struct RepoGateCommand {
    /// 与工作流里写的一样的一条命令：启动器、脚本，加上只由旗标构成的参数。
    /// 启动器要留着，因为判据不全是用 `bash` 跑的——`python3 deploy/scripts/
    /// check-*.py` 拿 `bash` 去启动，退出码 127，读起来正好是一条红了的门。
    argv: Vec<String>,
    /// 这条命令带着工作流现场才有的东西（`${range}` 一类）。带这种参数的门在
    /// 待判的这棵树上前提不成立，不跑，但要在读数里说出来。
    takes_arguments: bool,
}

impl RepoGateCommand {
    /// 读数里写的那条命令：证据的读者要认得出它对着的是工作流里的哪一行。
    fn line(&self) -> String {
        self.argv.join(" ")
    }
}

/// 一次门禁判定跑下来的结果。
///
/// 三支分开记，因为它们对这条变更说的不是一件事：过了的门说明这棵树在这些判据
/// 上自洽；红了的门是这条变更要回答的；`not_asked` 里的门**没被问过**——缺依赖、
/// 缺文件、用法不对，门自己退的是 2。把第三支并进第一支就是把「没问」读成「没
/// 问题」，并进第二支就是拿一个和变更无关的原因退掉它。
struct RepoGateRun {
    asked: Vec<String>,
    passed: usize,
    failed: Vec<(String, String)>,
    not_asked: Vec<(String, String)>,
    /// 这一段撞上了自己的墙钟界：剩下的门这一轮没轮到。
    interrupted: bool,
}

impl RepoGateRun {
    /// 写进变更证据的那句话。一项都没有时是空串——不写「门禁已通过」，因为那时
    /// 一条门也没问。
    fn note(&self) -> String {
        if self.asked.is_empty() && self.failed.is_empty() && self.not_asked.is_empty() {
            return String::new();
        }
        let mut line = format!(
            "CI 会跑的 {} 个门：{} 条过了，{} 条没成立",
            self.asked.len(),
            self.passed,
            self.failed.len()
        );
        if !self.not_asked.is_empty() {
            line.push_str(&format!(
                "，{} 条没被问过（{}）",
                self.not_asked.len(),
                self.not_asked
                    .iter()
                    .map(|(script, why)| format!("{script}: {why}"))
                    .collect::<Vec<_>>()
                    .join("；")
            ));
        }
        if self.interrupted {
            line.push_str("；这一段撞上墙钟界，剩下的门这一轮没轮到");
        }
        line
    }
}

/// 一行工作流里写着的那条门禁命令，或者没有。
///
/// 认两种写法：名字以 `check-` 开头、住在 `scripts/` 下的脚本（壳的、python 的都
/// 算），以及任何带 `--check` 的脚本调用——后一种脚本名里没有 `check-`，可它做的
/// 正是同一件事：把树判一遍、不写。
///
/// 启动器跟着命令一起留下。判据不全是用 `bash` 跑的：拿 `bash` 去启动一条
/// `.py` 判据，退出码是 127，读起来正好是一条红了的门。
fn gate_in_line(line: &str) -> Option<RepoGateCommand> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    for (at, token) in tokens.iter().enumerate() {
        let script = token.trim_matches(|c| c == '"' || c == '\'');
        let is_script = script.ends_with(".sh") || script.ends_with(".py");
        if !is_script || !script.contains("scripts/") {
            continue;
        }
        let launched = at > 0 && CI_GATE_LAUNCHERS.contains(&tokens[at - 1]);
        // 这一行的命令到壳的分隔符为止；后面接的是工作流的下一条命令。
        let args_end = tokens[at + 1..]
            .iter()
            .position(|t| matches!(*t, "&&" | "||" | ";" | "|" | ">" | ">>") || t.starts_with('#'))
            .map(|n| at + 1 + n)
            .unwrap_or(tokens.len());
        let args: Vec<&str> = tokens[at + 1..args_end]
            .iter()
            .map(|arg| arg.trim_matches(|c| c == '"' || c == '\''))
            .collect();
        let named_like_a_gate = script.contains(CI_GATE_SCRIPT_MARKER);
        let judged_by_flag = args.contains(&CI_GATE_JUDGE_FLAG);
        if !named_like_a_gate && !judged_by_flag {
            continue;
        }
        let mut argv: Vec<String> = Vec::new();
        if launched {
            argv.push(tokens[at - 1].to_string());
        }
        argv.push(script.to_string());
        argv.extend(args.iter().map(|arg| (*arg).to_string()));
        // 旗标是判据的一部分（`--check` 就是「只判不写」），别的参数是工作流现场
        // 才有的东西（`${range}` 一类），这棵待判的树上给不出来。
        let takes_arguments = args.iter().any(|arg| !arg.starts_with('-'));
        return Some(RepoGateCommand {
            argv,
            takes_arguments,
        });
    }
    None
}

/// 输出的最后一行非空文本，用于说清一个门为什么说自己跑不了。
fn last_line_of(text: &str) -> &str {
    text.lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .trim()
}

/// 输出的尾巴：门禁的报告是给人读的，前面大半是它读过的清单，红的那句在末尾。
fn tail_of(text: &str) -> String {
    // cap: fixed — 够装下几组失败各自的收尾行（每组通常一两行），又不至于把整份
    // keep: 删掉后一次失败要把所有收尾行都留在结果里，结果被日志淹没；由「够装几组失败的收尾行」兜住
    // 日志倒进提示词；没有测量能定这个数，它只决定「交回去的是结尾还是全文」。
    const KEPT: usize = 40;
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(KEPT);
    lines[start..].join("\n")
}

fn scopes_for(
    affected: &[String],
    _layout: &WorkspaceLayout,
) -> Result<VerificationScopes, String> {
    // The assembly's full suite runs on GitHub CI; the layout keeps the field
    // for the reader that names the deployed binary, without widening local
    // verification to it.
    let _ = _layout.assembly.as_deref();
    let changed = verification_packages(affected, &_layout.members)?;
    if changed.is_empty() {
        return Ok(VerificationScopes::empty());
    }
    let mut lint = changed.clone();
    with_dependents(&mut lint, &_layout.edges);
    // Local verification is cheap only: affected package type checks and the
    // tests of the changed packages themselves. The assembly suite and the
    // linter run on GitHub CI.
    Ok(VerificationScopes {
        lint,
        suite: Some(changed),
    })
}

/// Whether this `cargo metadata` package is the one that builds the binary the
/// deployment runs.
///
/// Read from the target cargo reports, so a renamed crate is still found, and
/// the binary's name comes from the same constant the deployer builds and
/// installs by.
fn builds_the_deployed_binary(package: &serde_json::Value) -> bool {
    package
        .get("targets")
        .and_then(|targets| targets.as_array())
        .map(|targets| {
            targets.iter().any(|target| {
                let is_bin = target
                    .get("kind")
                    .and_then(|kind| kind.as_array())
                    .map(|kind| kind.iter().any(|k| k.as_str() == Some("bin")))
                    .unwrap_or(false);
                is_bin
                    && target.get("name").and_then(|name| name.as_str())
                        == Some(cog_core::paths::APP_BINARY_NAME)
            })
        })
        .unwrap_or(false)
}

/// The argv of a cargo command, with `--workspace` replaced by one `-p` per
/// package.
///
/// Only the word that names the scope is swapped. Every other argument —
/// `--no-fail-fast`, `--all-targets`, the message format — says
/// *how* the run judges, not *what* it judges, and dropping one of them to save
/// a flag would be exactly the kind of silent weakening this gate exists to
/// prevent. A command whose program is not `cargo`, or that carries no
/// `--workspace`, is returned untouched: a program this pipeline does not
/// understand must not have its arguments rewritten by guesswork.
fn lint_command_line_for(packages: Option<&[String]>) -> String {
    let Some(packages) = packages else {
        return BUILTIN_LINT_LINE.to_string();
    };
    let line: Vec<String> = BUILTIN_LINT_LINE.split(' ').map(str::to_string).collect();
    scoped_argv(&line, packages).join(" ")
}

fn scoped_argv(argv: &[String], packages: &[String]) -> Vec<String> {
    if argv.first().map(String::as_str) != Some("cargo") {
        return argv.to_vec();
    }
    let Some(position) = argv.iter().position(|arg| arg == "--workspace") else {
        return argv.to_vec();
    };
    let mut scoped: Vec<String> = argv[..position].to_vec();
    for package in packages {
        scoped.push("-p".to_string());
        scoped.push(package.clone());
    }
    scoped.extend_from_slice(&argv[position + 1..]);
    scoped
}

/// What the pipeline decided about one change.
///
/// The cause travels with the refusal instead of sitting beside it as a second
/// field, so a refused change without a reason cannot be built: every caller
/// that dispatches on the verdict has the criterion in hand, and no caller has
/// to re-derive it by matching on prose. The prose stays in
/// [`ApplyResult::test_output`] for whoever reads the record; it is not the
/// protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeVerdict {
    /// The change is applied, or held for review, and nothing refused it.
    Passed,
    /// A deterministic criterion refused it. The change is not going to start
    /// fitting the tree by being tried again, so the caller retires it — unless
    /// the cause is one that names the run rather than the artifact, which is
    /// the caller's call to make.
    Refused(cog_core::RejectionCause),
}

impl ChangeVerdict {
    pub fn passed(&self) -> bool {
        matches!(self, Self::Passed)
    }

    /// The criterion that refused the change, if one did.
    pub fn cause(&self) -> Option<cog_core::RejectionCause> {
        match self {
            Self::Passed => None,
            Self::Refused(cause) => Some(*cause),
        }
    }
}

/// Result of applying and testing a single change.
#[derive(Debug, Clone)]
pub struct ApplyResult {
    pub change_id: String,
    pub files_changed: Vec<PathBuf>,
    pub verdict: ChangeVerdict,
    pub test_output: String,
    pub new_status: EvolutionStatus,
    /// Whether the formatter had to rewrite this tree before the verdict was
    /// reached. Read from the verdict's own result rather than inferred from
    /// the evidence: it is the count of changes that arrived unformatted, which
    /// is a fact about the producer, and text meant to be read by a person is
    /// not a reading a counter can be derived from.
    pub reformatted: bool,
    /// How many tests this revision was already failing when the change was let
    /// through despite a failing run.
    ///
    /// Zero for every ordinary verdict, including a refused one: this counts
    /// only the runs where the suite failed and none of the failures belonged
    /// to the change. It is carried here for the same reason `reformatted` is —
    /// it is the count of a thing that happened, and a count read out of the
    /// failure text would be a number nobody could alert on. A run of changes
    /// with this above zero is the reading that a mainline is red, which is
    /// otherwise invisible: each change looks fine on its own.
    pub pre_existing_failures: usize,
    /// 这条变更被路由到哪些门。
    ///
    /// 档位在这里算一次，之后由消费方取用、不重算：判据面是从一棵 checkout
    /// 上读出来的，而 apply 之后这棵树还会被下游继续改写。早期早退（在算档位
    /// 之前就返回的几次拒绝）没有档位可言，故为 `None`。
    pub tiering: Option<crate::criteria_face::Tiering>,
}

/// What a failing whole-suite run says about the change that was applied.
///
/// The distinction is the whole point of reading the tree's own baseline: a
/// test that fails with and without the change says nothing about the change,
/// and convicting the change of it costs a generation that was already paid
/// for — and, on a tree that is red, convicts every change, including the one
/// that would turn it green.
#[derive(Debug)]
enum FailureAttribution {
    /// Every failing test fails on the untouched tree too.
    PreExisting(Vec<String>),
    /// These tests fail only once the change is applied.
    Introduced(Vec<String>),
    /// The run failed without naming a test — a build failure, or a harness
    /// that died. There is nothing to compare against the baseline, and the
    /// change is the only difference from it.
    NotATestFailure,
}

/// Which tests a revision fails with no change applied, the revision they were
/// read at, and the packages whose suite produced them.
///
/// Named because it travels through a lock and three methods, and spelling it
/// out each time hides which part is the reading. The package list is part of
/// the key, not decoration: a baseline read over one crate's suite does not
/// contain the other crates' tests at all, so reusing it for a change scoped
/// somewhere else would read every pre-existing failure in that other scope as
/// one this change introduced — the exact false conviction the comparison
/// exists to prevent. Empty means the whole workspace.
type BaselineFailures = Option<(String, Vec<String>, BTreeSet<String>)>;

/// How a change's diff meets the tree it is about to be applied to.
///
/// A patch keeps the branch it was generated against in its context lines; the
/// branch does not wait for it. Which of the two applies is a fact about the
/// generator's aim, not about whether the change is right, so it is recorded
/// rather than flattened into "applied".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    /// Every hunk's context still matches: plain `git apply`.
    Direct,
    /// Some context line has moved, but the patch still merges cleanly against
    /// the blobs it was generated from: `git apply --3way`.
    ThreeWay,
}

impl ApplyMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::ThreeWay => "three_way",
        }
    }
}

/// What this deployment's formatting stage read for a tree.
#[derive(Debug)]
enum FormatVerdict {
    /// The tree is what the formatter produces. `rewritten` says whether the
    /// stage had to conform it — only the built-in formatter can. `note` is
    /// what the change's own record carries about the stage: a sentence for a
    /// deployment that declares its own formatter or none, because a change
    /// verified without a formatter has to be readable as that, and a sentence
    /// for the built-in one when the toolchain it comes from could not be
    /// brought to the release CI judges with — a green read from a stale
    /// judge is exactly the record someone needs when CI then calls the same
    /// tree red.
    Conformed { rewritten: bool, note: String },
    /// The tree is not what the formatter produces. The change is refused, and
    /// this is the evidence the refusal carries.
    Differs(String),
}

/// What this deployment's lint stage read for a tree.
#[derive(Debug)]
enum LintVerdict {
    /// The linter found nothing on this tree. The string is the sentence the
    /// change's record carries.
    Clean(String),
    /// The linter reports on this tree in the compiler's diagnostic
    /// interchange, which is the one form whose findings can be compared
    /// against the lines the change wrote. `line` is the command, so the note
    /// this produces names the judge that spoke rather than this crate's.
    Attributable { line: String, output: String },
    /// The linter reports on this tree in a form nothing here can compare, so
    /// no finding can be shown to be the tree's own.
    Unattributable(String),
    /// The linter exited non-zero and said nothing this stage can read: not one
    /// diagnostic in the compiler's interchange, on a linter that always speaks
    /// it. A run that exits non-zero under `RUSTFLAGS=-D warnings` always emits at least
    /// one diagnostic, so the absence of diagnostics is the absence of a
    /// judgement -- the command was not found, the toolchain would not start,
    /// or the run died before the tree was read. Kept apart from
    /// [`Self::Attributable`] because an empty set of findings from a judge that
    /// never spoke reads exactly like a clean tree, and only one of those is a
    /// measurement.
    Unmeasured(String),
    /// This deployment declares no linter.
    NotDeclared,
}

/// Pipeline that turns validated code changes into tested source changes.
#[derive(Clone)]
pub struct ChangePipeline {
    project_root: PathBuf,
    change_dir: PathBuf,
    auto_apply: bool,
    /// 待落地队列的正本：一条只追加的事件流。
    ///
    /// 队列曾经就是那个目录，状态活在写它的进程内存里，重启后一条已经判过的
    /// 变更与一条刚生成的读起来一样。写者由本进程在 `start` 时从服务表挂上
    /// （[`attach_process_candidates`]）；夹具用 [`Self::with_candidates`] 挂一份
    /// 内存实现，这样并发跑的用例各用各的队列。
    candidates: Option<Arc<dyn ChangeCandidateStore>>,
    /// The command that judges a change, as argv. Comes from the deployment's
    /// `self_evolution.test_command`; the default judges a Rust workspace, so a
    /// project that is not one has to say so here rather than be judged by a
    /// command that cannot run in its tree.
    test_command: Vec<String>,
    /// The command that judges the tree's formatting, when the deployment
    /// declares one. `None` means this workspace's own formatter, which is the
    /// built-in pair below: it answers both whether the tree is what it
    /// produces and the rewrite that makes it so.
    fmt_check_command: Option<Vec<String>>,
    /// The command that lints the tree, when the deployment declares one.
    /// `None` means this workspace's own linter, the only one whose findings
    /// this pipeline can compare against the lines the change wrote.
    lint_command: Option<Vec<String>>,
    /// 定批的读取器。可选：没有事件流的部署没有可比的批次，判据退成「不判」。
    ///
    /// 它在这里的理由只有一个：构建槽是这一整条流水线上最贵的动作，而「这一笔是不是
    /// 当前那一轮钉住的那批里的一条」这件事，只有在**取槽之前**问才不会白付一次构建。
    rounds: Option<std::sync::Arc<dyn cog_core::RoundEvents>>,
    /// The executable admission conditions for changes that touch `deploy/**`.
    /// `None` means this deployment declared none, and such a change is
    /// refused by name rather than sent to a person.
    deploy_admission: Option<cog_core::DeployAdmissionConfig>,
    /// The executable admission conditions for changes that touch `web/src/**`.
    /// `None` means this deployment declared none, and such a change is refused
    /// by name rather than sent to a person.
    web_admission: Option<cog_core::WebAdmissionConfig>,
    promotion_policy: Option<crate::PromotionGateConfig>,
    /// 共享 CARGO_TARGET_DIR：把编译产物留在工作树之外，临时工作树用完即弃
    /// 也不会丢增量缓存。
    target_dir: Option<PathBuf>,
    /// Where the runs this pipeline bounds report what they did against the
    /// budget. Absent for a pipeline nothing observes — the tests and the admin
    /// service build their own — and an absent sink reports nothing rather than
    /// reporting a budget nobody enforced.
    budget: Option<Arc<crate::verification_budget::VerificationBudget>>,
    /// Which tests fail on this workdir's revision with no change applied,
    /// keyed by the revision they were read at.
    ///
    /// Telling "this change broke a test" from "this test was already broken"
    /// takes a second run of the same suite on the untouched tree. That reading
    /// is a property of the tree, not of any one change, so it is kept until
    /// the revision moves: a tree that is already red costs one extra run, not
    /// one per change. Losing it to a restart costs time and nothing else —
    /// it is recomputed from the same tree.
    baseline_failures: Arc<tokio::sync::Mutex<BaselineFailures>>,
    /// 判据这一侧的工具链指向哪个发布，`None` 是「就用镜像里那一版」。
    ///
    /// 由 [`Self::refresh_builtin_toolchain`] 填：它先问 `rustup check` 当前 stable
    /// 是哪一版，再确保那一版装在一个新建的工具链目录里，然后把版本号记在这里。
    /// 之后这一条变更的每一条验证命令都带上 `RUSTUP_TOOLCHAIN=<版本>`——刷新的意义
    /// 只在它真的被判据用到时才成立，刷新的结果没人用等于没刷。
    judge_toolchain: Arc<std::sync::Mutex<Option<String>>>,
    /// 这一条变更的工具链是否已经问过（成功、失败都算问过）。
    ///
    /// 与 `judge_toolchain` 分开：「用镜像那一把」也是一种决定，它没有版本号可记，
    /// 而只按 `judge_toolchain` 是否为空判断会让每一趟格式化都把安装重试一遍。
    toolchain_decided: Arc<std::sync::atomic::AtomicBool>,
    /// 问完之后写进证据的那句话（`None` 是问成了）。
    ///
    /// 记住它是因为问的时机与写的时机不在一处：问在第一条判据之前，写在那几趟
    /// 格式化攒出来的证据里。只记「问过没问过」而不记「问出什么」，结果就是刷新的
    /// 失败在那唯一一次记录里消失。
    toolchain_note: Arc<std::sync::Mutex<Option<String>>>,
    /// 变更忠实度读数的去处。判定与读数同源：这个 oracle 就是这里的
    /// `git apply --check`，所以读数放在这里而不是生成侧——生成侧那份是同一
    /// 事实的第二份判据。缺席时读数只进日志，丢聚合不该让 apply 失败。
    metrics: Option<MetricsSink>,
    /// Whether the tier cells have been laid down at zero yet.
    ///
    /// A tier that never fired and a tier reading that was never wired are the
    /// same absent series otherwise, and only the second is a defect. The cells
    /// are seeded on the first change the pipeline tiers rather than at
    /// construction, because a process that tiers nothing has no distribution to
    /// report — an all-zero cross product there would read as a fleet that
    /// routed everything to the cheapest tier.
    tier_cells_seeded: Arc<std::sync::atomic::AtomicBool>,
    /// Whether the kind cells have been written at zero yet. Seeded on the
    /// first dispatch for the same reason the tier cells are: before any change
    /// has been dispatched there is no distribution to report, and an all-zero
    /// product would read as a fleet whose projects all declared the built-in.
    project_kind_cells_seeded: Arc<std::sync::atomic::AtomicBool>,
}

/// 一个 metrics 句柄，连同给它写的 `Debug`。
///
/// `ChangePipeline` 派生 `Debug`，而 trait object 没有 `Debug`；这个包装把
/// 「有没有接读数」印成一个词，而不是把整个 sink 展开进日志行。
#[derive(Clone)]
struct MetricsSink(Arc<dyn cog_core::MetricsBackend>);

impl std::fmt::Debug for MetricsSink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MetricsSink(..)")
    }
}

/// 变更目录下放「已经离开待办队列」那一半的目录名。
const RETIRED_SUBDIR: &str = "retired";

/// Where a change goes once it has left the pending queue.
///
/// Written by the retire step, read by the listing, the content reader and the
/// retire predicate: five spellings of one directory, and the ones that lose a
/// rename answer "no such change" rather than failing.
pub(crate) fn retired_dir(change_dir: &Path) -> PathBuf {
    change_dir.join(RETIRED_SUBDIR)
}

/// The timestamp a change carries when no record states one.
///
/// A `.diff` written before the record mechanism existed has no creation time
/// anywhere, and the alternatives are both worse than saying so: a timestamp
/// taken from the file's own metadata is a claim the filesystem, not the
/// change, is making (a copy or a restore rewrites it), and the moment of the
/// read is a claim that changes every pass and orders the listing by when it
/// was looked at. The minimum representable instant is not a time any change
/// was made at; it sorts such a change behind every one whose record does
/// state a time, which is the only ordering claim that follows from "no record
/// knows".
pub(crate) const UNKNOWN_CREATED_AT: chrono::DateTime<chrono::Utc> =
    chrono::DateTime::<chrono::Utc>::MIN_UTC;

/// 本进程的队列写者。
///
/// 为什么要有进程级的那一份：管线在这份进程里不止一处被造出来（插件 init 的那条、
/// 执行器为每个请求造的那条），而队列的写者只有一个。逐条构造点各传一次，漏传的
/// 那处会以「没有写者」静默失败；一个进程一份，挂上的那一刻之后每一条管线都看得见。
///
/// 夹具不走这里：并发跑的用例共用一个进程，共用一份队列会让一个用例的候选出现在
/// 另一个用例的待办里。它们用 [`ChangePipeline::with_candidates`] 各挂各的。
static PROCESS_CANDIDATES: std::sync::OnceLock<Arc<dyn ChangeCandidateStore>> =
    std::sync::OnceLock::new();

/// 挂上本进程的队列写者。第二次挂以及更晚的调用是空操作。
///
/// 返回是否由这一次挂上：部署里它只在 `start` 调一次，而「已经挂过」与「这一跑
/// 挂上了」在日志里必须分得开，否则一个没挂上的进程看起来也像挂上了。
pub fn attach_process_candidates(store: Arc<dyn ChangeCandidateStore>) -> bool {
    PROCESS_CANDIDATES.set(store).is_ok()
}

/// 夹具用的一条管线：队列挂一份内存实现。
///
/// 每条用例各挂各的：并发跑的用例共用一个进程，共用一份队列会让一个用例的候选
/// 出现在另一个用例的待办里，而两边都是绿的——绿的来源不同。
#[cfg(test)]
pub(crate) fn test_pipeline(
    project_root: impl Into<PathBuf>,
    change_dir: impl Into<PathBuf>,
    auto_apply: bool,
) -> ChangePipeline {
    ChangePipeline::new(project_root, change_dir, auto_apply)
        .with_candidates(Arc::new(cog_test_support::MemoryCandidateStore::new()))
}

/// 夹具用的一份队列写者，给需要自己挂（比如同时给引擎与管线）的用例。
#[cfg(test)]
pub(crate) fn test_candidates() -> Arc<dyn ChangeCandidateStore> {
    Arc::new(cog_test_support::MemoryCandidateStore::new())
}

/// 这个进程的队列写者，给没有自己那一份的调用方（引擎、执行器）。
pub(crate) fn process_candidates() -> Option<Arc<dyn ChangeCandidateStore>> {
    PROCESS_CANDIDATES.get().cloned()
}

/// 把一条变更记进队列：候选事件一条，它自己的状态词一条。
///
/// 两个写者（引擎与管线）走同一条路，因为它们是同一件事的两个入口：一边在
/// 生成时记下候选，另一边在状态变化时追加事件。分成两份实现会让「第一次记录」
/// 与「之后的状态」在两条路径上各拼一次 `kind` / `status` 的词。
pub(crate) async fn record_change(
    store: &Arc<dyn ChangeCandidateStore>,
    result: &EvolutionResult,
) -> SFResult<()> {
    let status = status_word(result.status);
    store
        .record(&ChangeCandidate {
            artifact_id: result.artifact_id.clone(),
            kind: kind_word(result.kind),
            description: result.description.clone(),
            // 正文随候选一起进事件：`.diff` 从此只是导出工件，盘丢了也能重放出来。
            // 状态更新那几条事件不带正文（`record` 只收第一次），所以它只写一遍。
            content: result.content.clone(),
            created_at: result.created_at,
            eval_summary: result.eval_summary.clone(),
            tiering: result
                .tiering
                .as_ref()
                .and_then(|tiering| serde_json::to_string(tiering).ok()),
            // 发起这次演化的那件活一路带到变更事实上；没有它就是 None。
            unit_of_work: result.unit_of_work.clone(),
            recorded_status: status.clone(),
            status: "candidate".to_string(),
            decision_reason: None,
            event_id: String::new(),
        })
        .await?;
    store.transition(&result.artifact_id, &status, "").await
}

/// 一个状态词在事件里的拼写。
///
/// 拼写从枚举的序列化里取，不在这里手抄一份：手抄的那份在改名之后仍然编译得过，
/// 只是把新状态写成一个谁也不认得的老词，而读的人会把它当成「这一条还没记录」。
fn status_word(status: EvolutionStatus) -> String {
    serde_json::to_value(status)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "unrecorded".to_string())
}

/// 一个产物种类在事件里的拼写。理由同 [`status_word`]。
fn kind_word(kind: EvolutionKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| "code_change".to_string())
}

/// 从队列里的一行还原成引擎认的那条变更。
///
/// 状态词读不懂时记成 `Unrecorded`，而不是猜一个：这个变体的意思正是「这一行
/// 没说出它走到了哪一步」，而猜成 `CompileChecked` 会让一条谁也没验过的变更
/// 看起来可以落地。
fn result_from_candidate(candidate: &ChangeCandidate) -> EvolutionResult {
    let kind =
        serde_json::from_value::<EvolutionKind>(serde_json::Value::String(candidate.kind.clone()))
            .unwrap_or(EvolutionKind::CodeChange);
    let status = serde_json::from_value::<EvolutionStatus>(serde_json::Value::String(
        candidate.recorded_status.clone(),
    ))
    .unwrap_or(EvolutionStatus::Unrecorded);
    EvolutionResult {
        // 这一格随候选往返：从候选里读出来的那一版，仍然属于同一个目标；
        // 写成 None 会把「谁要的」在重放/重投的那一刻丢掉。
        unit_of_work: candidate.unit_of_work.clone(),
        kind,
        artifact_id: candidate.artifact_id.clone(),
        description: candidate.description.clone(),
        content: candidate.content.clone(),
        status,
        created_at: candidate.created_at,
        eval_summary: candidate.eval_summary.clone(),
        tiering: candidate
            .tiering
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok()),
    }
}

impl ChangePipeline {
    pub fn new(
        project_root: impl Into<PathBuf>,
        change_dir: impl Into<PathBuf>,
        auto_apply: bool,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            change_dir: change_dir.into(),
            auto_apply,
            candidates: None,
            test_command: cog_core::SelfEvolutionConfig::default().test_command,
            fmt_check_command: None,
            lint_command: None,
            rounds: None,
            deploy_admission: None,
            web_admission: None,
            promotion_policy: None,
            target_dir: None,
            budget: None,
            baseline_failures: Arc::new(tokio::sync::Mutex::new(None)),
            judge_toolchain: Arc::new(std::sync::Mutex::new(None)),
            toolchain_decided: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            toolchain_note: Arc::new(std::sync::Mutex::new(None)),
            metrics: None,
            tier_cells_seeded: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            project_kind_cells_seeded: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// Where the per-artifact fidelity readings go.
    pub fn with_metrics(mut self, metrics: Arc<dyn cog_core::MetricsBackend>) -> Self {
        self.metrics = Some(MetricsSink(metrics));
        self
    }

    /// 接上「当前那一轮钉住了哪一批」。接上之后，取构建槽之前会先问这一笔在不在批里；
    /// 不接就是「没有批次」——没有事件流的部署照样跑，只是不判这一条。
    pub fn with_rounds(mut self, rounds: Arc<dyn cog_core::RoundEvents>) -> Self {
        self.rounds = Some(rounds);
        self
    }

    /// Attach the observation sink the cost of each verification run is
    /// reported to.
    ///
    /// It no longer carries a wall: a run is judged by whether it is still
    /// moving, not by how long it has been running. The sink still gets the
    /// measured duration of every run that finished, which is what the cost
    /// reading is made of.
    pub fn with_verification_budget(
        mut self,
        budget: Arc<crate::verification_budget::VerificationBudget>,
    ) -> Self {
        self.budget = Some(budget);
        self
    }

    pub fn with_target_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.target_dir = Some(dir.into());
        self
    }

    /// 构造时给定的默认工作目录。未接分配器的调用方据此退回进程工作目录，
    /// 接了分配器的调用方一律改用分配出来的工作树。
    pub fn project_root(&self) -> &std::path::Path {
        &self.project_root
    }

    /// The deployment's test command. Taken from the config where the pipeline
    /// is built, not defaulted here, so the command recorded in a change's
    /// evidence is the one the deployment configured.
    pub fn with_test_command(mut self, command: Vec<String>) -> Self {
        self.test_command = command;
        self
    }

    /// The deployment's formatter, when it declares one. `None` keeps this
    /// workspace's own; an empty list is a deployment declaring it has none.
    pub fn with_fmt_check_command(mut self, command: Option<Vec<String>>) -> Self {
        self.fmt_check_command = command;
        self
    }

    /// The deployment's linter, when it declares one. `None` keeps this
    /// workspace's own; an empty list is a deployment declaring it has none.
    pub fn with_lint_command(mut self, command: Option<Vec<String>>) -> Self {
        self.lint_command = command;
        self
    }

    /// The executable conditions a change touching `deploy/**` has to clear.
    /// `None` means the deployment declared none, which is a refusal with a
    /// reason, not a fallback to a person.
    pub fn with_deploy_admission(
        mut self,
        config: Option<cog_core::DeployAdmissionConfig>,
    ) -> Self {
        self.deploy_admission = config;
        self
    }

    /// The executable conditions a change touching `web/src/**` has to clear.
    /// `None` means the deployment declared none, which is a refusal with a
    /// reason, not a fallback to a person.
    pub fn with_web_admission(mut self, config: Option<cog_core::WebAdmissionConfig>) -> Self {
        self.web_admission = config;
        self
    }

    /// Which families this deployment can judge, read off the declarations this
    /// pipeline will actually execute.
    ///
    /// Single-sourced on purpose: the promotion gate refuses a family it cannot
    /// judge, and this is where "cannot" is answered — from the same field the
    /// stage below runs. A second reading from configuration would let the gate
    /// admit a change the stage then has no command for.
    fn verifiable_families(&self) -> crate::promotion_gate::VerifiableFamilies {
        crate::promotion_gate::VerifiableFamilies {
            web: self
                .web_admission
                .as_ref()
                .is_some_and(|c| c.is_executable()),
        }
    }

    pub fn with_auto_apply(mut self, auto_apply: bool) -> Self {
        self.auto_apply = auto_apply;
        self
    }

    /// 晋级门入口校验：黑名单文件（依赖清单/密钥材料）在应用前直接
    /// 拒收，连沙盒执行管线都不让进。
    pub fn with_promotion_policy(mut self, policy: crate::PromotionGateConfig) -> Self {
        self.promotion_policy = Some(policy);
        self
    }

    /// List code changes that are ready to be applied to the working tree.
    /// Scans `change_dir` for `.diff` files and treats each one as a unified diff.
    /// This survives process restarts better than the in-memory
    /// `EvolutionEngine` results map.
    ///
    /// Each change's state comes from the record beside it, which is the copy a
    /// restart cannot lose; the resident index is consulted first only because
    /// it is the same information without a read, and it is written through to
    /// the record so the two cannot say different things. A `.diff` with no
    /// record is not read as `CompileChecked`: nothing here knows what happened
    /// to it, and calling it compiled is what let a change nobody had judged
    /// look like one that had passed. Its status is the honest unknown, which
    /// is still verified, and the verification's conclusion is written back so
    /// the state is answered rather than left standing.
    pub async fn pending_changes(
        &self,
        engine: Option<&EvolutionEngine>,
    ) -> SFResult<Vec<EvolutionResult>> {
        let mut results = Vec::new();
        let mut entries = tokio::fs::read_dir(&self.change_dir).await.map_err(|e| {
            SFError::IO(format!(
                "Failed to read change dir {}: {}",
                self.change_dir.display(),
                e
            ))
        })?;

        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| SFError::IO(format!("Failed to read change dir entry: {}", e)))?
        {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("diff") {
                continue;
            }

            let content = tokio::fs::read_to_string(&path).await.map_err(|e| {
                SFError::IO(format!("Failed to read change {}: {}", path.display(), e))
            })?;

            let artifact_id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("unknown")
                .to_string();

            // The engine knows this change's own status and the goal it was
            // generated for, and holding it in memory is the same fact as the
            // record on disk; the record is what answers when the engine does
            // not know the change at all.
            let resident = match engine {
                Some(engine) => engine.get_result(&artifact_id).await,
                None => None,
            };
            let record = match resident {
                Some(record) => Some(record),
                None => self.read_change_record(&artifact_id).await,
            };

            let (status, description, created_at) = match record {
                Some(record) => (
                    record.status,
                    if record.description.trim().is_empty() {
                        format!("Code change from {}", path.display())
                    } else {
                        record.description
                    },
                    record.created_at,
                ),
                // A `.diff` written before the record existed. Nothing states
                // when it was made, so nothing here claims a time for it: the
                // sentinel says "not known" rather than inventing an instant
                // from the file's own metadata.
                None => (
                    EvolutionStatus::Unrecorded,
                    format!("Code change from {}", path.display()),
                    UNKNOWN_CREATED_AT,
                ),
            };

            if !matches!(
                status,
                EvolutionStatus::CompileChecked
                    | EvolutionStatus::AwaitingReview
                    | EvolutionStatus::Unrecorded
            ) {
                continue;
            }

            results.push(EvolutionResult {
                unit_of_work: None,
                kind: EvolutionKind::CodeChange,
                artifact_id,
                description,
                content,
                status,
                created_at,
                eval_summary: None,
                tiering: None,
            });
        }

        results.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        Ok(results)
    }

    /// 挂上这条管线自己的队列写者。夹具用；部署里挂的是本进程那一份。
    pub fn with_candidates(mut self, candidates: Arc<dyn ChangeCandidateStore>) -> Self {
        self.candidates = Some(candidates);
        self
    }

    /// 这个进程的队列写者：管线自己挂的那份，或者进程级的那份。
    fn candidate_store(&self) -> Option<Arc<dyn ChangeCandidateStore>> {
        self.candidates
            .clone()
            .or_else(|| PROCESS_CANDIDATES.get().cloned())
    }

    /// 把一条变更记进队列：候选事件一条，自己的状态词一条。
    ///
    /// 落两个事件而不是改一格：候选的身份、描述、正文与生成时刻是**发生过的
    /// 一次**，写第二遍不该改写它；状态是另一条事实，会变，于是它是一条又一条
    /// 事件，读的时候取最新的那条。这一步失败要往上抛：调用方已经改了内存里的
    /// 状态，而库里没有对应的事件，等于这条变更在重启之后退回更早的状态。
    pub async fn write_change_record(&self, result: &EvolutionResult) -> SFResult<()> {
        let Some(candidates) = self.candidate_store() else {
            return Err(SFError::Config(
                "no change candidate store is attached to this process: the queue's author is the event stream, and without a writer there is no queue".to_string(),
            ));
        };
        let status = status_word(result.status);
        candidates
            .record(&ChangeCandidate {
                unit_of_work: None,
                artifact_id: result.artifact_id.clone(),
                kind: kind_word(result.kind),
                description: result.description.clone(),
                content: String::new(),
                created_at: result.created_at,
                eval_summary: result.eval_summary.clone(),
                tiering: result
                    .tiering
                    .as_ref()
                    .and_then(|tiering| serde_json::to_string(tiering).ok()),
                recorded_status: status.clone(),
                status: "candidate".to_string(),
                decision_reason: None,
                event_id: String::new(),
            })
            .await?;
        candidates
            .transition(&result.artifact_id, &status, "")
            .await
    }

    /// 读一条变更此刻的样子。读不到就是读不到，读出错也是读不到——调用方
    /// （列表、内容读取）对两者都没有更好的处置。
    pub async fn read_change_record(&self, artifact_id: &str) -> Option<EvolutionResult> {
        let candidate = self.candidate_store()?.read(artifact_id).await.ok()??;
        Some(result_from_candidate(&candidate))
    }

    /// 队列里与已定案的全部变更，最新的在前。
    ///
    /// 这是列表能读的那一面：候选活在库里，不带进程内存的状态，因而重启不会让
    /// 一条已经判过的变更重新出现。
    /// 队列里与已定案的全部变更，最新的在前。
    ///
    /// 读不出来要往上抛，不能折成一张空表：这份记录是列表里「已经退场的那一半」
    /// 的唯一来源，因此「队列读不出」与「一条已退场的都没有」在调用方必须是两
    /// 件事——折叠成空表时，一次读失败会让管理面安安静静地少掉每一条已落地的
    /// 变更，而没有任何一处说得出少了什么。
    pub async fn known_change_records(&self) -> SFResult<Vec<EvolutionResult>> {
        let Some(candidates) = self.candidate_store() else {
            return Ok(Vec::new());
        };
        let mut records: Vec<EvolutionResult> = candidates
            .all()
            .await?
            .iter()
            .map(result_from_candidate)
            .collect();
        records.sort_by_key(|record| std::cmp::Reverse(record.created_at));
        Ok(records)
    }

    /// 这条变更是否已经离开待办队列。
    ///
    /// 判据是**库里那一条事件**，不是盘上有没有文件：一份没人删掉的 `.diff`
    /// 曾被读成「这条变更还在队列里」，于是一条永远不可能应用的变更每轮重试。
    /// 读不出队列时按「还没退役」处理——宁可多留一条内存记录，也不要丢掉一条
    /// 还没定案的变更的状态。
    pub async fn artifact_is_retired(&self, artifact_id: &str) -> bool {
        let Some(candidates) = self.candidate_store() else {
            return false;
        };
        match candidates.read(artifact_id).await {
            Ok(Some(candidate)) => !candidate.is_pending(),
            _ => false,
        }
    }

    /// 读回一条变更的 diff 正文。
    ///
    /// 正文在库里（候选事件的 `attributes`），盘上的 `.diff` 只是**导出工件**：
    /// 应用与落地读它，但「这条变更是什么」不以它为准。库里读不到时退回盘上那份，
    /// 那是历史留下的、还没导入的旧文件。
    pub async fn read_change_content(&self, artifact_id: &str) -> Option<String> {
        let stored = match self.candidate_store() {
            Some(candidates) => candidates.read(artifact_id).await.ok().flatten(),
            None => None,
        };
        if let Some(candidate) = stored {
            if !candidate.content.is_empty() {
                return Some(candidate.content);
            }
        }
        let pending = self.change_dir.join(format!("{artifact_id}.diff"));
        if let Ok(text) = tokio::fs::read_to_string(&pending).await {
            return Some(text);
        }
        let retired = retired_dir(&self.change_dir).join(format!("{artifact_id}.diff"));
        tokio::fs::read_to_string(retired).await.ok()
    }

    /// Take a change out of the pending queue.
    ///
    /// 定案是**又一条事件**（`change_accepted` / `change_rejected`），不是改一格：
    /// 队列里「在不在」由事件回答，因而重启之后同一条变更不会重新变成候选。
    /// 盘上的 `.diff` 跟着挪进 `retired/`，那是导出工件，方便事后翻看——
    /// 它不是判据，挪不动也不影响「这条变更已经定案」。
    pub async fn retire_change(
        &self,
        artifact_id: &str,
        outcome: CandidateOutcome,
        reason: &str,
    ) -> SFResult<()> {
        // 先定案再挪文件：反过来的话，一次挪不动就会让一条永远不可能应用的变更
        // 仍然出现在待办里，而它已经在盘上换了地方。
        let store = self.candidate_store().ok_or_else(|| {
            SFError::Config(
                "no change candidate store is attached to this process: refusing to retire a change the queue cannot record"
                    .to_string(),
            )
        })?;

        let from = self.change_dir.join(format!("{artifact_id}.diff"));
        // 队列里没有这条候选、盘上也没有它：退役一条不存在的变更是空操作，不是
        // 错误——「退役一条不在队列里的」与「退役一条已经退役过的」是同一件事。
        let in_queue = matches!(store.read(artifact_id).await, Ok(Some(_)));
        if !in_queue && !from.exists() {
            return Ok(());
        }
        store.decide(artifact_id, outcome, reason).await?;

        if !from.exists() {
            return Ok(());
        }

        let dir = retired_dir(&self.change_dir);
        tokio::fs::create_dir_all(&dir).await.map_err(|e| {
            SFError::IO(format!(
                "Failed to create retire dir {}: {}",
                dir.display(),
                e
            ))
        })?;

        let to = dir.join(format!("{artifact_id}.diff"));
        tokio::fs::rename(&from, &to).await.map_err(|e| {
            SFError::IO(format!("Failed to retire change {}: {}", from.display(), e))
        })?;

        info!(
            change_id = %artifact_id,
            outcome = ?outcome,
            reason = %reason,
            retired_to = %to.display(),
            "Change retired from the pending queue"
        );
        Ok(())
    }

    /// Apply a single change to the working tree and run the workspace test suite.
    ///
    /// On success:
    /// - if `auto_apply` is true, the working tree is left dirty and ready for
    ///   `git commit` by the deployer;
    /// - if `auto_apply` is false, the working tree is rolled back to a clean
    ///   state and the change stays `AwaitingReview` for manual approval.
    ///
    /// On test failure the working tree is always rolled back.
    pub async fn apply_and_test(&self, change: &EvolutionResult) -> SFResult<ApplyResult> {
        self.apply_and_test_in(change, &self.project_root).await
    }

    /// 在指定工作树里应用并测试变更。每轮演进取一棵临时工作树，处理后归还，
    /// 因而这里不能沿用构造时的固定目录。
    pub async fn apply_and_test_in(
        &self,
        change: &EvolutionResult,
        workdir: &Path,
    ) -> SFResult<ApplyResult> {
        self.apply_and_test_requiring(change, workdir, RedReproduction::NotRequired)
            .await
    }

    /// 在指定工作树里应用并测试变更，并按 [`RedReproduction`] 决定要不要先在这棵树
    /// 上把那条红跑出来。
    ///
    /// 判据的形状是「同一条命令、同一棵树，去掉改动是红的，加上改动是绿的」。绿本身
    /// 从来不是问题所在——一条改在别处的变更也能让整棵树变绿——所以只有这一对读数
    /// 才能把「这条红被修好了」与「这条红没人再提」分开。
    pub async fn apply_and_test_requiring(
        &self,
        change: &EvolutionResult,
        workdir: &Path,
        reproduce: RedReproduction,
    ) -> SFResult<ApplyResult> {
        info!(change_id = %change.artifact_id, "Applying evolution change");

        // 判定类失败一律走 `Ok(ApplyResult { verdict: Refused(..), .. })`，`Err` 只留给
        // "管线没能对一个变更做出判定"（工作树脏、git 起不来这类环境问题）。调用方
        // 据此决定要不要把变更移出待处理队列：环境问题重试有意义，判定不是。把解析/
        // 校验的失败塞进 `Err` 会让这条界线失效——分不清"这个变更不行"和"现在这个
        // 环境不行"，一个有效变更可能因一次 git 抖动被永久退休。
        // `SFError::Validation` 是"对变更本身的断言"，其余变体是环境。
        let targets = match Self::parse_diff(&change.content) {
            Ok(targets) => targets,
            Err(SFError::Validation(e)) => {
                warn!(change_id = %change.artifact_id, error = %e, "Change is not a usable diff");
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed: Vec::new(),
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::MalformedDiff),
                    test_output: format!("Change is not a usable diff: {e}"),
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: None,
                });
            }
            Err(e) => return Err(e),
        };
        // 报告面记的是这次变更写了哪些文件；删除没有可写文件，不入此列。
        let files_changed: Vec<PathBuf> = targets
            .iter()
            .filter(|t| t.kind != cog_core::DiffTargetKind::Delete)
            .map(|t| PathBuf::from(&t.path))
            .collect();

        // 晋级门入口：黑名单命中（依赖清单/密钥材料）直接拒收，
        // 不做 apply、不跑测试，状态落 Rejected 留审计痕迹。判据面取全部目标
        // 含删除：删掉一份受保护文件与改写它同样要拦。
        if let Some(policy) = &self.promotion_policy {
            let files: Vec<String> = targets.iter().map(|t| t.path.replace('\\', "/")).collect();
            let diff_lines = crate::promotion_gate::count_diff_lines(&change.content);
            if let crate::GateVerdict::Reject { reason, .. } = crate::promotion_gate::classify(
                &files,
                diff_lines,
                policy,
                &self.verifiable_families(),
            ) {
                warn!(change_id = %change.artifact_id, reason = %reason, "Change rejected by promotion gate");
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::PromotionGateRefused),
                    test_output: format!("Promotion gate rejected: {reason}"),
                    new_status: EvolutionStatus::Rejected,
                    tiering: None,
                });
            }
        }

        // Which gates this change is entitled to, decided once, here, from what
        // it touches. The value is computed at this point and nowhere else: the
        // criteria face is read off a checkout at a moment, so a second
        // computation further down would be a second reading of a tree that may
        // have moved — and the two would disagree with no line of code saying
        // so. Whatever consumes this later takes the `Tiering` as an argument
        // rather than recomputing it.
        //
        // It is a reading today, not a gate: no gate's behaviour changes on it
        // yet. That is on purpose — the distribution has to accumulate before
        // anything is decided from it, and it can only accumulate while nothing
        // is reacting to it.
        let tiering = self.change_tier(workdir, &targets, &change.content);
        self.report_change_tier(&tiering).await;

        match Self::validate_change_files(&targets, workdir) {
            Ok(()) => {}
            Err(SFError::Validation(e)) => {
                warn!(change_id = %change.artifact_id, error = %e, "Change touches a file it may not");
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::ForbiddenPath),
                    test_output: format!("Change touches a forbidden or missing path: {e}"),
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                });
            }
            Err(e) => return Err(e),
        }

        // `description` is the field a change carries its goal in: the engine
        // sets it from the module it was asked to improve, and a landed change
        // from the goal the author submitted. Judging the artifact against it
        // is the only check here that can tell "this is not the file you meant"
        // from "this file is wrong", which no gate downstream of the diff can.
        if let Some(reason) = Self::intent_alignment_reason(&change.description, &targets, workdir)
        {
            warn!(change_id = %change.artifact_id, reason = %reason, "Change does not address the goal it was generated for");
            return Ok(ApplyResult {
                change_id: change.artifact_id.clone(),
                files_changed,
                reformatted: false,
                pre_existing_failures: 0,
                verdict: ChangeVerdict::Refused(cog_core::RejectionCause::IntentMismatch),
                test_output: format!("Change does not answer its goal: {reason}"),
                new_status: EvolutionStatus::ValidationFailed,
                tiering: Some(tiering.clone()),
            });
        }

        self.ensure_clean_workspace(workdir).await?;

        // Which landing recipe this change is dispatched under, read from the
        // project's own declaration and at this exact point: from here until
        // the diff is applied the tree is the revision the change is being
        // applied to, so this is the project saying what it is rather than the
        // change saying what it wants to be judged by. The order matters twice
        // over — the document is a path no change may write, so nothing is in
        // flight to read past, and reading the revision under test rather than
        // the deployment's checkout keeps the answer from describing a tree
        // that is not the one being judged whenever the running binary and the
        // checkout have moved apart.
        let declaration = crate::project_kind::declaration_in(workdir);
        let (project_kind, kind_source) = match declaration.resolved() {
            Ok(resolved) => resolved,
            Err(reason) => {
                warn!(
                    change_id = %change.artifact_id,
                    reason = %reason,
                    "The project's kind declaration cannot be dispatched on"
                );
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::ProjectKindUnusable),
                    test_output: format!(
                        "The project's kind declaration cannot be dispatched on: {reason}"
                    ),
                    new_status: EvolutionStatus::Rejected,
                    tiering: Some(tiering.clone()),
                });
            }
        };
        self.report_project_kind(project_kind, kind_source).await;

        let applies = self.git_apply_check(workdir, &change.content).await;
        // 读数在判词之后、早退之前：这一步的 oracle 与下面这道门是同一个
        // `git apply --check`，所以读数说的是「这份 diff 与目标树有多契合」，
        // 而不是另一套判定。只有整份 diff 直接贴合目标树才算「整份通过」：
        // 要靠三方合并才落得下去的那一份，逐块还是要分开量——它落下去靠的是
        // 原来的 blob，不是现在这几行。
        self.report_fidelity(
            workdir,
            &change.content,
            matches!(applies, Ok(ApplyMode::Direct)),
        )
        .await;
        if let Ok(mode) = applies {
            if mode == ApplyMode::ThreeWay {
                // 这一行是「分支在变更等着的这段时间里动了」的唯一读数：它不
                // 判负，但它是那条从生成到落地之间的延迟在多长、要不要去缩
                // 它，唯一看得到的地方。
                info!(
                    change_id = %change.artifact_id,
                    mode = mode.as_str(),
                    "change applied as a three-way merge"
                );
            }
        }
        if let Err(e) = applies {
            return Ok(ApplyResult {
                change_id: change.artifact_id.clone(),
                files_changed,
                reformatted: false,
                pre_existing_failures: 0,
                verdict: ChangeVerdict::Refused(apply_failure_cause(&e.to_string())),
                test_output: format!("Change pre-check failed: {}", e),
                new_status: EvolutionStatus::ValidationFailed,
                tiering: Some(tiering.clone()),
            });
        }

        // Whether this change's diff will be the only difference between the
        // tree the linter reads and its baseline.
        //
        // Read here, while the tree still is the baseline, because after the
        // change is applied the two writers are indistinguishable: the formatter
        // conforms the whole tree rather than only the change, so on a baseline
        // it would rewrite, the worktree diff carries that rewrite as well as
        // the change, and a lint sitting on a line the formatter rewrote would
        // be read as this change's — which is the one reading the criterion
        // exists to avoid. Nothing in the tree says which of the two wrote a
        // line after the fact, so the question is asked while it can still be
        // answered.
        //
        // Only the built-in formatter rewrites anything: a deployment that
        // declares a check, or no formatter at all, leaves this tree with one
        // writer by construction, and there is nothing to ask.
        // 判据这一侧的工具链先定下来，在**任何**判据之前。
        //
        // 下一句读的是「这棵树本来就是格式化过的样子吗」，而那是一个比较：比的两边
        // 必须是同一把 rustfmt。用镜像那一把读基线、再用装好的那一把改写，改写过的
        // 每一行都会出现在 worktree diff 里，于是 linter 落在这些行上的报告会被记成
        // 这条变更写的。刷新是幂等的——它问一趟 `rustup check`，发现那一版已经装好
        // 就直接用，所以 `run_cargo_fmt` 里那一趟留着不碍事。
        //
        // 声明了自己的格式化命令的部署不问这一句：那一把不是 cargo，`RUSTUP_TOOLCHAIN`
        // 对它没有意义。
        if self.fmt_check_command.is_none() {
            let _ = self.refresh_builtin_toolchain(workdir).await;
        }

        let baseline_is_conformed = match self.fmt_check_command {
            Some(_) => true,
            None => match self.run_cargo_fmt_cmd(workdir, BUILTIN_FMT_CHECK).await {
                Ok((clean, _)) => clean,
                Err(e) => {
                    warn!(
                        change_id = %change.artifact_id,
                        error = %e,
                        "Could not read whether this tree's baseline is what the formatter produces"
                    );
                    false
                }
            },
        };

        if let Err(e) = self.git_apply(workdir, &change.content).await {
            return Ok(ApplyResult {
                change_id: change.artifact_id.clone(),
                files_changed,
                reformatted: false,
                pre_existing_failures: 0,
                verdict: ChangeVerdict::Refused(cog_core::RejectionCause::ApplyFailed),
                test_output: format!("Change application failed: {}", e),
                new_status: EvolutionStatus::ValidationFailed,
                tiering: Some(tiering.clone()),
            });
        }

        // 部署拓扑这一族由可执行条件判，不由人判。判定放在应用之后：渲染和
        // parity 要读的正是被改过的那棵树。没有声明条件的部署，这一族就是拒收
        // ——「等人工」不是条件，一张没人认领的待办既不会落地也不会消失。
        if let Some(reason) = self
            .deploy_admission_reason(workdir, &targets, &change.content)
            .await?
        {
            warn!(
                change_id = %change.artifact_id,
                reason = %reason,
                "Change refused by the deployment admission conditions"
            );
            cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
            return Ok(ApplyResult {
                change_id: change.artifact_id.clone(),
                files_changed,
                reformatted: false,
                pre_existing_failures: 0,
                verdict: ChangeVerdict::Refused(cog_core::RejectionCause::DeployAdmissionFailed),
                test_output: reason,
                new_status: EvolutionStatus::ValidationFailed,
                tiering: Some(tiering.clone()),
            });
        }

        // WebUI 源码这一族的准入条件是前端构建，跑在**改过的**这棵树上是它唯一
        // 说得出答案的地方。位置与部署那一族相同、理由也相同；不同的是它下面接着
        // 的分支：只碰 `web/src/**` 的变更，Rust 那三段判的是它没写过的东西。
        let web_touched = Self::web_targets(&targets);
        if !web_touched.is_empty() {
            if let Some(reason) = self.web_admission_reason(workdir, &web_touched).await? {
                warn!(
                    change_id = %change.artifact_id,
                    reason = %reason,
                    "Change refused by the WebUI admission conditions"
                );
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::WebAdmissionFailed),
                    test_output: reason,
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                });
            }
            if web_touched.len() == targets.len() {
                return self
                    .finish_web_only(change, workdir, files_changed, tiering)
                    .await;
            }
        }

        // A change whose only effect is a default no deployment reads is refused
        // here, before the formatter and the linter, because both of those are
        // whole-tree compiles: the round this criterion saves is the one that
        // would have spent them proving a value nothing can reach.
        //
        // The worktree diff against `HEAD` is the change and nothing else at
        // this point — the formatter has not run yet, so it has not rewritten
        // the baseline into the same diff.
        if let Some(reason) = self
            .unreachable_default_reason(workdir, &change.content)
            .await
        {
            warn!(
                change_id = %change.artifact_id,
                "Change writes only defaults every shipped document overrides"
            );
            cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
            return Ok(ApplyResult {
                change_id: change.artifact_id.clone(),
                files_changed,
                reformatted: false,
                pre_existing_failures: 0,
                verdict: ChangeVerdict::Refused(cog_core::RejectionCause::UnreachableDefault),
                test_output: reason,
                new_status: EvolutionStatus::ValidationFailed,
                tiering: Some(tiering.clone()),
            });
        }

        // Conformed before it is compiled, and rolled back either way: a change
        // refused here must leave the tree as it found it, or the next run would
        // be verifying this one's leftovers.
        let (reformatted, fmt_note) = match self.judge_format(workdir).await {
            Ok(FormatVerdict::Conformed { rewritten, note }) => (rewritten, note),
            Ok(FormatVerdict::Differs(evidence)) => {
                warn!(
                    change_id = %change.artifact_id,
                    "Change is not what this deployment's formatter produces; rolling back"
                );
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::FormattingDiffers),
                    test_output: evidence,
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                });
            }
            Err(e) => {
                warn!(change_id = %change.artifact_id, error = %e, "the format check did not run");
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted: false,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::TestRunUnavailable),
                    test_output: format!("Failed to execute the format check: {}", e),
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                });
            }
        };

        // This tree's lints, minus the ones it already carried. Read before the
        // suite so a change the linter refuses is refused without also paying
        // for the suite: the linter is a whole-tree compile of its own — cargo
        // does not hand clippy's artifacts to the test run, they are built with
        // a wrapper — so the only place the stage can still save that second
        // compile is here, by refusing before it is spent.
        //
        // What is given up is the criterion's reach, not its evidence — a lint
        // on a line this change did not write is the tree's, and a tree that
        // does not compile is the suite's to answer for. Both are recorded
        // where the decision is made rather than left to be inferred from a
        // green run.
        // Which packages the two compiling stages below are confined to. Read
        // once, here, so the linter, the suite and the baseline that suite is
        // compared against are all the same run: a change judged by one crate's
        // tests and excused by the whole workspace's baseline would read every
        // failure in that crate as one it introduced.
        //
        // The two stages are not confined to the same set. The linter is
        // narrowed to the packages the change edits, because a lint on another
        // crate's line is not this change's. The suite is narrowed to the
        // changed packages too: the whole-tree contracts run on GitHub CI,
        // which is the authoritative full verification and not duplicated here.
        //
        // `None` is the whole workspace, which is what every change was judged
        // by before this scope existed and what a change touching anything
        // outside `crates/<member>/` still is.
        // Cluster verification is cheap for every change, including a claimed
        // CI-red fix: the same scoped command proves the red before and the
        // green after. Full-workspace tests belong to GitHub CI; widening here
        // would put the same criterion in two places.
        let scopes = match self.verification_scopes(workdir, &change.content).await {
            Ok(scopes) => scopes,
            Err(e) => {
                warn!(
                    change_id = %change.artifact_id,
                    error = %e,
                    "Could not scope local verification; reaching no verdict"
                );
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                return Err(e);
            }
        };
        if scopes.lint.is_empty() {
            info!(
                change_id = %change.artifact_id,
                "The change touches no cargo package; local cargo verification is skipped"
            );
        } else {
            info!(
                change_id = %change.artifact_id,
                packages = %scopes.lint.join(","),
                suite = %scopes
                    .suite
                    .as_ref()
                    .map(|packages| packages.join(","))
                    .unwrap_or_default(),
                "Change is verified against the packages it edits"
            );
        }

        let clippy_note = if scopes.lint.is_empty() {
            "no affected cargo package: local lint skipped, the full workspace check runs on GitHub CI".to_string()
        } else {
            match self
                .judge_lint(workdir, &change.artifact_id, Some(scopes.lint.as_slice()))
                .await
            {
                Ok(LintVerdict::Clean(note)) => note,
                Ok(LintVerdict::NotDeclared) => NO_LINTER_NOTE.to_string(),
                Ok(LintVerdict::Unattributable(evidence)) => {
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Ok(ApplyResult {
                        change_id: change.artifact_id.clone(),
                        files_changed,
                        reformatted,
                        pre_existing_failures: 0,
                        verdict: ChangeVerdict::Refused(cog_core::RejectionCause::LintRefused),
                        test_output: evidence,
                        new_status: EvolutionStatus::ValidationFailed,
                        tiering: Some(tiering.clone()),
                    });
                }
                Ok(LintVerdict::Unmeasured(evidence)) => {
                    // The stage did not get a reading of this tree, and a stage that
                    // did not read is not a change that failed it: the change stays
                    // for an attempt that can lint, rather than landing with a note
                    // that says "no diagnostics" about a run that never spoke.
                    warn!(
                        change_id = %change.artifact_id,
                        "The built-in linter reached no verdict; this change is not judged yet"
                    );
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Err(SFError::IO(evidence));
                }
                Ok(LintVerdict::Attributable { line, output }) => {
                    // A change is answerable for the lints reported on a line it
                    // wrote, and that reading needs a diff with one writer in it.
                    // Where the baseline is not what the formatter produces, the
                    // tree the linter read differs from its baseline by the
                    // formatter's rewrite of that baseline as well, and no line can
                    // be told from the other: nothing is attributed, and the note
                    // says which of the two readings it is instead of reporting the
                    // tree's lints as this change's.
                    let mut written: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
                    if baseline_is_conformed {
                        written = match self.applied_change_lines(workdir, &change.content).await {
                            Ok(written) => written,
                            Err(e) => {
                                // Without the lines the change wrote there is nothing to
                                // attribute against, and a verdict read off the raw
                                // report would convict this change of the tree's lints.
                                // No verdict keeps it for an attempt that can read them.
                                warn!(
                                    change_id = %change.artifact_id,
                                    error = %e,
                                    "Could not read the lines this change wrote; reaching no verdict"
                                );
                                cog_core::ignore_lost!(
                                    self.git_reset_hard(workdir, &change.content).await
                                );
                                return Err(e);
                            }
                        };
                    }
                    let attribution =
                        cog_core::contract::reflection::introduced_lints(&written, &output);
                    if !attribution.introduced.is_empty() {
                        warn!(
                            change_id = %change.artifact_id,
                            count = attribution.introduced.len(),
                            "Change writes lines the linter reports on"
                        );
                        let evidence = attribution
                            .introduced
                            .iter()
                            .map(|lint| {
                                format!(
                                    "{}:{} {} — {}",
                                    lint.file, lint.line, lint.code, lint.message
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n  ");
                        cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                        return Ok(ApplyResult {
                        change_id: change.artifact_id.clone(),
                        files_changed,
                        reformatted,
                        pre_existing_failures: 0,
                        verdict: ChangeVerdict::Refused(cog_core::RejectionCause::LintIntroduced),
                        test_output: format!(
                            "The change writes lines the linter reports on:\n  {evidence}\n\n{output}"
                        ),
                        new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                    });
                    }
                    if !baseline_is_conformed {
                        info!(
                            change_id = %change.artifact_id,
                            diagnostics = attribution.diagnostics,
                            "The linter reports this tree's lints, and the tree it read differs from its baseline beyond this change"
                        );
                        format!(
                        "{line}: {} diagnostic(s) on this tree, which differs from its baseline by more than this change (the baseline is not what the formatter produces), so none is read as this change's",
                        attribution.diagnostics
                    )
                    } else if attribution.diagnostics > 0 {
                        // None of them is on a line the change wrote -- which is not
                        // the same as none of them being the change's. Deleting the
                        // only caller of a function leaves `dead_code` on the
                        // function's own line, in a file the diff never opened; the
                        // line-based reading above files it under "the tree's
                        // lints", and the tree-wide job finds it after the change
                        // has landed, been built in release, and been reverted.
                        //
                        // So ask the tree itself: take the change off, run the same
                        // linter, and keep the findings this run has that the
                        // baseline does not. The compile is the price of a refusal
                        // that is right, and it is paid only on the red path.
                        match self
                            .lints_beyond_baseline(
                                workdir,
                                &change.content,
                                Some(scopes.lint.as_slice()),
                                &output,
                            )
                            .await
                        {
                            Ok(introduced) if !introduced.is_empty() => {
                                let evidence = introduced
                                    .iter()
                                    .map(|(finding, count)| {
                                        format!(
                                            "{} {} — {} ({}×)",
                                            finding.file, finding.code, finding.message, count
                                        )
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n  ");
                                warn!(
                                    change_id = %change.artifact_id,
                                    count = introduced.len(),
                                    "Change leaves findings this tree did not have"
                                );
                                cog_core::ignore_lost!(
                                    self.git_reset_hard(workdir, &change.content).await
                                );
                                return Ok(ApplyResult {
                                    change_id: change.artifact_id.clone(),
                                    files_changed,
                                    reformatted,
                                    pre_existing_failures: 0,
                                    verdict: ChangeVerdict::Refused(
                                        cog_core::RejectionCause::LintIntroduced,
                                    ),
                                    test_output: format!(
                                    "The change leaves the linter reporting findings this tree \
                                     does not have without it:\n  {evidence}\n\n{output}"
                                ),
                                    new_status: EvolutionStatus::ValidationFailed,
                                    tiering: Some(tiering.clone()),
                                });
                            }
                            Ok(_) => {
                                info!(
                                    change_id = %change.artifact_id,
                                    diagnostics = attribution.diagnostics,
                                    "The linter reports this tree's lints, and this tree reports every one of them without the change"
                                );
                                format!(
                                "{line}: {} diagnostic(s) on this tree, none of them on a line this \
                                 change wrote and none of them absent from this tree without it",
                                attribution.diagnostics
                            )
                            }
                            // No slot for the baseline compile is the same fact as no
                            // slot for the verdict's: nothing was judged, so the
                            // change is kept for an attempt that can compile it.
                            Err(e) if e.is_build_slot_refused() => {
                                warn!(
                                    change_id = %change.artifact_id,
                                    error = %e,
                                    "the linter's baseline got no build slot"
                                );
                                cog_core::ignore_lost!(
                                    self.git_reset_hard(workdir, &change.content).await
                                );
                                return Err(e);
                            }
                            // A baseline this run could not read convicts nobody: the
                            // findings stay the tree's until something shows they are
                            // not, and the note says which reading this is.
                            Err(e) => {
                                warn!(
                                    change_id = %change.artifact_id,
                                    error = %e,
                                    "Could not read the tree's own lints; the findings stay unattributed"
                                );
                                format!(
                                "{line}: {} diagnostic(s) on this tree, none of them on a line this \
                                 change wrote, and the tree's own reading could not be taken ({e})",
                                attribution.diagnostics
                            )
                            }
                        }
                    } else {
                        format!("{line}: no diagnostics on this tree")
                    }
                }
                Err(e) if e.is_build_slot_refused() => {
                    warn!(change_id = %change.artifact_id, error = %e, "the linter got no build slot");
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Err(e);
                }
                Err(e) => {
                    // A linter that reached no verdict is not a change that failed
                    // one: the criterion is one of several, and retiring a sound
                    // change for a judge that never spoke is the same mistake as
                    // reading a busy host as a defect. What it did is recorded in
                    // the change's own evidence rather than only in a log line, so
                    // that "found no lint" and "no linter ran" are not one entry.
                    warn!(
                        change_id = %change.artifact_id,
                        error = %e,
                        command = %self.lint_command_line(),
                        "The linter did not run; this change is judged without it"
                    );
                    format!("{}: not evaluated ({e})", self.lint_command_line())
                }
            }
        };

        let suite_packages = scopes.suite.as_deref();
        let skip_local_suite = matches!(&scopes.suite, Some(packages) if packages.is_empty());
        let (test_passed, test_output) = if skip_local_suite {
            (
                true,
                "no changed cargo package: local tests skipped, GitHub CI judges the full tree"
                    .to_string(),
            )
        } else {
            let suite_run = self.run_test_command(workdir, suite_packages);
            match suite_run.await {
                Ok(result) => result,
                // No slot for the whole wait budget: the tests never ran, so nothing
                // about the change was judged. This stays an `Err` -- the caller
                // treats an error as "no verdict yet" and keeps the change, while a
                // `Refused` retires it. Folding a busy host in here would retire a
                // sound change for the load the machine happened to be under.
                Err(e) if e.is_build_slot_refused() => {
                    warn!(change_id = %change.artifact_id, error = %e, command = %self.test_command_line(), "the test command got no build slot");
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Err(e);
                }
                Err(e) => {
                    warn!(change_id = %change.artifact_id, error = %e, command = %self.test_command_line(), "the test command failed to execute");
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Ok(ApplyResult {
                        change_id: change.artifact_id.clone(),
                        files_changed,
                        reformatted: false,
                        pre_existing_failures: 0,
                        verdict: ChangeVerdict::Refused(
                            cog_core::RejectionCause::TestRunUnavailable,
                        ),
                        test_output: format!(
                            "Failed to execute {}: {}",
                            self.test_command_line(),
                            e
                        ),
                        new_status: EvolutionStatus::ValidationFailed,
                        tiering: Some(tiering.clone()),
                    });
                }
            }
        };

        // A whole-suite run also fails for reasons this revision was already
        // carrying, and those are not the change's doing. Only read the tree's
        // own baseline when the run failed with tests named, so a green tree
        // never pays for it and the cost lands on the runs that need the
        // distinction.
        let mut test_passed = test_passed;
        // What the earlier criteria did rides in front of what the suite did, in
        // the order they ran: this field is the record a refused or landed
        // change is read from, and a stage that was not evaluated — or ran and
        // was declared absent — has to be readable as that rather than as
        // silence.
        let mut test_output = {
            let notes: Vec<&str> = [fmt_note.as_str(), clippy_note.as_str()]
                .into_iter()
                .filter(|note| !note.is_empty())
                .collect();
            if notes.is_empty() {
                test_output
            } else {
                format!("{}\n\n{test_output}", notes.join("\n"))
            }
        };
        let mut pre_existing_failures = 0usize;
        if !test_passed {
            match self
                .failures_beyond_baseline(workdir, &change.content, &test_output, suite_packages)
                .await
            {
                Ok(FailureAttribution::PreExisting(already)) => {
                    warn!(
                        change_id = %change.artifact_id,
                        count = already.len(),
                        "Change adds no failure: this revision fails these with or without it"
                    );
                    pre_existing_failures = already.len();
                    test_output = format!(
                        "The change adds no failure: this revision fails these with or without it:\n  {}\n\n{test_output}",
                        already.join("\n  ")
                    );
                    test_passed = true;
                }
                Ok(FailureAttribution::Introduced(introduced)) => {
                    warn!(
                        change_id = %change.artifact_id,
                        count = introduced.len(),
                        "Change fails tests this revision was passing before it was applied"
                    );
                    test_output = format!(
                        "The change fails tests that this revision passed before it was applied:\n  {}\n\n{test_output}",
                        introduced.join("\n  ")
                    );
                }
                // Nothing to attribute: the change stays the only difference
                // from the baseline, so the refusal stands as it did before.
                Ok(FailureAttribution::NotATestFailure) => {}
                Err(e) => {
                    // The baseline run took the change off the tree and could
                    // not put it back, so there is no tree left to judge and no
                    // verdict to reach. An `Err` keeps the change for a later
                    // attempt; a `Refused` would retire it over a failure to
                    // read something that was not about the change at all.
                    warn!(
                        change_id = %change.artifact_id,
                        error = %e,
                        "Could not read the tests this revision fails on its own; reaching no verdict"
                    );
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Err(e);
                }
            }
        }

        // 复现门：一条声称修红的变更，必须在这台机器上先见过那条红，再用同一条
        // 命令见过它绿。两半都缺一个就退回——退回不是判这棵树坏，是判「这一次
        // 没有证据」，而证据只可能来自同一棵树上的一对读数。
        //
        // 这一对读数的后半是上面那一次跑：它与基线跑用的是同一条命令、同一个范围
        // （见本函数开头对 `scopes.suite` 的处理），所以绿的那一次就是「红掉了」
        // 的那一次，不需要再跑一遍去确认。前半在这里补：把改动摘掉，同一条命令
        // 再跑一次。
        //
        // 顺序上放在套件判定之后、门禁之前：套件红了这条变更已经退回，不必再花
        // 一次全量；门禁可能会把 `test_passed` 改成 false，而那之后同样没有「绿」
        // 这一半可证。
        if reproduce == RedReproduction::Required && test_passed {
            // 改动之前就绿着的那些失败不是这条变更要修的红：它们是这棵树自己的
            // 病，改完仍然红，于是「红→绿」这一对里绿的一半根本没发生。
            if pre_existing_failures > 0 {
                warn!(
                    change_id = %change.artifact_id,
                    count = pre_existing_failures,
                    "The change leaves the red it claims to fix still red; rolling back"
                );
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted,
                    pre_existing_failures,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::NotReproduced),
                    test_output: format!(
                        "这条变更声称修的是红的检查，可它跑完之后这些测试仍然红——红没有变成绿：\n  {test_output}"
                    ),
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                });
            }
            if skip_local_suite {
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                return Ok(ApplyResult {
                    change_id: change.artifact_id.clone(),
                    files_changed,
                    reformatted,
                    pre_existing_failures: 0,
                    verdict: ChangeVerdict::Refused(cog_core::RejectionCause::NotReproduced),
                    test_output: "这条变更声称修的是红的检查，但它不落在任何 cargo 包上：\
                         本机没有可复现它的定向测试，全量判据在 GitHub CI。"
                        .to_string(),
                    new_status: EvolutionStatus::ValidationFailed,
                    tiering: Some(tiering.clone()),
                });
            }
            match self
                .baseline_failing_tests(workdir, &change.content, suite_packages)
                .await
            {
                Ok(red) if red.is_empty() => {
                    warn!(
                        change_id = %change.artifact_id,
                        command = %self.test_command_line(),
                        "The red this change claims to fix is green on this tree without it"
                    );
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Ok(ApplyResult {
                        change_id: change.artifact_id.clone(),
                        files_changed,
                        reformatted,
                        pre_existing_failures: 0,
                        verdict: ChangeVerdict::Refused(cog_core::RejectionCause::NotReproduced),
                        test_output: format!(
                            "这条变更没有一个可以在本地复现成红的检查：去掉改动，`{}` 在这棵树上是绿的。\
                             上游那条红出在这台机器读不到的地方，改它就是猜——先在本机把它跑出来，再改。",
                            self.test_command_line()
                        ),
                        new_status: EvolutionStatus::ValidationFailed,
                        tiering: Some(tiering.clone()),
                    });
                }
                Ok(red) => {
                    info!(
                        change_id = %change.artifact_id,
                        count = red.len(),
                        command = %self.test_command_line(),
                        "The change turns a red this tree showed without it green"
                    );
                    // 接在前面而不是替掉：这一段是这条变更清掉的那条红，后面那一
                    // 段是判它的各道判据自己说的话——换成一条，另一条就没处读了。
                    test_output = format!(
                        "去掉这条变更，`{}` 在这棵树上是红的：{}。加上它，同一条命令是绿的。\n\n{test_output}",
                        self.test_command_line(),
                        red.into_iter().collect::<Vec<_>>().join("、")
                    );
                }
                // 读不出基线就说不出这一对读数，于是这条变更没有被判定过。留着重试，
                // 不退回：退回要一条判据说它不行，而这里是一条判据没跑起来。
                Err(e) => {
                    warn!(
                        change_id = %change.artifact_id,
                        error = %e,
                        "Could not read the red this tree shows without the change; reaching no verdict"
                    );
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                    return Err(e);
                }
            }
        }

        // CI 那一族门判的是整棵树，而它们住在壳脚本里，不进任何 crate 的测试
        // 目标——按包收窄的验证一条都执行不到。它们第一次开口就在落地二十分钟
        // 之后，那时主干已经往前走了几版，红的账记在别人头上。所以在这里把它们
        // 跑一遍，代价是几十秒的壳脚本加一段跑在共享目标目录上的用例，换的是
        // 「这一版红了」在落地前就知道。
        //
        // 只在这一刻还绿着的时候跑：套件已经判红时，这条变更的去留不由门禁决定，
        // 跑它们只是把同一份时间再花一遍。
        if test_passed {
            let gates = match Self::run_repo_gates(workdir, None, self.target_dir.as_deref()).await
            {
                Ok(run) => run,
                // 读不出工作流就等于说不出这一版被谁判过。这不退变更：退掉一条
                // 变更要一条判据说它不行，而这里是一条判据根本没跑起来。
                Err(e) => {
                    warn!(
                        change_id = %change.artifact_id,
                        error = %e,
                        "the gates CI runs could not be read; this change is judged without them"
                    );
                    RepoGateRun {
                        asked: Vec::new(),
                        passed: 0,
                        failed: Vec::new(),
                        not_asked: Vec::new(),
                        interrupted: true,
                    }
                }
            };
            if !gates.failed.is_empty() {
                let red: Vec<String> = gates
                    .failed
                    .iter()
                    .map(|(script, _)| script.clone())
                    .collect();
                match self
                    .gates_beyond_baseline(workdir, &change.content, &gates.failed)
                    .await
                {
                    Ok(already) => {
                        let introduced: Vec<&String> =
                            red.iter().filter(|name| !already.contains(*name)).collect();
                        if introduced.is_empty() {
                            warn!(
                                change_id = %change.artifact_id,
                                gates = %red.join(","),
                                "the gates CI runs also fail on this revision without the change"
                            );
                            test_output = format!(
                                "{}说这几条门在这棵树上本来就不成立，这一条变更没有让它们更红：{}",
                                gates.note(),
                                red.join("、")
                            );
                        } else {
                            warn!(
                                change_id = %change.artifact_id,
                                gates = %introduced.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(","),
                                "the change makes gates CI runs go red"
                            );
                            test_passed = false;
                            test_output = format!(
                                "{}\n\n这条变更让 CI 会跑的门红了，而它们在改动之前是过的：\n  {}\n\n{}",
                                gates.note(),
                                introduced
                                    .iter()
                                    .map(|s| s.as_str())
                                    .collect::<Vec<_>>()
                                    .join("\n  "),
                                gates
                                    .failed
                                    .iter()
                                    .map(|(script, output)| format!("== {script}\n{output}"))
                                    .collect::<Vec<_>>()
                                    .join("\n\n")
                            );
                        }
                    }
                    Err(e) => {
                        // 基线跑把变更拿下去了却没放回来，这时树已经不是要判的那
                        // 棵树。与测试那条基线的处置一致：够不着判词就留着变更。
                        warn!(
                            change_id = %change.artifact_id,
                            error = %e,
                            "could not read the gates this revision fails on its own; reaching no verdict"
                        );
                        cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                        return Err(e);
                    }
                }
            } else {
                let note = gates.note();
                if !note.is_empty() {
                    info!(change_id = %change.artifact_id, %note, "the gates CI runs were run here");
                    test_output = format!("{note}\n\n{test_output}");
                }
            }
        }

        let new_status = if test_passed {
            if self.auto_apply {
                info!(change_id = %change.artifact_id, "Change applied and tests passed; waiting for commit");
                EvolutionStatus::Active
            } else {
                info!(change_id = %change.artifact_id, "Change tests passed; rolling back for manual review");
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                EvolutionStatus::AwaitingReview
            }
        } else {
            warn!(change_id = %change.artifact_id, "Change tests failed; rolling back");
            cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
            EvolutionStatus::ValidationFailed
        };

        let verdict = if test_passed {
            ChangeVerdict::Passed
        } else {
            ChangeVerdict::Refused(cog_core::RejectionCause::TestsFailed)
        };

        Ok(ApplyResult {
            change_id: change.artifact_id.clone(),
            files_changed,
            verdict,
            test_output,
            new_status,
            reformatted,
            pre_existing_failures,
            tiering: Some(tiering.clone()),
        })
    }

    /// Parse a unified diff change and return the files it touches, each with
    /// the way the diff treats it.
    ///
    /// A patch that creates a file is the one shape whose target does not exist
    /// yet, and the diff says so itself: its old side is `/dev/null`. Carrying
    /// that distinction here is what keeps the path checks below from rejecting
    /// a legitimate creation and from accepting an invented path.
    pub fn parse_diff(content: &str) -> SFResult<Vec<cog_core::DiffTarget>> {
        let targets = cog_core::parse_diff_targets(content);
        if targets.is_empty() {
            return Err(SFError::Validation(
                "No file paths found in change (expected '+++ b/<path>' lines)".into(),
            ));
        }
        Ok(targets)
    }

    /// Validate that every target is safe to touch.
    /// - A file the diff rewrites or deletes must resolve to a real file inside
    ///   the project root.
    /// - A file the diff creates must stay inside the project root by
    ///   construction, since there is no file yet for `canonicalize` to speak
    ///   for.
    /// - Nothing may escape the project root.
    /// - Nothing may be a build/config/deployment/secret file.
    pub fn validate_change_files(
        targets: &[cog_core::DiffTarget],
        project_root: &Path,
    ) -> SFResult<()> {
        let canonical_root = project_root.canonicalize().map_err(|e| {
            SFError::IO(format!(
                "Failed to canonicalize project root {}: {}",
                project_root.display(),
                e
            ))
        })?;

        for target in targets {
            let file = Path::new(&target.path);

            if let Some(reason) = cog_core::forbidden_target_reason(&target.path) {
                return Err(SFError::Validation(reason));
            }

            let absolute = canonical_root.join(file);

            let resolved = match target.kind {
                cog_core::DiffTargetKind::Create => {
                    resolve_created_path(&absolute, &canonical_root, file)?
                }
                _ => {
                    let canonical = absolute.canonicalize().map_err(|e| {
                        SFError::Validation(format!(
                            "Target path does not exist or is not accessible: {} ({})",
                            file.display(),
                            e
                        ))
                    })?;

                    if !canonical.starts_with(&canonical_root) {
                        return Err(SFError::Validation(format!(
                            "Target path escapes project root: {}",
                            file.display()
                        )));
                    }

                    if !canonical.is_file() {
                        return Err(SFError::Validation(format!(
                            "Target path is not a file: {}",
                            file.display()
                        )));
                    }
                    canonical
                }
            };

            // The raw path was judged above. Judge the resolved path too: a
            // symlink's own name says nothing about the file the diff ends up
            // rewriting, so the leaf that survives `canonicalize` is the one
            // worth asking about. Same policy function, two inputs.
            let relative = resolved.strip_prefix(&canonical_root).map_err(|_| {
                SFError::Validation(format!(
                    "Resolved target path escapes project root: {}",
                    resolved.display()
                ))
            })?;
            if let Some(reason) = cog_core::forbidden_target_reason(&relative.to_string_lossy()) {
                return Err(SFError::Validation(reason));
            }

            if !resolved
                .to_string_lossy()
                .replace('\\', "/")
                .contains("/src/")
            {
                warn!(
                    target = %file.display(),
                    "Change target is outside a src directory; allowed but unusual"
                );
            }
        }

        Ok(())
    }

    /// Whether a change delivered what the goal that asked for it named, or
    /// `None` when there is nothing to hold it to.
    ///
    /// A goal to extend `README.md` comes back as a brand-new
    /// `crates/cogneva/src/windows_quickstart.rs`: a well-formed diff of a
    /// well-formed file that compiles, so format, lint and test gates all pass
    /// while the file somebody asked about is untouched and a file nobody asked
    /// for appears. Nothing in the artifact says which of the two was wanted —
    /// the goal text is the only place the intent was ever written down, and
    /// the checkout is the only place that can say whether the file it names
    /// exists. This puts the two side by side.
    ///
    /// Everything runs on names and existence, so the verdict is a function of
    /// the goal, the diff's own `/dev/null` sides, and the tree — no model
    /// reads the goal and no threshold is guessed.
    ///
    /// It fails open, and deliberately so on two counts. A goal that names
    /// nothing the checkout can confirm yields no anchor, because a name that
    /// resolves to nothing cannot be contradicted by an artifact. And a change
    /// that rewrites or deletes a real file is left alone even when it adds an
    /// unrelated one, because "the goal mentioned another file too" is not
    /// evidence that this file was the wrong one to touch. What is left is the
    /// one shape with no reading in which it is right: a goal that names a file
    /// which exists, answered by a change that only creates files somewhere
    /// else.
    pub fn intent_alignment_reason(
        goal: &str,
        targets: &[cog_core::DiffTarget],
        project_root: &Path,
    ) -> Option<String> {
        let anchors = goal_anchors(goal, project_root);
        if anchors.is_empty() {
            return None;
        }
        if !targets
            .iter()
            .all(|t| t.kind == cog_core::DiffTargetKind::Create)
        {
            return None;
        }
        let touched: Vec<String> = targets.iter().map(|t| t.path.replace('\\', "/")).collect();
        if touched
            .iter()
            .any(|t| anchors.iter().any(|a| names_same_or_nested(t, a)))
        {
            return None;
        }
        Some(format!(
            "the goal names {}, which exists, but the change only creates {} — none of them is that file or lives under it, so the file the goal is about was left untouched",
            anchors.join(", "),
            touched.join(", ")
        ))
    }

    /// Refuse to apply if the git working tree already has uncommitted changes.
    async fn ensure_clean_workspace(&self, workdir: &Path) -> SFResult<()> {
        let output = tokio::process::Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to check git status: {}", e)))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        if !stdout.trim().is_empty() {
            return Err(SFError::Validation(format!(
                "Git workspace is not clean; refusing to apply change:\n{}",
                stdout
            )));
        }
        Ok(())
    }

    /// Run `git apply --check` on change content without modifying the tree,
    /// and say how the patch meets this tree.
    ///
    /// Returns the mode rather than `()` so the reading published next to the
    /// verdict can tell a direct hit from a merge: a change that only lands
    /// because the base moved under it is a different fact about the generator
    /// than one that still fits, and the two are only distinguishable here.
    async fn git_apply_check(&self, workdir: &Path, change_content: &str) -> SFResult<ApplyMode> {
        self.probe_apply_mode(workdir, change_content).await
    }

    /// 逐文件/逐块读出这份 diff 有多少真的在目标树里找到上下文，并上报。
    ///
    /// oracle 是本模块的 `git apply --check`：决定变更能否落地的那个判定，
    /// 与决定这条读数是什么的那个判定必须是同一个，否则读数可以绿着而门是红的。
    /// 上报摆在这里而不是生成侧，是因为每条变更真正被判定 apply 的地方在这里；
    /// 生成侧那份是同一事实的第二份判据。
    async fn report_fidelity(&self, root: &Path, diff: &str, whole_patch_ok: bool) {
        let fidelity = crate::diff_fidelity::measure(root, diff, whole_patch_ok).await;
        // 没解析出任何文件段落＝没东西可测：这条变更根本没走到门，缺席不是零。
        if fidelity.is_empty() {
            return;
        }
        info!(
            files_total = fidelity.files_total,
            files_faithful = fidelity.files_faithful,
            hunks_total = fidelity.hunks_total,
            hunks_faithful = fidelity.hunks_faithful,
            "generated change fidelity"
        );
        let Some(metrics) = self.metrics.as_ref().map(|sink| &sink.0) else {
            return;
        };
        for (name, value) in [
            (
                cog_core::metric_names::EVOLUTION_GENERATED_CHANGE_FILES_TOTAL,
                fidelity.files_total as f64,
            ),
            (
                cog_core::metric_names::EVOLUTION_GENERATED_CHANGE_FILES_FAITHFUL,
                fidelity.files_faithful as f64,
            ),
            (
                cog_core::metric_names::EVOLUTION_GENERATED_CHANGE_HUNKS_TOTAL,
                fidelity.hunks_total as f64,
            ),
            (
                cog_core::metric_names::EVOLUTION_GENERATED_CHANGE_HUNKS_FAITHFUL,
                fidelity.hunks_faithful as f64,
            ),
        ] {
            if let Err(e) = metrics
                .record_counter(name, value, std::collections::HashMap::new())
                .await
            {
                warn!(metric = name.as_str(), error = %e, "could not record change fidelity");
            }
        }
    }

    /// Decide which gates this change is entitled to.
    ///
    /// The face is walked from the workdir the change is applied to, which is
    /// the only revision that stays correct when the running binary and the
    /// checkout are not the same commit — and the only one that can see a
    /// criteria carrier the change itself adds.
    fn change_tier(
        &self,
        workdir: &Path,
        targets: &[cog_core::DiffTarget],
        content: &str,
    ) -> crate::criteria_face::Tiering {
        crate::criteria_face::tier(
            &crate::criteria_face::criteria_face(workdir),
            targets,
            &cog_core::diff_shape(content),
        )
    }

    /// Publish which gates this change was routed to, and why.
    ///
    /// Takes the decision rather than recomputing it: the tier is computed once
    /// at the call site and this is one of its readers, so a second walk here
    /// would be a second reading of a tree that may have moved since.
    async fn report_change_tier(&self, tiering: &crate::criteria_face::Tiering) {
        info!(
            tier = tiering.tier.as_cell(),
            touches_criteria_code = tiering.touches_criteria_code,
            reasons = ?tiering.reasons,
            "change tier"
        );
        let Some(metrics) = self.metrics.as_ref().map(|sink| &sink.0) else {
            return;
        };
        if !self
            .tier_cells_seeded
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            for tier in crate::criteria_face::Tier::ALL {
                let mut labels = std::collections::HashMap::new();
                labels.insert(crate::LABEL_TIER.to_string(), tier.as_cell().to_string());
                if let Err(e) = metrics
                    .record_counter(cog_core::metric_names::CHANGE_TIER_TOTAL, 0.0, labels)
                    .await
                {
                    warn!(error = %e, "change tier cell seed failed");
                }
            }
        }
        let mut labels = std::collections::HashMap::new();
        labels.insert(
            crate::LABEL_TIER.to_string(),
            tiering.tier.as_cell().to_string(),
        );
        if let Err(e) = metrics
            .record_counter(cog_core::metric_names::CHANGE_TIER_TOTAL, 1.0, labels)
            .await
        {
            warn!(error = %e, "change tier emit failed");
        }
    }

    /// Publish which recipe this change was dispatched under, and whether the
    /// project named it or the built-in supplied it.
    ///
    /// Takes the decision rather than re-reading the declaration, so the
    /// recipe reported is the one the dispatch used: a second read here could
    /// land on a different document state than the one the change was dispatched
    /// on, and the reading would then explain a decision that was never made.
    ///
    /// The two sources are published as one axis rather than the second being
    /// left to silence. "This project never declared a kind" and "this project
    /// declared the built-in" dispatch identically, and only a dispatch that
    /// used the built-in because the project said nothing is the silent
    /// fallback this surface exists to make visible.
    async fn report_project_kind(
        &self,
        project_kind: cog_core::ProjectKind,
        source: cog_core::ProjectKindSource,
    ) {
        info!(
            kind = project_kind.as_str(),
            source = source.as_str(),
            "project kind"
        );
        let Some(metrics) = self.metrics.as_ref().map(|sink| &sink.0) else {
            return;
        };
        if !self
            .project_kind_cells_seeded
            .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            for kind in cog_core::ProjectKind::ALL {
                for source in cog_core::ProjectKindSource::ALL {
                    let mut labels = std::collections::HashMap::new();
                    labels.insert(
                        crate::verification_budget::KIND_LABEL.to_string(),
                        kind.as_str().to_string(),
                    );
                    labels.insert(crate::LABEL_SOURCE.to_string(), source.as_str().to_string());
                    if let Err(e) = metrics
                        .record_counter(cog_core::metric_names::PROJECT_KIND_TOTAL, 0.0, labels)
                        .await
                    {
                        warn!(error = %e, "project kind cell seed failed");
                    }
                }
            }
        }
        let mut labels = std::collections::HashMap::new();
        labels.insert(
            crate::verification_budget::KIND_LABEL.to_string(),
            project_kind.as_str().to_string(),
        );
        labels.insert(crate::LABEL_SOURCE.to_string(), source.as_str().to_string());
        if let Err(e) = metrics
            .record_counter(cog_core::metric_names::PROJECT_KIND_TOTAL, 1.0, labels)
            .await
        {
            warn!(error = %e, "project kind emit failed");
        }
    }

    /// Apply change content to the working tree with `git apply`, in whichever
    /// mode [`Self::probe_apply_mode`] found a fit.
    async fn git_apply(&self, workdir: &Path, change_content: &str) -> SFResult<()> {
        match self.probe_apply_mode(workdir, change_content).await? {
            ApplyMode::Direct => self.run_git_apply_args(workdir, change_content, &[]).await,
            ApplyMode::ThreeWay => {
                // `--3way` writes the merge into the tree before it decides
                // whether the merge is clean, so a refusal here has already
                // put conflict markers in the files it names. Leaving them
                // would hand the next gate a file nobody wrote.
                let applied = self
                    .run_git_apply_args(workdir, change_content, &["--3way"])
                    .await;
                if applied.is_err() {
                    cog_core::ignore_lost!(self.git_reset_hard(workdir, change_content).await);
                }
                applied
            }
        }
    }

    /// How this patch meets the tree it is about to be applied to.
    ///
    /// A change is generated against the branch as it stood, and lands later:
    /// while it waits, every other landing moves the lines around it. Plain
    /// `git apply` refuses as soon as a context line no longer matches, so the
    /// work behind that diff -- a whole generation cycle -- is thrown away for
    /// a reason that has nothing to do with the change being wrong. Measured
    /// on 2026-11-05: 67 of 220 landing records were retired this way, the
    /// largest single class after the promotion gate's own gap.
    ///
    /// So the question is asked in two steps, and both the pre-check and the
    /// apply go through this one answer: a patch that still fits is applied
    /// as before; a patch that no longer fits but merges cleanly against the
    /// blobs it was generated from is applied as a three-way merge. Nothing is
    /// loosened -- a merge that conflicts is still a refusal, and every gate
    /// downstream reads the merged tree rather than the diff.
    async fn probe_apply_mode(&self, workdir: &Path, change_content: &str) -> SFResult<ApplyMode> {
        match self
            .run_git_apply_args(workdir, change_content, &["--check"])
            .await
        {
            Ok(()) => Ok(ApplyMode::Direct),
            // The direct error is the one reported when the merge does not
            // work either: it names the line the patch was searching for and
            // that is what a reader can act on, while the three-way failure
            // would only say the merge was refused.
            Err(direct) => match self.three_way_merges_cleanly(workdir, change_content).await {
                true => Ok(ApplyMode::ThreeWay),
                false => Err(direct),
            },
        }
    }

    /// Whether `git apply --3way` merges this patch into `HEAD` without
    /// leaving conflicts.
    ///
    /// The probe runs against a throwaway index (`GIT_INDEX_FILE`) and
    /// `--cached`, so it writes nothing to the worktree: pointed at the real
    /// index, asking the question would answer it by doing it. Git's exit
    /// status is the whole answer here -- `--3way` against a patch that does
    /// not merge exits non-zero, which is why this does not re-read the index
    /// for conflict stages afterwards. A patch with no `index` line carries no
    /// blob to merge against, and git refuses that too; the refusal is the
    /// `false` this returns, not a distinguishing case.
    async fn three_way_merges_cleanly(&self, workdir: &Path, change_content: &str) -> bool {
        let index = std::env::temp_dir().join(format!(
            "cogneva-3way-{}-{}.idx",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let merged = self
            .three_way_probe_with_index(workdir, change_content, &index)
            .await
            .unwrap_or(false);
        cog_core::ignore_lost!(tokio::fs::remove_file(&index).await);
        merged
    }

    async fn three_way_probe_with_index(
        &self,
        workdir: &Path,
        change_content: &str,
        index: &Path,
    ) -> SFResult<bool> {
        // The merge needs an index that starts where `HEAD` is, not one
        // carrying whatever the worktree had staged when the question was
        // asked; `read-tree` builds exactly that in the throwaway file.
        let read_tree = tokio::process::Command::new("git")
            .args(["read-tree", "HEAD"])
            .env("GIT_INDEX_FILE", index)
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git read-tree: {}", e)))?;
        if !read_tree.status.success() {
            return Ok(false);
        }
        Ok(self
            .run_git_apply_with_index(
                workdir,
                change_content,
                &["--cached", "--3way"],
                Some(index),
            )
            .await
            .is_ok())
    }

    /// `git apply` with the caller's flags, patch on stdin.
    ///
    /// The reverse run goes through the same door as the forward one: a second
    /// spawn site would be free to drift from this one's environment and its
    /// error text, and the two would then disagree about what "applied" means.
    async fn run_git_apply_args(
        &self,
        workdir: &Path,
        change_content: &str,
        flags: &[&str],
    ) -> SFResult<()> {
        self.run_git_apply_with_index(workdir, change_content, flags, None)
            .await
    }

    /// [`Self::run_git_apply_args`] against a named index, for the probe that
    /// must not touch the worktree's own.
    async fn run_git_apply_with_index(
        &self,
        workdir: &Path,
        change_content: &str,
        flags: &[&str],
        index: Option<&Path>,
    ) -> SFResult<()> {
        let mut cmd = tokio::process::Command::new("git");
        cmd.arg("apply").arg("-v").current_dir(workdir);
        cmd.args(flags);
        if let Some(index) = index {
            cmd.env("GIT_INDEX_FILE", index);
        }

        let mut child = cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| SFError::IO(format!("Failed to spawn git apply: {}", e)))?;

        if let Some(mut stdin) = child.stdin.take() {
            use tokio::io::AsyncWriteExt;
            stdin
                .write_all(change_content.as_bytes())
                .await
                .map_err(|e| {
                    SFError::IO(format!("Failed to write change to git apply stdin: {}", e))
                })?;
        }

        let output = child
            .wait_with_output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git apply: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::Agent(format!(
                "git apply {}failed: {}",
                flags.iter().map(|f| format!("{f} ")).collect::<String>(),
                stderr
            )));
        }

        Ok(())
    }

    /// Restore the working tree to HEAD.
    /// Put the worktree back the way `HEAD` has it, including the files the
    /// change added.
    ///
    /// `git reset --hard` restores tracked files and nothing else. A change
    /// that creates a file leaves it behind as untracked, so the next
    /// `git apply` of that same change fails on it ("already exists") -- and a
    /// change that adds a file and is rolled back could then never be applied
    /// a second time. That is not hypothetical: it is how one change sat in
    /// the pending queue for two days, re-tried every cycle and never judged
    /// (2026-10-20, a new test file plus a failing suite, so the baseline read
    /// took the change back off and could not put it on again).
    ///
    /// The clean is scoped to the paths this patch names. A tree-wide clean
    /// would also delete work in progress the pipeline did not create, and the
    /// paths come from the same parser the rest of the pipeline reads them
    /// with, so what is removed here is exactly what was added there.
    async fn git_reset_hard(&self, workdir: &Path, change_content: &str) -> SFResult<()> {
        let output = tokio::process::Command::new("git")
            .args(["reset", "--hard", "HEAD"])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git reset: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!("git reset failed: {}", stderr)));
        }

        let paths: Vec<String> =
            cog_core::contract::reflection::parse_diff_affected_files(change_content)
                .unwrap_or_default()
                .into_iter()
                // A path outside the worktree would make `git clean` refuse the
                // whole command and leave every leftover in place; the pipeline
                // has already refused such a patch, so this only keeps a
                // malformed one from failing the reset instead.
                .filter(|path| !path.starts_with('/') && !path.split('/').any(|part| part == ".."))
                .collect();
        if paths.is_empty() {
            return Ok(());
        }
        let output = tokio::process::Command::new("git")
            .args(["clean", "-fd", "--"])
            .args(&paths)
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git clean: {}", e)))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!(
                "git clean of the change's own paths failed: {}",
                stderr
            )));
        }
        Ok(())
    }

    /// Run a git command and answer its stdout **byte for byte**, trailing
    /// newline included.
    ///
    /// [`Self::git_try`] trims, which is right for reading a revision or a
    /// status line and wrong for reading a patch: `git diff` output ends in a
    /// newline, and feeding a trimmed copy back to `git apply` is a corrupt
    /// patch. Two readers of the same command disagreeing about its last byte
    /// is exactly the shape that would make a rollback look impossible.
    async fn git_capture(&self, workdir: &Path, args: &[&str]) -> Option<String> {
        let output = tokio::process::Command::new("git")
            .args(args)
            .current_dir(workdir)
            .output()
            .await
            .ok()?;
        if output.status.success() {
            Some(String::from_utf8_lossy(&output.stdout).to_string())
        } else {
            None
        }
    }

    /// Run a git command; Some(stdout) on success, None otherwise.
    async fn git_try(&self, workdir: &Path, args: &[&str]) -> Option<String> {
        let output = tokio::process::Command::new("git")
            .args(args)
            .current_dir(workdir)
            .output()
            .await
            .ok()?;
        if output.status.success() {
            Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
        } else {
            None
        }
    }

    /// 同步沙盒源码树到上游 bare 仓库最新 main（进化 Pod 内 `local` 远程
    /// 指向宿主 bare 仓库 /host-git）。change 必须基于新鲜主线生成，否则
    /// GitOps 拉取端应用晋级产物时会因基树陈旧连带回退无关文件。
    ///
    /// 安全规则（任一不满足即跳过本轮同步，绝不丢在途工作）：
    /// - 无 `local` 远程（非沙盒环境）→ 跳过
    /// - 工作树脏（有在途 change）→ 跳过
    /// - HEAD 已是 local/main 祖先 → reset --hard local/main（快进/对齐）
    /// - HEAD 已是 local/evolution-release 祖先（本地 change commit 已全部
    ///   发布到晋级分支，可安全丢弃）→ reset --hard local/main 重新对齐主线
    /// - 否则（有未发布的本地 change commit，如 soak 期/推送失败熔断中）
    ///   → 跳过，等发布成功或人工处置后再同步
    pub async fn sync_with_upstream(&self) -> SFResult<()> {
        self.sync_with_upstream_in(&self.project_root).await
    }

    /// 在指定工作树里同步上游主线。工作树里 `local` 远程指向裸仓库，既有
    /// `fetch local` / `reset --hard local/main` 语义不变。
    pub async fn sync_with_upstream_in(&self, workdir: &Path) -> SFResult<()> {
        if self
            .git_try(workdir, &["remote", "get-url", "local"])
            .await
            .is_none()
        {
            return Ok(());
        }
        if self
            .git_try(workdir, &["fetch", "local", "main"])
            .await
            .is_none()
        {
            warn!("sync_with_upstream: fetch local main failed; keeping current tree");
            return Ok(());
        }
        // 晋级分支首轮可能还不存在，失败不阻塞 main 同步。
        let has_release = self
            .git_try(workdir, &["fetch", "local", "evolution-release"])
            .await
            .is_some();

        let dirty = self
            .git_try(workdir, &["status", "--porcelain"])
            .await
            .map(|s| !s.is_empty())
            .unwrap_or(true);
        if dirty {
            info!("sync_with_upstream: working tree dirty (change in flight); skip");
            return Ok(());
        }

        let head = self
            .git_try(workdir, &["rev-parse", "HEAD"])
            .await
            .unwrap_or_default();
        let upstream = self
            .git_try(workdir, &["rev-parse", "local/main"])
            .await
            .unwrap_or_default();
        if head.is_empty() || upstream.is_empty() {
            return Ok(());
        }
        if head == upstream {
            return Ok(());
        }

        let on_mainline = self
            .git_try(
                workdir,
                &["merge-base", "--is-ancestor", "HEAD", "local/main"],
            )
            .await
            .is_some();
        let published = has_release
            && self
                .git_try(
                    workdir,
                    &[
                        "merge-base",
                        "--is-ancestor",
                        "HEAD",
                        "local/evolution-release",
                    ],
                )
                .await
                .is_some();

        if !on_mainline && !published {
            info!(
                "sync_with_upstream: unpublished local change commits present; \
                 skip until promoted (or operator resolves)"
            );
            return Ok(());
        }

        let output = tokio::process::Command::new("git")
            .args(["reset", "--hard", "local/main"])
            .current_dir(workdir)
            .output()
            .await
            .map_err(|e| SFError::IO(format!("Failed to run git reset: {}", e)))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SFError::IO(format!(
                "sync_with_upstream reset to local/main failed: {stderr}"
            )));
        }
        info!(
            from = %head,
            to = %upstream,
            published,
            "Sandbox source synced to upstream main"
        );
        Ok(())
    }

    /// Hand `cmd` the environment a verdict is allowed to see: cleared, then the
    /// passthrough allowlist with the shared target directory.
    ///
    /// Single-sourced on purpose. The rule it enforces — a process that judges a
    /// change must not inherit what the parent was compiled or configured with —
    /// is the entire reason the allowlist exists, and a second cargo-invoking
    /// site that rebuilt these lines by hand would be free to drop it. That is
    /// not hypothetical: a wrapper left in the passthrough set made a change
    /// fail a compilation it was never given, and the fix only holds as long as
    /// every caller goes through one place.
    fn apply_verification_env(&self, cmd: &mut tokio::process::Command) {
        cmd.env_clear();
        for (key, value) in verification_env(|k| std::env::var(k).ok(), self.target_dir.as_deref())
        {
            cmd.env(key, value);
        }
        // 编译宽度按构建闸这一拍的测量覆盖部署声明：闸已经把「宿主核数 ÷ 一个
        // 构建要多少核」算成每道构建的份额，验证与主线构建读同一份。没有闸时上面
        // 那趟透传的环境值就是种子，不在这里再写一个默认。
        if let Some(jobs) = crate::build_gate::cargo_jobs() {
            cmd.env("CARGO_BUILD_JOBS", jobs.to_string());
        }
        // 刷新那一趟定下的工具链要真的被用上：只装不指等于没刷，而「用的是哪一把
        // 编译器」正是这条判据与 CI 会不会各说一套的全部内容。写在这里而不是写进
        // [`verification_env`]，因为后者是「部署的配置进不了判据」那条规则的载体，
        // 而这个版本号不是部署的配置——它是这次判据自己量出来的。
        if let Some(release) = self
            .judge_toolchain
            .lock()
            .ok()
            .and_then(|slot| slot.clone())
        {
            cmd.env("RUSTUP_TOOLCHAIN", release);
        }
    }

    /// The targets that belong to the deployment topology family.
    ///
    /// Matched by directory component, not by prefix alone: `deploy2/x` does
    /// not ride along on `deploy/`. The path is normalised the same way the
    /// rest of the pipeline normalises diff paths, so the family is decided on
    /// the same spelling the change was parsed into.
    fn deploy_targets(targets: &[cog_core::DiffTarget]) -> Vec<String> {
        targets
            .iter()
            .map(|t| t.path.replace('\\', "/"))
            .filter(|p| {
                p.strip_prefix("deploy/").is_some_and(|rest| {
                    !rest.is_empty()
                        && rest
                            .split('/')
                            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
                })
            })
            .collect()
    }

    /// The targets that belong to the WebUI source family.
    ///
    /// Same normalisation as [`Self::deploy_targets`], and the same boundary the
    /// landing gate uses: `web/src/` and nothing beside it.
    fn web_targets(targets: &[cog_core::DiffTarget]) -> Vec<String> {
        targets
            .iter()
            .map(|t| t.path.replace('\\', "/"))
            .filter(|p| crate::promotion_gate::is_web_src(p))
            .collect()
    }

    /// Whether the executable admission conditions for a WebUI change hold.
    ///
    /// `Some(reason)` refuses the change and names the condition that failed;
    /// `None` means the family was not touched, or every declared condition
    /// passed. A deployment that declared no condition does not fall back to a
    /// person: the family's most severe executable tier is refusal, and the
    /// reason says which declaration is missing.
    ///
    /// The commands run against the applied tree, because a frontend change has
    /// an executable answer only there: whether the type checker and the
    /// bundler accept it depends on the sources the diff rewrote, not on their
    /// names.
    async fn web_admission_reason(
        &self,
        workdir: &Path,
        touched: &[String],
    ) -> SFResult<Option<String>> {
        if touched.is_empty() {
            return Ok(None);
        }

        let Some(config) = self.web_admission.as_ref().filter(|c| c.is_executable()) else {
            return Ok(Some(format!(
                "触及 WebUI 源码（{}），而这一族没有声明可执行的准入条件。\
                 在 self_evolution.web_admission 里声明前端构建（装依赖、类型检查、打包）；\
                 这一档不转人工——没有条件的族按最严的可执行档处理。",
                touched.join(", ")
            )));
        };

        for command in &config.commands {
            let (ok, output) = self.run_verification_command(workdir, command).await?;
            if !ok {
                return Ok(Some(format!(
                    "WebUI 准入条件未通过：`{}` 退出非零。{}",
                    command.join(" "),
                    output.trim()
                )));
            }
        }

        Ok(None)
    }

    /// The gates a WebUI-only change is judged by: the ones whose command line
    /// names `web`.
    ///
    /// The workflow holds both the gates that read the Rust tree and the ones
    /// that read `web/src`. A change that writes only frontend sources cannot
    /// have moved the Rust ones — nothing they read is in the diff — while the
    /// web gates read exactly the files it rewrote. Running the whole list here
    /// would price every frontend change as a whole-tree Rust run, which is the
    /// cost this branch exists to avoid rather than to pay.
    async fn web_gate_names(workdir: &Path) -> SFResult<Vec<String>> {
        Ok(Self::ci_gate_commands(workdir)?
            .iter()
            .map(RepoGateCommand::line)
            .filter(|line| line.contains("web"))
            .collect())
    }

    /// Finish a change that touches nothing but `web/src/**`.
    ///
    /// The format, lint and suite stages judge Rust, and this change wrote no
    /// Rust: running them would make the size of the Rust tree the price of
    /// every frontend edit. What does judge it — the frontend build — has
    /// already run by the time this is called, so what is left is the handful
    /// of repo gates that read the frontend sources.
    async fn finish_web_only(
        &self,
        change: &EvolutionResult,
        workdir: &Path,
        files_changed: Vec<PathBuf>,
        tiering: crate::criteria_face::Tiering,
    ) -> SFResult<ApplyResult> {
        // 读不出工作流时按「一条也没被问过」记，不退回跑全部门禁：那会把整棵树的
        // 门禁加到一条前端变更上，而这正是这条分支要避免的价钱。与整条路径上那一
        // 处同一处置——判据没跑起来不等于变更不行。
        let gates = match Self::web_gate_names(workdir).await {
            Ok(names) => {
                Self::run_repo_gates(workdir, Some(&names), self.target_dir.as_deref()).await?
            }
            Err(e) => {
                warn!(
                    change_id = %change.artifact_id,
                    error = %e,
                    "the gates CI runs could not be read; this change is judged without them"
                );
                RepoGateRun {
                    asked: Vec::new(),
                    passed: 0,
                    failed: Vec::new(),
                    not_asked: vec![(
                        "the workflow's web gates".into(),
                        format!("could not be read: {e}"),
                    )],
                    interrupted: false,
                }
            }
        };
        let mut test_output =
            "这条变更只碰 web/src/**：Rust 的格式化、linter 与套件判的是它没有写的东西，\
             所以没跑；判它的是前端构建与读 web/src 的那几道门。"
                .to_string();
        let note = gates.note();
        if !note.is_empty() {
            test_output.push_str(&format!("\n{note}"));
        }
        let mut passed = gates.failed.is_empty();
        if !gates.failed.is_empty() {
            // Same baseline reading as the full path: a gate that is red on this
            // revision without the change is the tree's, not this change's.
            let red: Vec<String> = gates
                .failed
                .iter()
                .map(|(script, _)| script.clone())
                .collect();
            let already = self
                .gates_beyond_baseline(workdir, &change.content, &gates.failed)
                .await?;
            let introduced: Vec<&String> =
                red.iter().filter(|name| !already.contains(*name)).collect();
            if introduced.is_empty() {
                test_output.push_str(&format!(
                    "\n说这几条门在这棵树上本来就不成立，这一条变更没有让它们更红：{}",
                    red.join("、")
                ));
            } else {
                test_output.push_str(&format!(
                    "\n这条变更让 CI 会跑的门红了，而它们在改动之前是过的：\n  {}",
                    introduced
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("\n  ")
                ));
                passed = false;
            }
        }

        let (new_status, verdict) = if passed {
            if self.auto_apply {
                (EvolutionStatus::Active, ChangeVerdict::Passed)
            } else {
                cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
                (EvolutionStatus::AwaitingReview, ChangeVerdict::Passed)
            }
        } else {
            cog_core::ignore_lost!(self.git_reset_hard(workdir, &change.content).await);
            (
                EvolutionStatus::ValidationFailed,
                ChangeVerdict::Refused(cog_core::RejectionCause::TestsFailed),
            )
        };

        Ok(ApplyResult {
            change_id: change.artifact_id.clone(),
            files_changed,
            verdict,
            test_output,
            new_status,
            reformatted: false,
            pre_existing_failures: 0,
            tiering: Some(tiering),
        })
    }

    /// Whether the executable admission conditions for a topology change hold.
    ///
    /// `Some(reason)` refuses the change and names the condition that failed;
    /// `None` means the family was not touched, or every declared condition
    /// passed. A deployment that declared no condition does not fall back to a
    /// person: the family's most severe executable tier is refusal, and the
    /// reason says which declaration is missing.
    async fn deploy_admission_reason(
        &self,
        workdir: &Path,
        targets: &[cog_core::DiffTarget],
        change_content: &str,
    ) -> SFResult<Option<String>> {
        let touched = Self::deploy_targets(targets);
        if touched.is_empty() {
            return Ok(None);
        }

        let Some(config) = self.deploy_admission.as_ref().filter(|c| c.is_executable()) else {
            return Ok(Some(format!(
                "触及部署拓扑（{}），而这一族没有声明可执行的准入条件。\
                 在 self_evolution.deploy_admission 里声明渲染 / parity / 服务端 dry-run；\
                 这一档不转人工——没有条件的族按最严的可执行档处理。",
                touched.join(", ")
            )));
        };

        for command in &config.commands {
            let (ok, output) = self.run_verification_command(workdir, command).await?;
            if !ok {
                return Ok(Some(format!(
                    "部署准入条件未通过：`{}` 退出非零。{}",
                    command.join(" "),
                    output.trim()
                )));
            }
        }

        if let Some(prefix) = &config.server_dry_run {
            for path in touched.iter().filter(|p| p.starts_with("deploy/rendered/")) {
                let mut argv = prefix.clone();
                argv.push(path.clone());
                let (ok, output) = self.run_verification_command(workdir, &argv).await?;
                if !ok {
                    return Ok(Some(format!(
                        "服务端 dry-run 拒绝了 {path}：{}",
                        output.trim()
                    )));
                }
            }
        }

        // 拓扑与核心放开之后，平台能在无人值守下改自己的控制面；缓释不是留一个人，
        // 而是「改得回去，且回去那条路被走过一次」。这里走的就是那一次：把这一笔
        // 逆向执行、确认树回到 HEAD，再把它应用回来并确认树与之前逐字节一致。
        // 只做 `git apply -R --check` 不够——那证明的是补丁能对上，不是这条路能跑完。
        if let Some(reason) = self
            .deploy_rollback_reason(workdir, &touched, change_content)
            .await?
        {
            return Ok(Some(reason));
        }

        Ok(None)
    }

    /// Take the change back out, then put it in again, and report the reading.
    ///
    /// `Some(reason)` refuses: a tree the change cannot be rewound out of is one
    /// the deployment cannot back out of, and the time to learn that is before
    /// it lands rather than during an incident. The worktree is left holding the
    /// change either way — a refusal resets it, a pass has already re-applied it.
    async fn deploy_rollback_reason(
        &self,
        workdir: &Path,
        touched: &[String],
        change_content: &str,
    ) -> SFResult<Option<String>> {
        let Some(before) = self.git_capture(workdir, &["diff", "HEAD"]).await else {
            return Ok(Some(
                "回滚路径无法执行：判定工作树不是 git 工作树，这一笔改动出去之后没有可执行的倒回方式。"
                    .to_string(),
            ));
        };
        let untracked_of_change = |listing: &str| -> Vec<String> {
            listing
                .lines()
                .map(str::trim)
                .filter(|path| !path.is_empty() && touched.iter().any(|t| t == path))
                .map(str::to_string)
                .collect()
        };
        let added_before = untracked_of_change(
            &self
                .git_capture(workdir, &["ls-files", "--others", "--exclude-standard"])
                .await
                .unwrap_or_default(),
        );

        if !before.is_empty() {
            if let Err(e) = self.run_git_apply_args(workdir, &before, &["-R"]).await {
                return Ok(Some(format!(
                    "回滚路径执行失败：逆向补丁打不回去（{e}）。这一笔改动落在树上之后没有可执行的回退。"
                )));
            }
        }
        for path in &added_before {
            if let Err(e) = tokio::fs::remove_file(workdir.join(path)).await {
                return Ok(Some(format!(
                    "回滚路径执行失败：新增文件 {path} 删不掉（{e}）。"
                )));
            }
        }

        // 倒回之后，这一族在树里不该留下任何东西。别的会话或别的族留下的改动不在
        // 判据里：这条读的是「这一笔能不能被完整拿掉」，不是「这棵树干净」。
        let leftovers: Vec<String> = self
            .git_try(workdir, &["status", "--porcelain"])
            .await
            .unwrap_or_default()
            .lines()
            .map(str::trim)
            .filter(|line| touched.iter().any(|t| line.ends_with(t.as_str())))
            .map(str::to_string)
            .collect();
        if !leftovers.is_empty() {
            return Ok(Some(format!(
                "回滚走过一遍之后，树上仍留着这一族的改动：{}。",
                leftovers.join("、")
            )));
        }

        if let Err(e) = self.git_apply(workdir, change_content).await {
            return Ok(Some(format!(
                "回滚走过一遍之后，这次变更重新应用失败（{e}）：它只能落一次，落不了第二次。"
            )));
        }
        let after = self
            .git_capture(workdir, &["diff", "HEAD"])
            .await
            .unwrap_or_default();
        let added_after = untracked_of_change(
            &self
                .git_capture(workdir, &["ls-files", "--others", "--exclude-standard"])
                .await
                .unwrap_or_default(),
        );
        if after != before || added_after != added_before {
            return Ok(Some(
                "回滚并重新应用之后，树与之前读到的不是同一棵：这次变更的逆不是它的重复。"
                    .to_string(),
            ));
        }

        Ok(None)
    }

    /// Spawn one judge command under the verification environment and the
    /// caller's bound, returning (succeeded, combined_output).
    ///
    /// Every command that judges a change comes through here — the formatter's
    /// probe and check, the linter, the suite — so that "what may it see" and
    /// "what may it run under" keep one answer each rather than one per call
    /// site: a second site that rebuilt these lines by hand would be free to
    /// drop the environment the verdict is only valid in.
    ///
    /// 判据是这条命令还在不在动，不是它跑了多久：每一段输出是拍，CPU 时间在涨也
    /// 是拍。一段静默超过这个部署见过的最长一步就被判停、被杀（`cog_core::progress`），
    /// 否则一直等下去——判一份整棵 workspace 的活本来就可能比任何写下来的数更长。
    async fn run_verification_command(
        &self,
        workdir: &Path,
        argv: &[String],
    ) -> SFResult<(bool, String)> {
        self.run_verification_command_with_env(workdir, argv, &[])
            .await
    }

    /// Same as [`Self::run_verification_command`], with environment overrides
    /// applied after the allowlisted verification environment. The built-in
    /// check needs this for `RUSTFLAGS`, which `cargo check` cannot take on its
    /// command line after `--`.
    async fn run_verification_command_with_env(
        &self,
        workdir: &Path,
        argv: &[String],
        extra_env: &[(&str, String)],
    ) -> SFResult<(bool, String)> {
        let Some(program) = argv.first() else {
            return Err(SFError::Config(
                "a verification command with no program judges nothing".into(),
            ));
        };
        let line = argv.join(" ");
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(&argv[1..]).current_dir(workdir).kill_on_drop(true);
        self.apply_verification_env(&mut cmd);
        for (key, value) in extra_env {
            cmd.env(key, value);
        }

        let id = format!("verification:{}", line);
        let cog_core::progress::ChildOutcome::Exited(output) =
            cog_core::progress::run_child_watched(cmd, &id)
                .await
                .map_err(|e| SFError::IO(format!("Failed to run {line}: {e}")))?;

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        Ok((output.status.success(), format!("{}{}", stdout, stderr)))
    }

    /// Spawn one invocation of the built-in formatter, under the format bound.
    /// The argv is the whole command line, program included.
    async fn run_cargo_fmt_cmd(&self, workdir: &Path, argv: &[&str]) -> SFResult<(bool, String)> {
        let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_string()).collect();
        self.run_verification_command(workdir, &argv).await
    }

    /// 把判据这一侧的工具链对到 stable 的最新发布，失败不拦下这笔改动。
    ///
    /// 不拦的理由：刷不成（问不到网、镜像里没有 rustup、装不进 RUSTUP_HOME）
    /// 说的都是这一侧的环境，不是这笔改动本身；按"环境不对"把这笔改动判红，等于把
    /// 整条落地链停在一个与提交内容无关的原因上——正是 [`BUILTIN_TOOLCHAIN_CHECK`]
    /// 要解的那条环。所以失败只回一句话：它接着判，但那句话写进判据的证据里，读那条
    /// 拒绝记录的人能看见"这一版判据用的不是最新 stable"。
    ///
    /// 两趟而不是一趟。先问 `rustup check` 当前 stable 是哪一版，再按那个版本号装
    /// 一份**新的**工具链——不能就地更新 `stable` 那一份：它在镜像的只读下层，更新时
    /// rollback 要对下层目录做 rename，overlay 给 `EXDEV`，那条路永远走不通（见
    /// [`BUILTIN_TOOLCHAIN_CHECK`] 的注释）。装好的目录在 `RUSTUP_HOME` 里留着，
    /// 同一台机器之后的变更直接用它，只有新的一次 stable 发布才会再装一份。
    ///
    /// 刷新的结果记在 `judge_toolchain` 上：只装不用等于没刷，而"用的是哪一把编译器"
    /// 正是这条判据与 CI 会不会各说一套的全部内容。
    async fn refresh_builtin_toolchain(&self, workdir: &Path) -> Option<String> {
        // 一条变更只定一次。这一趟会走网络、可能要装几百兆，而一次验证里格式化那
        // 一段最多跑四趟——每趟重来一次的代价不是多几次往返，是「网络不通时同一份
        // 安装被重试四遍」，每一遍都能吃掉一整份安装界。
        if self
            .toolchain_decided
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            // 定过之后照样把那句话还回去：它在第一条判据之前就问完了，而写进证据的是
            // 后面那几趟格式化——「问过了，没问出结果」必须在后面那几趟里读得到。
            return self
                .toolchain_note
                .lock()
                .ok()
                .and_then(|note| note.clone());
        }
        let note = self.provision_judge_toolchain(workdir).await;
        if let Ok(mut slot) = self.toolchain_note.lock() {
            *slot = note.clone();
        }
        note
    }

    /// [`Self::refresh_builtin_toolchain`] 的真身：问一次、装一次、记下来。
    async fn provision_judge_toolchain(&self, workdir: &Path) -> Option<String> {
        // 退出码在这里不是判据：`rustup check` 发现「有新的 stable」时退的是 **100**，
        // 而 100 正是这条刷新最想听到的那句话。判的是它印了什么——印出 stable 那一行
        // 就照着做，印不出来（没网、没装 rustup、被超时砍掉）才是读不到。
        let release = match self
            .run_cargo_fmt_cmd(workdir, BUILTIN_TOOLCHAIN_CHECK)
            .await
        {
            Ok((_, output)) => stable_release_from_check(&output),
            Err(e) => {
                warn!(error = %e, "Could not read which stable release is current; judging with the toolchain this image carries");
                return Some(format!(
                    "判这一版用的不是 CI 那一把编译器：`rustup check` 没有跑成（{e}）"
                ));
            }
        };
        let Some(release) = release else {
            warn!("`rustup check` did not name a stable release; judging with the toolchain this image carries");
            return Some(
                "判这一版用的不是 CI 那一把编译器：`rustup check` 的输出里读不出 stable 是哪一版"
                    .to_string(),
            );
        };
        let release = match release {
            // 镜像里那份 stable 就是最新发布：判据已经与 CI 是同一把，不用装也不用
            // 指——`RUSTUP_TOOLCHAIN=1.99.1` 找不到名为 `stable-…` 的目录，指了反而
            // 让每一条命令都起不来。
            StableRelease::Current => {
                info!("The toolchain that judges this change is the current stable");
                return None;
            }
            StableRelease::Install(release) => release,
        };
        // 装过的就不要再装：这条路径上的一次下载是几百兆，而同一个 Pod 里判的每一笔
        // 变更都要经过这里。
        if let Some(dir) = provisioned_toolchain(release.as_str()) {
            info!(
                release = %release,
                toolchain = %dir.display(),
                "The toolchain that judges this change is the current stable"
            );
            self.remember_judge_toolchain(&release);
            return None;
        }
        let argv: Vec<String> = [
            "rustup",
            "toolchain",
            "install",
            release.as_str(),
            "--profile",
            "minimal",
            "--component",
            "rustfmt",
            "--component",
            "clippy",
        ]
        .iter()
        .map(|arg| (*arg).to_string())
        .collect();
        match self.run_verification_command(workdir, &argv).await {
            Ok((true, output)) => {
                // 退出码 0 不是「这一份能用」：装到一半被打断的那一趟也可能留下一个
                // 组件齐全、却起不来的目录。装完再问一次与「已经装好」同一个判据，
                // 答不上来就退回镜像那一把，并在证据里写明。
                if provisioned_toolchain(release.as_str()).is_none() {
                    warn!(
                        release = %release,
                        output = output.trim(),
                        "The installed toolchain does not start; judging with the toolchain this image carries"
                    );
                    return Some(format!(
                        "判这一版用的不是 CI 那一把编译器：装好的 {release} 起不来（rustfmt --version 没有跑成）"
                    ));
                }
                info!(
                    release = %release,
                    output = output.trim(),
                    "The toolchain that judges this change comes from the latest stable"
                );
                self.remember_judge_toolchain(&release);
                None
            }
            Ok((false, output)) => {
                warn!(
                    release = %release,
                    output = output.trim(),
                    "Could not install the release CI judges with; judging with the toolchain this image carries"
                );
                Some(format!(
                    "判这一版用的不是 CI 那一把编译器：在 RUSTUP_HOME 里装不上 {release}（{}）",
                    output.trim()
                ))
            }
            Err(e) => {
                warn!(release = %release, error = %e, "Could not install the release CI judges with; judging with the toolchain this image carries");
                Some(format!(
                    "判这一版用的不是 CI 那一把编译器：在 RUSTUP_HOME 里装不上 {release}（{e}）"
                ))
            }
        }
    }

    /// 记下这一条变更余下的验证命令该用哪个工具链发布。
    fn remember_judge_toolchain(&self, release: &str) {
        match self.judge_toolchain.lock() {
            Ok(mut slot) => *slot = Some(release.to_string()),
            // 锁中毒是这个进程里别处崩过，不是这笔改动的问题：读不到就退回镜像那一版，
            // 与「刷新没成」是同一条退化路径，证据里那句话照写。
            Err(_) => warn!(
                release = %release,
                "could not remember the toolchain release; the rest of this change is judged by the image's"
            ),
        }
    }

    /// Judge this tree's formatting, conforming it when the formatter would
    /// rewrite it: returns (judgeable, rewritten, combined_output).
    ///
    /// A file the formatter rewrites is rewritten here rather than sent back.
    /// The commit a change lands as is the tree the tests ran against, so
    /// conforming it first is what keeps CI's format check green — and the
    /// alternative costs a whole generation round rather than one reformat:
    /// the producer is a generator that does not carry the formatter's rules,
    /// so an unformatted change returned to it comes back unformatted. The
    /// rewrite is deterministic, parses without compiling, and takes no build
    /// slot, so paying it here is cheaper than any round it saves.
    ///
    /// A rewrite is not a way to land anything: the check runs again after it,
    /// and a tree the formatter still rewrites is refused. That is the state a
    /// change with a syntax error produces, and it is a different fact from one
    /// that merely arrived unformatted — the second is what the rewrite exists
    /// for, and only the first is a defect in the change.
    ///
    /// Two questions before the first check, because a single exit code cannot
    /// answer both. `cargo fmt --check` exits 1 for a file it would rewrite — and
    /// exits 1 just as well when the toolchain it was told to use is not
    /// installed, which is reachable here: `RUSTUP_TOOLCHAIN` is in the
    /// passthrough set. Reading those as one answer would leave every change a
    /// formatter-less deployment was asked to verify unrewritten and refused,
    /// which is a change refused for being unverifiable rather than for being
    /// wrong. So the probe goes first and settles whether there is a formatter
    /// to ask at all; only after that does a nonzero exit mean the tree is what
    /// the formatter rewrites.
    ///
    /// 工具链先刷新一趟（[`Self::refresh_builtin_toolchain`]）：判这笔改动的
    /// rustfmt 得是 CI 判它的那一把，否则下面的"改写"改的是另一种形状。
    async fn run_cargo_fmt(&self, workdir: &Path) -> SFResult<(bool, bool, String)> {
        let stale = self.refresh_builtin_toolchain(workdir).await;
        let (available, why) = self.run_cargo_fmt_cmd(workdir, BUILTIN_FMT_PROBE).await?;
        if !available {
            return Err(SFError::IO(format!(
                "the format check has no formatter to ask: {why}"
            )));
        }
        info!("Running cargo fmt --all -- --check");
        let (clean, checked) = self.run_cargo_fmt_cmd(workdir, BUILTIN_FMT_CHECK).await?;
        // 工具链没刷成的那句话跟着判据走：这句在"这笔改动为什么被判红"的证据里，
        // 与只存在于某一刻日志里不同——落在变更记录上才有人读得到。
        let checked = match stale {
            Some(note) => format!("{note}\n{checked}"),
            None => checked,
        };
        if clean {
            return Ok((true, false, checked));
        }
        info!("Conforming the change to what this workspace's formatter produces");
        let (ran, rewrite_output) = self.run_cargo_fmt_cmd(workdir, BUILTIN_FMT_CONFORM).await?;
        let evidence = format!("{checked}\n{rewrite_output}");
        if !ran {
            return Ok((false, false, evidence));
        }
        let (conformed, rechecked) = self.run_cargo_fmt_cmd(workdir, BUILTIN_FMT_CHECK).await?;
        let evidence = format!("{evidence}\n{rechecked}");
        Ok(if conformed {
            (true, true, evidence)
        } else {
            (false, false, evidence)
        })
    }

    /// What this deployment's formatting stage reads for this tree.
    ///
    /// Three declarations, three readings. The built-in formatter is the one
    /// path that can rewrite the tree, and the one whose probe separates "no
    /// formatter to ask" from "not what the formatter produces". A declared
    /// command is asked the same question and nothing more: it is a check, and
    /// a tree it does not produce is refused rather than conformed, because a
    /// declared command is never assumed to be able to rewrite anything. A
    /// deployment that declares none gets no reading, and its change's own
    /// record carries that fact — a stage that never ran and a stage that ran
    /// and found nothing are different readings, and only one of them is true.
    async fn judge_format(&self, workdir: &Path) -> SFResult<FormatVerdict> {
        match self.fmt_check_command.as_deref() {
            None => match self.run_cargo_fmt(workdir).await? {
                // 判成的那条路也要带上那句话：工具链没刷成时这一版是用镜像那一把
                // 判的，而它和 CI 那把不一定是同一次发布。今天这句被丢在这里，于是
                // 「这一笔的判据不是最新 stable」只出现在红了的记录上——绿的、落了地
                // 然后再被 CI 判红的那一笔，正是最需要读到它的时候。
                (true, rewritten, note) => Ok(FormatVerdict::Conformed { rewritten, note }),
                (false, _, evidence) => Ok(FormatVerdict::Differs(format!(
                    "The formatter could not make this tree what it produces:\n{evidence}"
                ))),
            },
            Some([]) => Ok(FormatVerdict::Conformed {
                rewritten: false,
                note:
                    "This deployment declares no formatter: the change was not checked against one."
                        .to_string(),
            }),
            Some(argv) => {
                let line = argv.join(" ");
                info!(command = %line, "Running the formatter this deployment declares");
                match self.run_verification_command(workdir, argv).await {
                    Ok((true, _)) => Ok(FormatVerdict::Conformed {
                        rewritten: false,
                        note: format!(
                            "{line}: the tree is what this deployment's formatter produces"
                        ),
                    }),
                    Ok((false, evidence)) => Ok(FormatVerdict::Differs(format!(
                        "The formatter this deployment declares does not produce this tree \
                         (the change must arrive already conformed; a declared formatter is \
                         not asked to rewrite it):\n{evidence}"
                    ))),
                    // A command that cannot be started is the same fact the
                    // built-in probe exists to name: there is no formatter to
                    // ask, so nothing was judged.
                    Err(e) => Err(SFError::IO(format!(
                        "the format check has no formatter to ask: {e}"
                    ))),
                }
            }
        }
    }

    /// The two scopes this change's verification runs under, or the whole
    /// workspace for both.
    ///
    /// The workspace has to come from cargo rather than from the directory
    /// names under `crates/`: a member's directory and its package name are
    /// two different things (`crates/bootstrap` builds `cogneva-bootstrap`),
    /// and `-p` takes the package name. `--no-deps` reads manifests only — no
    /// resolution, no compilation, no build slot — so this costs milliseconds
    /// against the compile it lets the pipeline skip.
    ///
    /// Every failure returns the unscoped answer: a manifest this run cannot
    /// read is not a fact about the change, and the judgement must stay the one
    /// it already was.
    async fn verification_scopes(
        &self,
        workdir: &Path,
        change_content: &str,
    ) -> SFResult<VerificationScopes> {
        if !workdir.join("Cargo.toml").exists() {
            return Ok(VerificationScopes::unscoped_project());
        }
        let affected = cog_core::contract::reflection::parse_diff_affected_files(change_content)
            .map_err(|e| SFError::Validation(format!("cannot read the change's paths: {e}")))?;
        let layout = self.workspace_packages(workdir).await.ok_or_else(|| {
            SFError::IO("cargo metadata could not be read to scope local verification".into())
        })?;
        scopes_for(&affected, &layout).map_err(SFError::Validation)
    }

    /// The workspace as cargo resolved it — members, the assembly, and which
    /// member depends on which — or `None` when this run cannot read it.
    ///
    /// The assembly is the member that builds the binary the deployment runs —
    /// named by the one constant that names it, not by a crate name written
    /// here. It is the only member whose test suite can hold a contract that
    /// judges the tree from the outside: it links every other member, so a test
    /// there can read any crate's sources, and no dependency edge runs the
    /// other way. A workspace with no such target yields `None` and keeps the
    /// suite scope exactly as it was.
    async fn workspace_packages(&self, workdir: &Path) -> Option<WorkspaceLayout> {
        let mut cmd = tokio::process::Command::new("cargo");
        cmd.args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .current_dir(workdir)
        .kill_on_drop(true);
        self.apply_verification_env(&mut cmd);
        let cog_core::progress::ChildOutcome::Exited(output) =
            cog_core::progress::run_child_watched(cmd, "verification:cargo-metadata")
                .await
                .ok()?;
        if !output.status.success() {
            return None;
        }
        let doc: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
        let root = workdir.canonicalize().ok()?;
        let mut members = Vec::new();
        let mut assembly = None;
        for package in doc.get("packages")?.as_array()? {
            let name = package.get("name")?.as_str()?.to_string();
            let manifest = PathBuf::from(package.get("manifest_path")?.as_str()?);
            let dir = manifest.parent()?.strip_prefix(&root).ok()?;
            if builds_the_deployed_binary(package) {
                assembly = Some(name.clone());
            }
            members.push((name, dir.to_string_lossy().replace('\\', "/")));
        }
        let mut edges = Vec::new();
        for package in doc.get("packages")?.as_array()? {
            let dependent = package.get("name")?.as_str()?.to_string();
            for dependency in package.get("dependencies")?.as_array()? {
                let Some(target) = dependency_target(dependency, &root, &members) else {
                    continue;
                };
                if target != dependent {
                    edges.push((dependent.clone(), target));
                }
            }
        }
        Some(WorkspaceLayout {
            members,
            assembly,
            edges,
        })
    }

    /// Run the configured test command and return (success, combined_output).
    ///
    /// The command is the deployment's, not this crate's: a project that is not
    /// a Rust workspace is judged by its own suite, and the default is the one
    /// every deployment ran while this was hardcoded.
    ///
    /// An empty command is refused rather than treated as "nothing to run":
    /// accepting a change because no criterion was reachable is the one reading
    /// of a missing command that must not be available, and it is the reading a
    /// typo in a config file would produce.
    async fn run_test_command(
        &self,
        workdir: &Path,
        packages: Option<&[String]>,
    ) -> SFResult<(bool, String)> {
        let Some(program) = self.test_command.first() else {
            return Err(SFError::Config(
                "self_evolution.test_command is empty: no command would judge this change".into(),
            ));
        };
        let argv = match packages {
            Some(packages) => scoped_argv(&self.test_command, packages),
            None => self.test_command.clone(),
        };
        let line = argv.join(" ");
        // The heaviest build this host runs, so it is the one the slot exists
        // for. Bound to a named variable, not `_`: an underscore drops the
        // permit on the spot and would bound nothing at all.
        let _slot = crate::build_gate::acquire("change verification").await?;
        let mut cmd = tokio::process::Command::new(program);
        cmd.args(&argv[1..]).current_dir(workdir).kill_on_drop(true);
        self.apply_verification_env(&mut cmd);

        let started = Instant::now();
        let id = format!("verification:{line}");
        let cog_core::progress::ChildOutcome::Exited(output) =
            cog_core::progress::run_child_watched(cmd, &id)
                .await
                .map_err(|e| SFError::IO(format!("Failed to run {line}: {e}")))?;
        if let Some(budget) = &self.budget {
            budget.record_run(
                crate::verification_budget::KIND_TEST,
                started.elapsed().as_secs(),
            );
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        let combined = format!("{}{}", stdout, stderr);
        Ok((output.status.success(), combined))
    }

    /// The configured test command as it is written to the change's evidence.
    ///
    /// This is what makes the config item readable: the record left behind by a
    /// rejection names the command that judged it, so a deployment running a
    /// command other than the default can be told from one that is not.
    fn test_command_line(&self) -> String {
        self.test_command.join(" ")
    }

    /// The command this deployment's lint stage would run, as it is written to
    /// the change's evidence.
    ///
    /// Declaring no linter is not the same as declaring the built-in one, but
    /// the line a deployment reads here is the line that ran: with nothing
    /// declared that is the built-in linter, and with one declared it is that
    /// command, so a record that says the linter did not run names the linter
    /// the deployment actually asked for.
    fn lint_command_line(&self) -> String {
        match self.lint_command.as_deref() {
            Some(argv) if !argv.is_empty() => argv.join(" "),
            _ => BUILTIN_LINT_LINE.to_string(),
        }
    }

    /// Run the built-in linter's command over the workspace and return
    /// (succeeded, output).
    ///
    /// The same command the gate runs, in the one form that lets the verdict be
    /// attributed at all: `--message-format=json` changes what the run says,
    /// not what it finds, and leaves the exit status alone.
    ///
    /// Bounded by the test budget rather than by a knob of its own. It is a
    /// whole-workspace compile of the same scale, on the same tree, that budget
    /// already bounds, so one number covers both jobs, and a second knob would
    /// have to be set to the same value to be right — one more way for a
    /// deployment to be configured into a criterion that refuses everything or
    /// nothing.
    ///
    /// Nothing is recorded in the budget sink under its own name: the sink's
    /// kinds are the two budgets, and writing a third job's duration into the
    /// `test` kind would make that reading mean "the last workspace compile of
    /// either job" while still claiming to be one kind.
    ///
    /// No slot is taken here: the stage takes one for whichever linter it runs,
    /// so that this command and a deployment's own are one gated command each
    /// to the wall bound rather than two.
    async fn run_cargo_clippy(
        &self,
        workdir: &Path,
        packages: Option<&[String]>,
    ) -> SFResult<(bool, String)> {
        let mut argv: Vec<String> = BUILTIN_LINT.iter().map(|arg| (*arg).to_string()).collect();
        if let Some(packages) = packages {
            argv = scoped_argv(&argv, packages);
        }
        info!(command = %argv.join(" "), "Running the built-in linter");
        let inherited = std::env::var("RUSTFLAGS").unwrap_or_default();
        let rustflags = if inherited.trim().is_empty() {
            BUILTIN_LINT_RUSTFLAGS.to_string()
        } else {
            format!("{} {BUILTIN_LINT_RUSTFLAGS}", inherited.trim_end())
        };
        self.run_verification_command_with_env(workdir, &argv, &[("RUSTFLAGS", rustflags)])
            .await
    }

    /// What this deployment's linter reads for this tree, as the sentence the
    /// change's own record carries, or a refusal.
    ///
    /// The build slot is taken once, here, for whichever linter runs: a declared
    /// linter is the same kind of work as the built-in one — a whole-tree read
    /// that compiles — so a deployment that declares one is not thereby allowed
    /// to run it beside the host's other builds, and the two are one gated
    /// command to the wall bound rather than two. A deployment that declares no
    /// linter returns before the slot is taken, because there is no work for a
    /// slot to bound.
    ///
    /// A declared linter is judged by its exit status on this tree, and that is
    /// all it can be judged by: the comparison that separates a finding the
    /// change wrote from one the tree already carried reads the compiler's
    /// diagnostic interchange, and no other linter speaks it. So a declared
    /// linter that refuses the tree refuses the change — reading its findings
    /// as the tree's own would need the comparison that is not available, and
    /// reading the absence of parseable findings as "nothing was reported"
    /// would be the reading a linter that never ran produces. A deployment
    /// whose linter cannot be attributed either declares one that can, or
    /// declares none.
    ///
    /// The un-attributable answer is the declared linter's alone. The built-in
    /// one always speaks the interchange, and where it exits non-zero on a tree
    /// it cannot parse there is a compilation error for the suite to answer
    /// for, not a linter refusing the change; reading that as `LintRefused`
    /// would retire a change for a verdict the lint criterion never made.
    ///
    /// A built-in linter that exits non-zero with nothing in the interchange is
    /// not a tree with no findings, it is a tree no linter read: the command was
    /// not found, the toolchain would not start, or the run died first. That
    /// answers [`LintVerdict::Unmeasured`] and never a clean tree, so a host
    /// without the linter cannot pass changes through the stage unlinted.
    async fn judge_lint(
        &self,
        workdir: &Path,
        change_id: &str,
        packages: Option<&[String]>,
    ) -> SFResult<LintVerdict> {
        let declared = match self.lint_command.as_deref() {
            Some([]) => return Ok(LintVerdict::NotDeclared),
            Some(argv) => Some(argv),
            None => None,
        };
        // 取槽之前先问：这一笔属不属于当前那一轮钉住的那一批。
        //
        // 平台的循环已经按那一批下发（`pinned_batch`），但「下发过」与「这一笔真在批里」
        // 之间还有一段路：重放、手动提交、上一轮遗留的任务都会走到这里。构建槽是这条
        // 流水线上最贵的一步，让一个不在批里的变更先付掉它，这一轮就多编译了一次。
        //
        // 读不到批次就不判：那是「这台机器答不了」，不是「这一笔不在批里」。
        if let Some(rounds) = self.rounds.as_ref() {
            match rounds.current().await {
                Ok(Some(open)) if !open.batch.is_empty() => {
                    if !open
                        .batch
                        .iter()
                        .any(|prefix| change_id.starts_with(prefix))
                    {
                        return Err(SFError::Config(format!(
                            "这一笔（{change_id}）不在当前那一轮（{}）钉住的 {} 条里：\
                             批次外的变更不在这条流水线上取构建槽",
                            open.round,
                            open.batch.len()
                        )));
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "读不到当前那一轮，这一笔按「没有批次」放行");
                }
            }
        }
        let _slot = crate::build_gate::acquire("change lint verification").await?;
        let (line, passed, output) = match declared {
            Some(argv) => {
                let line = argv.join(" ");
                info!(command = %line, "Running the linter this deployment declares");
                let (passed, output) = self.run_verification_command(workdir, argv).await?;
                (line, passed, output)
            }
            None => {
                let (passed, output) = self.run_cargo_clippy(workdir, packages).await?;
                (lint_command_line_for(packages).to_string(), passed, output)
            }
        };
        if passed {
            return Ok(LintVerdict::Clean(format!(
                "{line}: no diagnostics on this tree"
            )));
        }
        if declared.is_none() {
            // The built-in linter always speaks the interchange, and under
            // `RUSTFLAGS=-D warnings` a non-zero exit always carries at least one
            // diagnostic. So a non-zero exit with nothing in it is a command
            // that did not run -- a missing `clippy`, a toolchain that would
            // not start, a run killed before it read the tree. Reporting that
            // as "no diagnostic is on a line this change wrote" would turn a
            // tree nobody linted into a tree that linted clean, which is the
            // one reading this stage exists to refuse.
            if !cog_core::contract::reflection::has_compiler_messages(&output) {
                warn!(
                    change_id = %change_id,
                    command = %line,
                    "The built-in linter exited non-zero without reporting anything"
                );
                return Ok(LintVerdict::Unmeasured(format!(
                    "{line} exited non-zero and reported nothing in the compiler's diagnostic \
                     interchange, so this tree was not judged by a linter at all:\n{output}"
                )));
            }
            return Ok(LintVerdict::Attributable { line, output });
        }
        if cog_core::contract::reflection::has_compiler_messages(&output) {
            return Ok(LintVerdict::Attributable { line, output });
        }
        warn!(
            change_id = %change_id,
            command = %line,
            "The declared linter refuses this tree and its findings cannot be attributed to lines"
        );
        Ok(LintVerdict::Unattributable(format!(
            "The linter this deployment declares refuses this tree, and its findings are not in \
             the compiler's diagnostic interchange, so none of them can be shown to be the \
             tree's own rather than this change's:\n{output}"
        )))
    }

    /// The lines the applied change wrote, read from the tree that will land.
    ///
    /// The artifact's own line numbers are the numbers of a tree that no longer
    /// exists by the time the linter speaks: the formatter conforms the tree
    /// first, and a rewrite that splits one written line into two moves every
    /// line after it. A reader holding compiled spans against the artifact's
    /// numbering would then attribute findings to lines the change never wrote
    /// — and, where the shift went the other way, miss the ones it did.
    ///
    /// Read this way the diff has one writer only as long as the baseline is
    /// what the formatter produces: on a baseline it would rewrite, the formatter
    /// puts its rewrite of that baseline into the same diff, and a line the
    /// change never wrote arrives here as one it did. That is the caller's to
    /// establish before it reads a verdict off this — see the check the stage
    /// runs while the tree still is the baseline. This function cannot tell the
    /// two writers apart and does not try to.
    ///
    /// A file the change creates is untracked, and a worktree diff does not
    /// list those. The change itself says which files it creates, and for those
    /// the whole file is what it wrote.
    async fn applied_change_lines(
        &self,
        workdir: &Path,
        change_content: &str,
    ) -> SFResult<BTreeMap<String, BTreeSet<u64>>> {
        let diff = self
            .git_try(workdir, &["diff", "HEAD"])
            .await
            .ok_or_else(|| {
                SFError::IO(format!(
                    "could not read the applied change from {}",
                    workdir.display()
                ))
            })?;
        let mut written = cog_core::contract::reflection::diff_added_lines(&diff);

        for target in cog_core::parse_diff_targets(change_content) {
            if target.kind != cog_core::DiffTargetKind::Create {
                continue;
            }
            let Ok(text) = tokio::fs::read_to_string(workdir.join(&target.path)).await else {
                continue;
            };
            let lines: BTreeSet<u64> = (1..=text.lines().count() as u64).collect();
            written.insert(target.path, lines);
        }
        Ok(written)
    }

    /// The refusal this change earns for writing only defaults nothing reads,
    /// `None` when it has an effect somewhere.
    ///
    /// The chart's `cogneva.json` stands for the deployment's configuration
    /// here: `deploy/k3s` and `deploy/rendered` are held to it by the parity and
    /// freshness gates rather than carrying keys of their own. A document that
    /// cannot be read or parsed, or a written file that cannot be read back,
    /// answers `None`: the criterion is "every document writes the key", and an
    /// unread document has not been shown to. Reading no documents is not the
    /// same finding as reading them and not finding the key, and only the
    /// second one refuses a change.
    async fn unreachable_default_reason(
        &self,
        workdir: &Path,
        change_content: &str,
    ) -> Option<String> {
        const DOCUMENTS: &[&str] = &["config/cogneva.json"];
        let mut documents = Vec::with_capacity(DOCUMENTS.len());
        for path in DOCUMENTS {
            let text = tokio::fs::read_to_string(workdir.join(path)).await.ok()?;
            documents.push(serde_json::from_str(&text).ok()?);
        }

        let written = self
            .applied_change_lines(workdir, change_content)
            .await
            .ok()?;
        let mut sources = BTreeMap::new();
        for file in written.keys() {
            let text = tokio::fs::read_to_string(workdir.join(file)).await.ok()?;
            sources.insert(file.clone(), text);
        }

        let unreachable =
            crate::config_reachability::unreachable_defaults(&written, &sources, &documents);
        if unreachable.is_empty() {
            return None;
        }
        let named = unreachable
            .iter()
            .map(|d| format!("{}:{} {}", d.file, d.line, d.key))
            .collect::<Vec<_>>()
            .join("\n  ");
        Some(format!(
            "Every line this change writes is a literal in an `impl Default for *Config`, \
             and every configuration document this deployment ships writes that key \
             ({}) — the document's value is the one the process reads, so these defaults \
             are unreachable and the change has no effect:\n  {named}",
            DOCUMENTS.join(", ")
        ))
    }

    /// 工作流在这一次提交上会跑的门，逐个从工作流文件里读出来。
    ///
    /// 不在这里另抄一份清单：抄一份就是两处各自维护，工作流加了门而这里没加，
    /// 那个门就永远只在落地二十分钟后、在别人头上红一次。读出来的命令带着工作流
    /// 现场才有的参数时（`${range}` 一类）标成「要参数」——那些要的是提交区间，
    /// 而待判的这棵树上此刻没有提交，硬跑等于拿空串去问一个必然为假的问题。
    ///
    /// 读的是所有行，不是只看 `run:` 开头的行：工作流里多行命令写成 `run: |`，
    /// 命令本身在下面几行，只认 `run:` 那一行会把它们整段漏掉。
    fn ci_gate_commands(workdir: &Path) -> SFResult<Vec<RepoGateCommand>> {
        let path = workdir.join(CI_WORKFLOW_FILE);
        let text = std::fs::read_to_string(&path).map_err(|e| {
            SFError::IO(format!(
                "could not read the workflow that names the gates: {}: {e}",
                path.display()
            ))
        })?;
        let mut out: Vec<RepoGateCommand> = Vec::new();
        for line in text.lines() {
            let Some(command) = gate_in_line(line) else {
                continue;
            };
            if out.iter().any(|known| known.argv == command.argv) {
                continue;
            }
            out.push(command);
        }
        Ok(out)
    }

    /// CI 会跑的那些门，在这一次变更上是什么结果。
    ///
    /// 这些门判的是「整棵树还自洽吗」——一条路由的两端、一个值的两个名字、一面
    /// 屏幕的消费者。它们住在壳脚本里，不在任何 crate 的测试目标里，所以按包收窄
    /// 的本地验证一条都执行不到；它们第一次开口就在上游 CI，那时主干已经往前走了
    /// 几版，红的账记在别人头上。
    ///
    /// 三种退出码，三件事：`0` 是过了；`1`（或别的非零）是这一条判据在这棵树上
    /// 不成立；`2` 是门自己说的「我跑不了」——缺依赖、缺文件、用法不对（这条约定
    /// 全树在用：`command -v python3 >/dev/null || { …; exit 2; }`）。第三支不读成
    /// 通过，也不读成失败：它记在读数里，读的人知道这一条**没被问过**。
    async fn run_repo_gates(
        workdir: &Path,
        only: Option<&[String]>,
        target_dir: Option<&Path>,
    ) -> SFResult<RepoGateRun> {
        let commands = Self::ci_gate_commands(workdir)?;
        let mut run = RepoGateRun {
            asked: Vec::new(),
            passed: 0,
            failed: Vec::new(),
            not_asked: Vec::new(),
            interrupted: false,
        };
        // 门禁那一段没有按秒的界：每一条各自按「还在不在动」判（`cog_core::progress`），
        // 一段静默超过这个部署见过的最长一步才算停住。原先那个共享的 deadline 是
        // 整段的墙：它到点之后剩下的门一条都不问，而「没问过」在读数上与被判红连着。
        for gate in commands {
            let line = gate.line();
            if let Some(only) = only {
                if !only.iter().any(|name| name == &line) {
                    continue;
                }
            }
            if gate.takes_arguments {
                run.not_asked
                    .push((line, "the workflow passes it an argument".into()));
                continue;
            }
            let mut cmd = tokio::process::Command::new(&gate.argv[0]);
            cmd.args(&gate.argv[1..])
                .current_dir(workdir)
                .kill_on_drop(true);
            // 门禁里现在有会编译的命令（`check-live-services.sh` 跑的是
            // `cargo test -- --ignored`）。不给它目标目录，cargo 就在工作树里
            // 按默认的 `target/` 从零编一遍整棵 workspace——那一段的时长从几十秒
            // 变成十几分钟，而它编出来的东西与套件那一段刚编过的字节一模一样。
            // 给的是同一个共享目录，指纹对得上，一条都不用重编。
            //
            // 只补这一条，不清空环境：门禁脚本读的是部署现场（`PATH`、套件那边的
            // 测试库地址），而那段白名单是给**断言进程**用的——门禁判的是整棵树，
            // 不是一条断言。
            if let Some(dir) = target_dir {
                cmd.env("CARGO_TARGET_DIR", dir);
            }
            let output = match cog_core::progress::run_child_watched(
                cmd,
                &format!("verification:repo-gate:{line}"),
            )
            .await
            {
                Ok(cog_core::progress::ChildOutcome::Exited(output)) => output,
                // 启动不起来与门自己说「跑不了」是同一件事：这一条没被问过。差别只在
                // 谁说的——门用退出码 2 说，操作系统用 errno 说。让一条启动不起来的
                // 命令把整段门禁带走，这条变更就连别的门的结果都拿不到，而读数上看起来
                // 是「这一段没跑完」，不是「这一条有问题」。
                Err(e) => {
                    run.not_asked
                        .push((line, format!("could not be launched: {e}")));
                    continue;
                }
            };
            run.asked.push(line.clone());
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            match output.status.code() {
                Some(0) => run.passed += 1,
                Some(2) => run.not_asked.push((line, last_line_of(&text).to_string())),
                _ => run.failed.push((line, tail_of(&text))),
            }
        }
        Ok(run)
    }

    /// 门禁红了之后，问一句「这棵树自己不跑这个变更时，这几条是不是也红」。
    ///
    /// 与测试那条基线同一个道理、同一个做法：把变更拿下去再跑一遍，然后把变更
    /// 原样放回来。只跑红掉的那几条，所以只有红的那一次付这份钱。
    async fn gates_beyond_baseline(
        &self,
        workdir: &Path,
        change_content: &str,
        failing: &[(String, String)],
    ) -> SFResult<BTreeSet<String>> {
        let names: Vec<String> = failing.iter().map(|(script, _)| script.clone()).collect();
        self.git_reset_hard(workdir, change_content).await?;
        let baseline =
            Self::run_repo_gates(workdir, Some(&names), self.target_dir.as_deref()).await?;
        self.git_apply(workdir, change_content).await.map_err(|e| {
            SFError::IO(format!(
                "could not put the change back after reading the tree's own gate failures: {e}"
            ))
        })?;
        if self.fmt_check_command.is_none() {
            match self.run_cargo_fmt(workdir).await {
                Ok((true, _, _)) => {}
                Ok((false, _, output)) => {
                    return Err(SFError::IO(format!(
                        "could not conform the change to the formatter after reading the tree's own \
                         gate failures:\n{output}"
                    )));
                }
                Err(e) => {
                    return Err(SFError::IO(format!(
                        "could not run the formatter after reading the tree's own gate failures: {e}"
                    )));
                }
            }
        }
        Ok(baseline
            .failed
            .into_iter()
            .map(|(script, _)| script)
            .collect())
    }

    /// Split a failing run's tests into the ones this revision was already
    /// failing and the ones it was passing.
    ///
    /// Only the second group is evidence about the change. The first is
    /// evidence about the tree, and it is what a red mainline looks like from
    /// inside one change's verification: every change inherits the same
    /// failures, so convicting on them retires every change and the chain
    /// stops — including the change that would have repaired the tree.
    async fn failures_beyond_baseline(
        &self,
        workdir: &Path,
        change_content: &str,
        output: &str,
        packages: Option<&[String]>,
    ) -> SFResult<FailureAttribution> {
        let failing = cog_core::contract::reflection::failing_tests(output);
        // A run can fail without naming a test — a compile error, a dead
        // harness. There is no baseline that names tests to compare against,
        // and the change is the only difference from the tree the baseline was
        // read on, so it stays the change's to answer for.
        if failing.is_empty() {
            return Ok(FailureAttribution::NotATestFailure);
        }
        let baseline = self
            .baseline_failing_tests(workdir, change_content, packages)
            .await?;
        let introduced: Vec<String> = failing.difference(&baseline).cloned().collect();
        if introduced.is_empty() {
            Ok(FailureAttribution::PreExisting(
                failing.into_iter().collect(),
            ))
        } else {
            Ok(FailureAttribution::Introduced(introduced))
        }
    }

    /// The tests this workdir's revision fails with no change applied.
    ///
    /// Read on the same tree, at the same revision, with the change taken back
    /// off — not from the base revision the change was generated against. The
    /// question is what *this* tree does on its own, and the tree is what the
    /// change is about to be committed onto.
    ///
    /// The change is put back exactly as this run found it, formatter and all:
    /// the tree being judged is the conformed one, and re-applying the raw
    /// content would silently undo the formatting this same run just applied
    /// and commit a tree the format check rejects. A deployment that declares
    /// its own formatter, or none, has no rewrite in it to undo — a declared
    /// formatter only ever checks, and the change went on the tree as it
    /// arrived — so the raw content is what the run found.
    async fn baseline_failing_tests(
        &self,
        workdir: &Path,
        change_content: &str,
        packages: Option<&[String]>,
    ) -> SFResult<BTreeSet<String>> {
        let rev = self.workspace_rev(workdir).await?;
        let scope: Vec<String> = packages.map(|list| list.to_vec()).unwrap_or_default();
        if let Some((cached_rev, cached_scope, tests)) =
            self.baseline_failures.lock().await.as_ref()
        {
            if *cached_rev == rev && *cached_scope == scope {
                return Ok(tests.clone());
            }
        }

        self.git_reset_hard(workdir, change_content).await?;
        let (_, baseline_output) = self.run_test_command(workdir, packages).await?;

        self.git_apply(workdir, change_content).await.map_err(|e| {
            SFError::IO(format!(
                "could not put the change back after reading the tree's own test failures: {e}"
            ))
        })?;
        // Only the built-in formatter rewrites the tree, so only it has a
        // rewrite to re-apply here. A declared one checks and does not rewrite,
        // and a deployment that declares none has nothing to run.
        if self.fmt_check_command.is_none() {
            match self.run_cargo_fmt(workdir).await {
                Ok((true, _, _)) => {}
                Ok((false, _, output)) => {
                    return Err(SFError::IO(format!(
                        "could not conform the change to the formatter after reading the tree's own test failures:\n{output}"
                    )));
                }
                Err(e) => {
                    return Err(SFError::IO(format!(
                        "could not run the formatter after reading the tree's own test failures: {e}"
                    )));
                }
            }
        }

        let tests = cog_core::contract::reflection::failing_tests(&baseline_output);
        info!(
            rev = %rev,
            count = tests.len(),
            "Read the tests this revision fails before any change is applied"
        );
        *self.baseline_failures.lock().await = Some((rev, scope, tests.clone()));
        Ok(tests)
    }

    /// What the same linter reports on this revision with the change taken off.
    ///
    /// Called only when the linter reported something and none of it was on a
    /// line the change wrote — the shape where the finding is real, the change
    /// put it there, and the line it sits on belongs to someone else. The
    /// change comes off, the same command runs over the same packages, and the
    /// change goes back on with the same care as the test baseline: a tree left
    /// reverted would be judged as a change it is not.
    ///
    /// The same command, not one like it: a deployment that declared its linter
    /// had that command run unscoped for the verdict above, so the baseline run
    /// is that command and not the built-in one scoped to the change.
    ///
    /// It takes the build slot like the verdict's run does: it is a compile of
    /// the same packages, and a stage that runs it beside the host's other
    /// builds would be spending the one budget this gate exists to respect. The
    /// asker's name is the same because the work is the same work.
    async fn lints_beyond_baseline(
        &self,
        workdir: &Path,
        change_content: &str,
        packages: Option<&[String]>,
        now: &str,
    ) -> SFResult<Vec<(cog_core::contract::reflection::LintFinding, usize)>> {
        let _slot = crate::build_gate::acquire("change lint verification").await?;
        self.git_reset_hard(workdir, change_content).await?;
        let baseline = match self.lint_command.as_deref() {
            Some(argv) if !argv.is_empty() => self.run_verification_command(workdir, argv).await?.1,
            _ => self.run_cargo_clippy(workdir, packages).await?.1,
        };
        self.git_apply(workdir, change_content).await.map_err(|e| {
            SFError::IO(format!(
                "could not put the change back after reading the tree's own lints: {e}"
            ))
        })?;
        if self.fmt_check_command.is_none() {
            match self.run_cargo_fmt(workdir).await {
                Ok((true, _, _)) => {}
                Ok((false, _, output)) => {
                    return Err(SFError::IO(format!(
                        "could not conform the change to the formatter after reading the tree's \
                         own lints:\n{output}"
                    )));
                }
                Err(e) => {
                    return Err(SFError::IO(format!(
                        "could not run the formatter after reading the tree's own lints: {e}"
                    )));
                }
            }
        }
        Ok(cog_core::contract::reflection::lints_beyond_baseline(
            now, &baseline,
        ))
    }

    /// The revision of the workspace being verified.
    async fn workspace_rev(&self, workdir: &Path) -> SFResult<String> {
        self.git_try(workdir, &["rev-parse", "HEAD"])
            .await
            .ok_or_else(|| {
                SFError::IO(format!(
                    "could not read the revision of the workspace at {}",
                    workdir.display()
                ))
            })
    }
}

/// Which defect a failed `git apply --check` reported.
///
/// The check answers with one exit status, but it names two different defects
/// on stderr: a patch whose hunk headers do not add up never was a unified
/// diff, while a patch whose context is not in the tree is a diff about the
/// wrong revision. Both are refusals, and the cause is not decoration — it is
/// the requirement the next attempt is generated against, and the label the
/// refusal is counted under. Reading only the exit status files the first
/// defect under the second's name, and the generator is then told to go check
/// its context when the artifact it was handed is malformed.
///
/// The string git already printed is where the distinction lives, so it is
/// read rather than re-derived: a second parser here would be a second judge
/// of whether the patch is well-formed, and the one that decides the refusal
/// has to be the same one that names it.
///
/// Anything unrecognised keeps the context verdict. A message nobody has
/// classified is not evidence of a defect nobody has seen, and the refusal it
/// already produced is no worse for keeping the name it had.
fn apply_failure_cause(stderr: &str) -> cog_core::RejectionCause {
    if stderr.contains("corrupt patch") {
        cog_core::RejectionCause::MalformedDiff
    } else {
        cog_core::RejectionCause::ContextDoesNotApply
    }
}

/// Resolve the path of a file a patch is about to create.
///
/// There is no file for `canonicalize` to speak for — the patch is what brings
/// it into being — and its parent directories need not exist either, since a
/// patch creates them on the way (verified against `git apply`). What can
/// still be checked is the deepest ancestor that does exist: canonicalizing it
/// stops a symlinked directory pointing out of the tree from being followed on
/// the way to the new file.
///
/// `..` never reaches here. It is refused before the kind is even consulted,
/// because `git apply` refuses it too ("invalid path") — resolving it lexically
/// instead would let a path the apply gate is about to reject pass this
/// judgement, which is the same kind of unactionable defect this whole path
/// exists to name early.
fn resolve_created_path(
    absolute: &Path,
    canonical_root: &Path,
    reported: &Path,
) -> SFResult<PathBuf> {
    let normalized: PathBuf = absolute
        .components()
        .filter(|component| !matches!(component, std::path::Component::CurDir))
        .collect();

    if !normalized.starts_with(canonical_root) {
        return Err(SFError::Validation(format!(
            "Target path escapes project root: {}",
            reported.display()
        )));
    }

    let mut existing = normalized.as_path();
    while !existing.exists() {
        match existing.parent() {
            Some(parent) => existing = parent,
            None => break,
        }
    }
    let canonical_existing = existing.canonicalize().map_err(|e| {
        SFError::IO(format!(
            "Failed to canonicalize {} while resolving {}: {}",
            existing.display(),
            reported.display(),
            e
        ))
    })?;
    if !canonical_existing.starts_with(canonical_root) {
        return Err(SFError::Validation(format!(
            "Target path escapes project root: {}",
            reported.display()
        )));
    }

    Ok(normalized)
}

/// The files a goal names that this checkout can confirm are real.
///
/// Two ways a goal names a file, and each needs a different side to be right.
/// A path it spells out (`crates/x/y.rs`) is checked where it points. A bare
/// word (`README`) is not a name at all until something says so — so the
/// checkout supplies the candidates and the goal is asked which of them it
/// means. Running the question that way is what keeps `improve` and `module`
/// out of the answer without a stopword list to maintain.
///
/// Only the checkout root is offered as candidates. A goal naming `README` is
/// taken to mean the one the project shows at its top, and widening the search
/// would make the same goal resolve differently as the tree grows.
fn goal_anchors(goal: &str, project_root: &Path) -> Vec<String> {
    let mut anchors: Vec<String> = Vec::new();
    let mut push = |name: String| {
        if !anchors.iter().any(|seen| seen == &name) {
            anchors.push(name);
        }
    };

    for named in cog_core::paths_named_in_goal(goal) {
        if project_root.join(&named).exists() {
            push(named);
        }
    }

    let Ok(entries) = std::fs::read_dir(project_root) else {
        return anchors;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        let stem = Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(file_name);
        if cog_core::mentions_name(goal, file_name) || cog_core::mentions_name(goal, stem) {
            push(file_name.to_string());
        }
    }

    anchors
}

/// Whether `target` is `anchor` or sits inside it. Written bare, `README` and
/// `README` are the same name; written with a trailing slash, a goal naming a
/// directory still covers the files under it.
fn names_same_or_nested(target: &str, anchor: &str) -> bool {
    let target = target.trim_matches('/');
    let anchor = anchor.trim_matches('/');
    target == anchor
        || target.starts_with(&format!("{anchor}/"))
        || anchor.starts_with(&format!("{target}/"))
}

#[cfg(test)]
mod unit_of_work_tests {
    use super::*;

    /// 从候选读回来的那一版仍然属于同一个目标。
    ///
    /// 没有这次改动这条会红：`result_from_candidate` 把 `unit_of_work` 写成
    /// `None`，重放/重投一次之后「谁要的」就丢了，链条在中间断掉。
    #[test]
    fn a_candidate_carries_its_unit_back_into_the_result() {
        let candidate = ChangeCandidate {
            artifact_id: "change-1".into(),
            kind: "code_change".into(),
            description: "d".into(),
            content: "x".into(),
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
            unit_of_work: Some("goal-9".into()),
            recorded_status: "compile_checked".into(),
            status: "candidate".into(),
            decision_reason: None,
            event_id: String::new(),
        };
        let result = result_from_candidate(&candidate);
        assert_eq!(result.unit_of_work.as_deref(), Some("goal-9"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_production::production_text;

    use crate::checkout::repo_root;

    /// Ten numbered lines, so a hunk's context window and the line it edits
    /// are different lines and can be moved independently.
    const TEN_LINES: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten\n";

    /// [`one_change_wall_secs`] 加的是哪几段活、谁乘的是哪几趟命令，都是数着
    /// 源码里的调用点写下来的。加一条 gated 命令、
    /// 或让 `run_cargo_fmt` 多跑一趟，界就少算一段——而界少了的症状是停摆告警
    /// 在健康的轮上响，所以调用点数必须钉住。这里数的都是**生产**调用点：测试
    /// 模块里那几处调用带着 `root.path()` 这种实参，与下面这些模式不匹配。
    #[test]
    fn the_one_change_wall_counts_every_call_site_it_names() {
        const PIPELINE: &str = include_str!("change_pipeline.rs");
        const DEPLOYER: &str = include_str!("evolution_deployer.rs");
        // 只看产出那一段：这个测试自己的源码里也写着下面这些模式串，整份数会把
        // 测试自己数进去。边界由共享算法算，不按「第一处 `#[cfg(test)]`」切。
        let pipeline = production_text(PIPELINE);
        let deployer = production_text(DEPLOYER);

        // 每条 gated 命令**函数**里恰好一次 acquire：测试、clippy 判一趟、clippy
        // 读基线一趟三条在流水线里，发布构建一条在部署器里。
        let acquire_sites = pipeline.matches("build_gate::acquire(").count()
            + deployer.matches("build_gate::acquire(").count();
        assert_eq!(acquire_sites, 4, "gated 命令的函数个数变了");

        // 测试那一类的：clippy 判一趟、读基线一趟，套件与读基线失败集合各一次。
        let test_runs = pipeline.matches("self.run_test_command(").count();
        assert_eq!(
            pipeline.matches("self.run_cargo_clippy(").count(),
            2,
            "run_cargo_clippy 的调用点数变了：判一趟、红了之后读基线一趟"
        );
        assert_eq!(
            test_runs as u64 + 2,
            TEST_RUNS_PER_CHANGE,
            "测试那一类的命令 = clippy 两条 + run_test_command 那几条"
        );

        // 排队次数 = acquire 点 + run_test_command 多走的那一次。
        assert_eq!(
            acquire_sites as u64 + (test_runs as u64 - 1),
            TEST_RUNS_PER_CHANGE + BUILD_RUNS_PER_CHANGE,
            "构建槽排队次数与它该覆盖的命令条数对不上了"
        );

        // 格式化那一段：run_cargo_fmt 里几趟命令，加外面那两趟（基线检查、
        // 定工具链的刷新）。
        assert_eq!(
            FMT_RUNS_PER_CHANGE as usize,
            pipeline.matches("self.run_cargo_fmt(").count(),
            "run_cargo_fmt 的调用点数变了"
        );
        assert_eq!(
            pipeline.matches(".run_cargo_fmt_cmd(").count() as u64,
            FMT_CMDS_OUTSIDE_RUN_FMT + FMT_CMDS_PER_RUN_FMT,
            "格式化命令的调用点数变了：run_cargo_fmt 里那几处加外面那两趟"
        );

        // 每一条命令各占一个实测窗口；闸门那一段只加排队等待。段里几条命令，
        // 就要乘几个窗口——少乘一段的症状是停摆告警在健康的轮上响。
        let commands = TEST_RUNS_PER_CHANGE
            + BUILD_RUNS_PER_CHANGE
            + REPO_GATE_RUNS_PER_CHANGE
            + FMT_COMMANDS_PER_CHANGE
            + WEB_ADMISSION_RUNS_PER_CHANGE
            + TOOLCHAIN_RUNS_PER_CHANGE;
        assert_eq!(
            one_change_wall_secs(0),
            commands * progress_window_secs(),
            "闸门不排队时，界就是每条命令一个窗口"
        );
        assert_eq!(
            one_change_wall_secs(1),
            (TEST_RUNS_PER_CHANGE + BUILD_RUNS_PER_CHANGE) + commands * progress_window_secs(),
            "每条 gated 命令一份排队等待，再加每条命令一个窗口"
        );
    }

    /// 上面那条数的是「一次变更里有几条 gated 命令」，而它读的是**两份
    /// `include_str!`**。这个形状的失败不响：别处新增一处 `build_gate::acquire(`，
    /// 上面那个 4 一位都不会动——它数的是两份文件，不是这棵 crate。
    ///
    /// 所以这里从 `src/` 现数一遍，把「谁在拿构建槽」钉成一份从树里读出来的名单。
    /// 名单一变，改的人就得当场回答问题：这一处属于一次变更（上面的计数跟着动），
    /// 还是不属于（在这里写清它读的是什么）。两种都是回答，悄悄多出来不是。
    #[test]
    fn every_source_file_that_takes_the_build_slot_is_known_to_the_count_above() {
        fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    rust_files(&path, out);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    out.push(path);
                }
            }
        }

        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        let mut holders: Vec<String> = files
            .iter()
            .filter(|path| {
                std::fs::read_to_string(path)
                    .map(|text| production_text(&text).contains("build_gate::acquire("))
                    .unwrap_or(false)
            })
            .map(|path| {
                path.strip_prefix(&src)
                    .unwrap_or(path)
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        holders.sort();

        // `baseline_port` 那一处排的是基线，不在「一次变更」的时间界里——所以上面
        // 那个 3 不该把它加上；但它一样在拿构建槽，漏读它就等于对「槽在谁手上」
        // 少算一份，而槽被谁长久持着正是代价最贵的那件事。
        assert_eq!(
            holders,
            vec![
                "baseline_port.rs".to_string(),
                "change_pipeline.rs".to_string(),
                "evolution_deployer.rs".to_string()
            ],
            "拿构建槽的源文件变了：上面那条计数只读了两份文件，新的一处它看不见"
        );
    }

    /// The seeded source of the formatting fixtures: line 2 is the line the two
    /// tests change, so they differ in nothing else.
    const FORMATTED_PROBE_SOURCE: &str = "pub fn answer() -> i32 {\n    41\n}\n";

    /// The same file with the unformatted change applied and conformed: what the
    /// commitment carries when the gate rewrites `41+1` into the formatter's
    /// spelling.
    const CONFORMED_PROBE_SOURCE: &str = "pub fn answer() -> i32 {\n    41 + 1\n}\n";

    /// A crate whose only test sleeps, so a run against it is slow for a reason
    /// the budget can measure rather than one that depends on how warm this
    /// machine's build cache happens to be.
    fn write_sleeping_crate(root: &std::path::Path, sleep_secs: u64) {
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"budget-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("src/lib.rs"),
            format!(
                "#[cfg(test)]\nmod tests {{\n    #[test]\n    fn slow() {{\n        \
                 std::thread::sleep(std::time::Duration::from_secs({sleep_secs}));\n    }}\n}}\n"
            ),
        )
        .unwrap();
    }

    /// The `kind = "test"` reading the scrape would carry.
    async fn test_kind_reading(
        budget: &crate::verification_budget::VerificationBudget,
        metric: &str,
    ) -> Option<f64> {
        use cog_core::observability::Observable;
        budget
            .collect_metrics("")
            .await
            .unwrap()
            .into_iter()
            .find(|m| {
                m.name == metric
                    && m.labels
                        .get(crate::verification_budget::KIND_LABEL)
                        .map(String::as_str)
                        == Some(crate::verification_budget::KIND_TEST)
            })
            .map(|m| m.value)
    }

    /// A verification run that outlives its budget is waited on, not killed, and
    /// the reading afterwards is a duration rather than a stop.
    ///
    /// 这条替换掉的是「到点就杀」：预算曾经是这把刀，而它砍掉的是一次**还在跑**的
    /// `cargo test`——宿主已经为它付过整段编译，砍掉只让下一轮再付一次。预算现在只是
    /// 一份期望：过了它说一句、继续等；一条**不再动**的命令由实测窗口判停
    /// （`run_child_watched` 那条律），与这里申报的数无关。
    ///
    /// 睡三秒而不是三十秒：这条用例量的是「过没过墙」，不是「等了多久」，而判据在
    /// 过墙之后一点都没变——同样的判定，用最短的那次跑出来就够了。
    #[tokio::test]
    async fn a_run_that_outlives_its_budget_is_waited_on_not_killed() {
        let root = tempfile::tempdir().unwrap();
        write_sleeping_crate(root.path(), 3);
        let budget = Arc::new(crate::verification_budget::VerificationBudget::new());
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_verification_budget(budget.clone());

        let (ok, output) = pipeline
            .run_test_command(root.path(), None)
            .await
            .expect("a run that outlives its declared budget is waited on");

        assert!(ok, "the suite passed, so the reading is a pass: {output}");
        assert_eq!(
            test_kind_reading(&budget, crate::verification_budget::STOPPED_TOTAL_METRIC).await,
            Some(0.0),
            "nothing was stopped, and the counter is the place that says so"
        );
        let lasted =
            test_kind_reading(&budget, crate::verification_budget::LAST_RUN_SECONDS_METRIC)
                .await
                .expect("a run that finished has a duration of its own to report");
        assert!(
            lasted >= 3.0,
            "the duration has to cover the work that was waited on, got {lasted}s"
        );
    }

    /// 一笔改动给一个「每份部署文档都写着的键」抬默认值，效果落在没人读的载体
    /// 上：文档反序列化进类型，缺键才落回 `Default`，所以这个值在任何部署里都
    /// 读不到。判据要两侧同时成立才出口，这里两侧都造出来。
    #[tokio::test]
    async fn a_change_that_only_moves_an_overridden_default_has_no_effect() {
        let root = tempfile::tempdir().unwrap();
        let workdir = root.path();
        let config = workdir.join("crates/cog-core/src/config.rs");
        std::fs::create_dir_all(config.parent().unwrap()).unwrap();
        let document = serde_json::json!({
            "metrics": { "sample_max_rows": 200000, "log_at_floor": false },
        });
        let documents = [workdir.join("config/cogneva.json")];
        for path in &documents {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, serde_json::to_string_pretty(&document).unwrap()).unwrap();
        }
        let source = "\
pub struct MetricsConfig {
    pub sample_max_rows: usize,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            sample_max_rows: 200_000,
        }
    }
}
";
        std::fs::write(&config, source).unwrap();
        for args in [
            vec!["init", "-q"],
            vec!["add", "-A"],
            vec![
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        ] {
            let out = std::process::Command::new("git")
                .args(&args)
                .current_dir(workdir)
                .output()
                .expect("git");
            assert!(out.status.success(), "git {args:?} failed");
        }
        let pipeline = crate::change_pipeline::test_pipeline(workdir, workdir, false);

        // 落地闸要拒的那一笔：只把那个被文档钉死的默认值抬上去。
        std::fs::write(&config, source.replace("200_000", "500_000")).unwrap();
        let reason = pipeline
            .unreachable_default_reason(workdir, "")
            .await
            .expect("这个默认值没有读者，这笔变更没有任何效果");
        assert!(
            reason.contains("sample_max_rows"),
            "拒因要点名读不到的键：{reason}"
        );
        assert!(
            reason.contains("config/cogneva.json"),
            "拒因要点名它据以判定的文档：{reason}"
        );

        // 同一棵树，改的是 impl 之外的一行 ⇒ 有别的效果，不出口。
        std::fs::write(
            &config,
            source.replace("pub sample_max_rows: usize,", "pub sample_max_rows: u32,"),
        )
        .unwrap();
        assert!(
            pipeline
                .unreachable_default_reason(workdir, "")
                .await
                .is_none(),
            "字段类型改了就不是「全部改动都是默认值里的字面量」"
        );
    }

    /// A run that finishes inside its budget is not counted as a kill, and its
    /// duration reaches the scrape — the reading that says the budget is close
    /// to binding before anything has been retired for it.
    #[tokio::test]
    async fn a_run_that_fits_its_budget_reports_its_duration() {
        // 这一趟量的是预算读数，不是判停：睡一秒的 crate 在构建那一秒里既不输出
        // 也不涨 CPU，若界取的是这个测试进程里别人量到的极值（可能是几百毫秒），
        // 它会被判成停住，而判据本身完全没错。所以界在这里种宽，让这一秒的沉默
        // 落在界内，测到的就只剩预算这一件事。
        let _serial = cog_core::progress::async_test_lock().await;
        cog_core::progress::reset_for_tests();
        cog_core::progress::seed_gaps_for_tests(
            std::time::Duration::from_secs(60),
            cog_core::progress::SAMPLE_FLOOR,
        );

        let root = tempfile::tempdir().unwrap();
        write_sleeping_crate(root.path(), 1);
        let budget = Arc::new(crate::verification_budget::VerificationBudget::new());
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_verification_budget(budget.clone());

        // 先收下结果再清种子：`.expect` 直接写在 await 上，红的时候种子留在这个
        // 进程里，后面每个用例都拿着一条 60 秒的界。
        let result = pipeline.run_test_command(root.path(), None).await;
        cog_core::progress::reset_for_tests();
        let (passed, output) = result.expect("a run inside its budget must be waited on");

        assert!(
            passed,
            "the sleeping crate passes once it finishes: {output}"
        );
        assert_eq!(
            test_kind_reading(&budget, crate::verification_budget::STOPPED_TOTAL_METRIC).await,
            Some(0.0)
        );
        let elapsed =
            test_kind_reading(&budget, crate::verification_budget::LAST_RUN_SECONDS_METRIC)
                .await
                .expect("a finished run has a duration to report");
        assert!(elapsed >= 1.0, "the run slept a second: {elapsed}");
    }

    /// The command that judges a change is the deployment's, not this crate's:
    /// a project that is not a Rust workspace is judged by its own suite, and
    /// the verdict follows the configured command rather than the default.
    #[tokio::test]
    async fn the_configured_test_command_decides_the_verdict() {
        let root = tempfile::tempdir().unwrap();

        let failing = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_test_command(vec!["false".into()]);
        let (passed, _) = failing
            .run_test_command(root.path(), None)
            .await
            .expect("`false` runs");
        assert!(!passed, "the configured command decides the verdict");

        let passing = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_test_command(vec!["true".into()]);
        let (passed, _) = passing
            .run_test_command(root.path(), None)
            .await
            .expect("`true` runs");
        assert!(passed);
        assert_eq!(passing.test_command_line(), "true");
    }

    /// A command that cannot be started is recorded with the command in it, so
    /// a deployment running something other than the default can be told from
    /// one that never left it — the reading this config item exists to produce.
    #[tokio::test]
    async fn a_test_command_that_cannot_start_names_itself() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_test_command(vec!["cogneva-no-such-test-command".into()]);

        let err = pipeline
            .run_test_command(root.path(), None)
            .await
            .expect_err("a command that does not exist cannot return a verdict");
        assert!(
            err.to_string().contains("cogneva-no-such-test-command"),
            "the failure has to name the command that was configured: {err}"
        );
    }

    /// An empty command is a deployment that has not said how a change is
    /// judged. Reading it as "nothing failed" would accept every change on a
    /// config typo, which is the one reading a missing criterion must not have.
    #[tokio::test]
    async fn an_empty_test_command_is_refused_rather_than_read_as_a_pass() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_test_command(Vec::new());

        let err = pipeline
            .run_test_command(root.path(), None)
            .await
            .expect_err("an empty command judges nothing and must not pass a change");
        assert!(err.to_string().contains("test_command is empty"), "{err}");
    }

    /// A declared formatter is asked the one question a check answers and no
    /// more: is this tree what the formatter produces. It is never asked to
    /// rewrite — a declared command is not assumed to be able to — so a tree it
    /// does not produce is refused rather than conformed, and the change's
    /// record says which reading it got.
    #[tokio::test]
    async fn a_declared_formatter_is_asked_and_never_rewrites() {
        let root = tempfile::tempdir().unwrap();
        let declaring = |argv: Vec<String>| {
            crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
                .with_fmt_check_command(Some(argv))
        };

        match declaring(vec!["true".into()])
            .judge_format(root.path())
            .await
            .unwrap()
        {
            FormatVerdict::Conformed { rewritten, note } => {
                assert!(!rewritten, "a declared formatter is a check, not a rewrite");
                assert!(note.contains("true"), "the note names the judge: {note}");
            }
            other => panic!("expected a conformed verdict, got {other:?}"),
        }

        match declaring(vec!["false".into()])
            .judge_format(root.path())
            .await
            .unwrap()
        {
            FormatVerdict::Differs(evidence) => assert!(
                evidence.contains("not asked to rewrite"),
                "the refusal has to say the declared formatter was not asked to rewrite: {evidence}"
            ),
            other => panic!("expected a differing verdict, got {other:?}"),
        }

        // Declaring none is not the same as declaring the built-in one: the
        // stage does not run, and the change's own record carries that fact.
        match declaring(Vec::new())
            .judge_format(root.path())
            .await
            .unwrap()
        {
            FormatVerdict::Conformed { rewritten, note } => {
                assert!(!rewritten);
                assert!(note.contains("no formatter"), "{note}");
            }
            other => panic!("expected a conformed verdict, got {other:?}"),
        }
    }

    /// A declared linter is judged by its exit status, and a refusal it cannot
    /// attribute is not read as a clean tree. The built-in linter is left out of
    /// that reading: its non-zero exit on a tree it cannot parse is a
    /// compilation error for the suite, not a lint refusal.
    #[tokio::test]
    async fn a_declared_linter_decides_and_an_unreadable_refusal_is_not_clean() {
        let root = tempfile::tempdir().unwrap();
        let declaring = |argv: Vec<String>| {
            crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
                .with_lint_command(Some(argv))
        };

        match declaring(vec!["true".into()])
            .judge_lint(root.path(), "c", None)
            .await
            .unwrap()
        {
            LintVerdict::Clean(note) => {
                assert!(note.contains("true"), "the note names the judge: {note}")
            }
            other => panic!("expected a clean verdict, got {other:?}"),
        }

        // `false` speaks nothing, so nothing here can show its refusal is not
        // the change's doing.
        match declaring(vec!["false".into()])
            .judge_lint(root.path(), "c", None)
            .await
            .unwrap()
        {
            LintVerdict::Unattributable(evidence) => assert!(
                evidence.contains("diagnostic interchange"),
                "the refusal has to name why it cannot be attributed: {evidence}"
            ),
            other => panic!("expected an unattributable verdict, got {other:?}"),
        }

        assert!(matches!(
            declaring(Vec::new())
                .judge_lint(root.path(), "c", None)
                .await
                .unwrap(),
            LintVerdict::NotDeclared
        ));
    }

    /// A built-in linter that never read the tree is not a tree that lints
    /// clean. The fixture is a manifest cargo refuses before it compiles
    /// anything, so the run exits non-zero with nothing in the compiler's
    /// diagnostic interchange -- the same shape a host without `clippy`
    /// produces, where the empty set of findings is the absence of a
    /// judgement rather than a verdict about the code.
    #[tokio::test]
    async fn a_builtin_linter_that_exits_non_zero_without_a_diagnostic_is_unmeasured() {
        let root = tempfile::tempdir().unwrap();
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n\n[package]\n",
        )
        .await
        .unwrap();

        let verdict = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .judge_lint(root.path(), "c", None)
            .await
            .unwrap();
        match verdict {
            LintVerdict::Unmeasured(evidence) => assert!(
                evidence.contains("diagnostic interchange"),
                "the note has to name what was missing rather than report a count: {evidence}"
            ),
            other => panic!("a linter that never read the tree is not a clean tree, got {other:?}"),
        }
    }

    /// A diff that introduces one brand-new file, the shape the generator
    /// produces when it answers a request about an existing file by writing a
    /// different one.
    fn creates(path: &str) -> String {
        format!(
            "diff --git a/{path} b/{path}\n\
             new file mode 100644\n\
             --- /dev/null\n\
             +++ b/{path}\n\
             @@ -0,0 +1 @@\n\
             +fn generated() {{}}\n"
        )
    }

    /// A diff that rewrites an existing file in place.
    fn rewrites(path: &str) -> String {
        format!(
            "diff --git a/{path} b/{path}\n\
             --- a/{path}\n\
             +++ b/{path}\n\
             @@ -1 +1 @@\n\
             -old\n\
             +new\n"
        )
    }

    /// The same body as [`rewrites`], with a hunk header that promises two
    /// lines on each side and delivers one. `git apply` refuses it while it is
    /// still reading the artifact — before it compares a single line to the
    /// tree — which is what makes it a defect of the diff rather than of its
    /// context.
    fn header_undercounts(path: &str) -> String {
        format!(
            "diff --git a/{path} b/{path}\n\
             --- a/{path}\n\
             +++ b/{path}\n\
             @@ -1,2 +1,2 @@\n\
             -old\n\
             +new\n"
        )
    }

    fn targets_of(diff: &str) -> Vec<cog_core::DiffTarget> {
        ChangePipeline::parse_diff(diff).expect("test diff must parse")
    }

    /// The shape G3 is: a goal about a file that is right there, answered by a
    /// creation somewhere else. Every gate downstream of the diff passes it —
    /// the diff is well formed, the new file compiles — so this is the only
    /// place the two can be compared.
    #[test]
    fn a_goal_about_a_file_the_change_never_touches_is_refused() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("README.md"), "# project\n").unwrap();
        let targets = targets_of(&creates("crates/cogneva/src/windows_quickstart.rs"));

        let reason = ChangePipeline::intent_alignment_reason(
            "建议在 README.md 中补充 Windows 快速开始",
            &targets,
            root.path(),
        )
        .expect("a creation elsewhere must not answer a goal about README.md");

        assert!(reason.contains("README.md"), "{reason}");
        assert!(reason.contains("windows_quickstart.rs"), "{reason}");
    }

    /// The same goal written the way a person writes it in prose: the file
    /// named without its extension. Only the checkout can say `README` means
    /// `README.md`, so it is asked.
    #[test]
    fn a_bare_name_the_checkout_confirms_still_anchors_the_goal() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("README.md"), "# project\n").unwrap();
        let targets = targets_of(&creates("crates/cogneva/src/windows_quickstart.rs"));

        assert!(
            ChangePipeline::intent_alignment_reason(
                "改 README 里的快速开始",
                &targets,
                root.path()
            )
            .is_some(),
            "`README` beside a real README.md names that file"
        );
    }

    #[test]
    fn a_goal_the_change_actually_carries_out_is_allowed() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("README.md"), "# project\n").unwrap();

        assert!(
            ChangePipeline::intent_alignment_reason(
                "补充 README.md 的 Windows 快速开始",
                &targets_of(&rewrites("README.md")),
                root.path(),
            )
            .is_none(),
            "rewriting the file the goal named is the answer to the goal"
        );
    }

    /// Naming a directory covers what is put inside it, so a goal about a
    /// module is satisfied by creating a file in that module rather than by
    /// creating the directory itself.
    #[test]
    fn a_creation_inside_a_named_directory_is_allowed() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("crates/cog-core/src")).unwrap();
        std::fs::write(root.path().join("crates/cog-core/src/lib.rs"), "//\n").unwrap();

        assert!(ChangePipeline::intent_alignment_reason(
            "add a helper to crates/cog-core/src",
            &targets_of(&creates("crates/cog-core/src/helper.rs")),
            root.path(),
        )
        .is_none());
    }

    /// A goal naming a file that does not exist yet is a request to create it,
    /// and a creation is exactly the right answer — the `/dev/null` side of the
    /// diff is where that is written down.
    #[test]
    fn creating_the_file_the_goal_names_is_the_answer() {
        let root = tempfile::tempdir().unwrap();
        assert!(!root.path().join("CHANGELOG.md").exists());

        assert!(ChangePipeline::intent_alignment_reason(
            "add a CHANGELOG.md",
            &targets_of(&creates("CHANGELOG.md")),
            root.path(),
        )
        .is_none());
    }

    /// A goal that names nothing the checkout can confirm says nothing about
    /// which file was meant, and a name that resolves to nothing cannot be
    /// contradicted by an artifact.
    #[test]
    fn a_goal_without_a_confirmable_name_is_not_judged() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("README.md"), "# project\n").unwrap();

        assert!(ChangePipeline::intent_alignment_reason(
            "make the frontend module faster",
            &targets_of(&creates("crates/cogneva/src/windows_quickstart.rs")),
            root.path(),
        )
        .is_none());
        assert!(
            ChangePipeline::intent_alignment_reason(
                "补充 docs/NOTES.md 的内容",
                &targets_of(&creates("crates/cogneva/src/windows_quickstart.rs")),
                root.path(),
            )
            .is_none(),
            "a named path that does not exist is not a claim this can check"
        );
    }

    /// A goal often names context as well as the target. A change that rewrites
    /// a real file did the work it was asked to do somewhere, and "you also
    /// mentioned another file" is not evidence that this was the wrong one.
    #[test]
    fn a_change_that_rewrites_a_real_file_is_left_alone() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("crates/x/src")).unwrap();
        std::fs::write(root.path().join("README.md"), "# project\n").unwrap();
        std::fs::write(root.path().join("crates/x/src/lib.rs"), "//\n").unwrap();

        assert!(ChangePipeline::intent_alignment_reason(
            "see README.md, fix the parser in crates/x/src/lib.rs",
            &targets_of(&rewrites("crates/x/src/lib.rs")),
            root.path(),
        )
        .is_none());
    }

    /// The verdict has to be reachable from the flow that applies changes, not
    /// only from the function: a rejected change must land as a judgement about
    /// the change, never as an environment error the caller would retry.
    #[tokio::test]
    async fn the_apply_flow_refuses_a_change_that_misses_its_goal() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("README.md"), "# project\n").unwrap();
        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "change-GOAL".into(),
            description: "补充 README.md 的 Windows 快速开始".into(),
            content: creates("crates/cogneva/src/windows_quickstart.rs"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::IntentMismatch)
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
        assert!(
            result.test_output.contains("README.md"),
            "{}",
            result.test_output
        );
    }

    #[test]
    fn parse_diff_extracts_files_from_unified_diff() {
        let change = r#"diff --git a/crates/foo/src/bar.rs b/crates/foo/src/bar.rs
index 1234567..abcdefg 100644
--- a/crates/foo/src/bar.rs
+++ b/crates/foo/src/bar.rs
@@ -1,3 +1,4 @@
 fn old() {}
+fn new() {}
"#;
        let targets = ChangePipeline::parse_diff(change).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].path, "crates/foo/src/bar.rs");
        assert_eq!(targets[0].kind, cog_core::DiffTargetKind::Modify);
    }

    #[test]
    fn parse_diff_handles_new_file() {
        let change = r#"diff --git a/crates/foo/src/new.rs b/crates/foo/src/new.rs
new file mode 100644
index 0000000..1234567
--- /dev/null
+++ b/crates/foo/src/new.rs
@@ -0,0 +1 @@
+fn new() {}
"#;
        let targets = ChangePipeline::parse_diff(change).unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].path, "crates/foo/src/new.rs");
        assert_eq!(targets[0].kind, cog_core::DiffTargetKind::Create);
    }

    #[test]
    fn a_created_file_may_be_absent_and_still_be_valid() {
        // A patch that creates a file names a path that does not exist yet.
        // Requiring the file to be there rejects exactly the change the patch
        // is; requiring nothing lets an invented path through to a gate whose
        // verdict is a line number. The diff's own `/dev/null` side is what
        // separates the two.
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("crates/foo/src")).unwrap();
        let change = "diff --git a/crates/foo/src/new.rs b/crates/foo/src/new.rs\n\
                      new file mode 100644\n\
                      --- /dev/null\n\
                      +++ b/crates/foo/src/new.rs\n\
                      @@ -0,0 +1 @@\n\
                      +fn new() {}\n";
        let targets = ChangePipeline::parse_diff(change).unwrap();
        assert!(!root.path().join("crates/foo/src/new.rs").exists());
        ChangePipeline::validate_change_files(&targets, root.path())
            .expect("a declared creation must validate");
    }

    #[test]
    fn a_rewrite_of_a_missing_file_is_still_rejected() {
        let root = tempfile::tempdir().unwrap();
        let change = "diff --git a/crates/foo/src/ghost.rs b/crates/foo/src/ghost.rs\n\
                      --- a/crates/foo/src/ghost.rs\n\
                      +++ b/crates/foo/src/ghost.rs\n\
                      @@ -1 +1 @@\n\
                      -old\n\
                      +new\n";
        let targets = ChangePipeline::parse_diff(change).unwrap();
        assert!(ChangePipeline::validate_change_files(&targets, root.path()).is_err());
    }

    #[test]
    fn a_created_file_may_not_escape_through_dot_dot_or_a_symlink() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("crates")).unwrap();

        let escaping = "diff --git a/crates/../../etc/passwd b/crates/../../etc/passwd\n\
                        new file mode 100644\n\
                        --- /dev/null\n\
                        +++ b/crates/../../etc/passwd\n\
                        @@ -0,0 +1 @@\n\
                        +root\n";
        let targets = ChangePipeline::parse_diff(escaping).unwrap();
        assert!(
            ChangePipeline::validate_change_files(&targets, root.path()).is_err(),
            "a creation that walks out of the root must be rejected"
        );

        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("crates/link")).unwrap();
        let through_link = "diff --git a/crates/link/passwd b/crates/link/passwd\n\
                            new file mode 100644\n\
                            --- /dev/null\n\
                            +++ b/crates/link/passwd\n\
                            @@ -0,0 +1 @@\n\
                            +root\n";
        let targets = ChangePipeline::parse_diff(through_link).unwrap();
        assert!(
            ChangePipeline::validate_change_files(&targets, root.path()).is_err(),
            "a creation whose ancestor links out of the root must be rejected"
        );
    }

    #[test]
    fn a_created_protected_file_is_still_rejected() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("crates/foo")).unwrap();
        let change = "diff --git a/crates/foo/Cargo.toml b/crates/foo/Cargo.toml\n\
                      new file mode 100644\n\
                      --- /dev/null\n\
                      +++ b/crates/foo/Cargo.toml\n\
                      @@ -0,0 +1,2 @@\n\
                      +[package]\n\
                      +name = \"foo\"\n";
        let targets = ChangePipeline::parse_diff(change).unwrap();
        assert!(ChangePipeline::validate_change_files(&targets, root.path()).is_err());
    }

    #[tokio::test]
    async fn git_apply_and_check_apply_change_to_working_tree() {
        use tokio::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();

        // Init git repo and commit a file.
        Command::new("git")
            .args(["init"])
            .current_dir(root)
            .output()
            .await
            .expect("git init failed");
        Command::new("git")
            .args(["config", "user.email", "test@test.com"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        Command::new("git")
            .args(["config", "user.name", "Test"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        let src_path = root.join("src").join("lib.rs");
        tokio::fs::create_dir_all(src_path.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&src_path, "fn old() {}\n").await.unwrap();

        Command::new("git")
            .args(["add", "."])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "initial"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        let change = r#"diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1 +1,2 @@
 fn old() {}
+fn new() {}
"#;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.to_path_buf(), root.join("changes"), true);
        pipeline.git_apply_check(root, change).await.unwrap();
        pipeline.git_apply(root, change).await.unwrap();

        let content = tokio::fs::read_to_string(&src_path).await.unwrap();
        assert!(content.contains("fn new()"));
    }

    /// A change that adds a file can be taken off and put back on.
    ///
    /// A change whose base moved while it waited still lands.
    ///
    /// A generated diff is aimed at the branch as it stood when the change was
    /// written, and it is applied later — after other landings have moved the
    /// lines around it. Plain `git apply` refuses the moment one context line
    /// no longer matches, which throws away a whole generation cycle for a
    /// reason that has nothing to do with the change being wrong. Measured on
    /// 2026-11-05: 67 of the 220 landing records held in the pod were retired
    /// this way, and after the promotion gate's path-family gap was closed it
    /// was the largest remaining class. The patch still merges against the
    /// blobs it was generated from, so it is applied as a three-way merge and
    /// the tree carries both edits.
    #[tokio::test]
    async fn a_change_whose_base_moved_still_lands_as_a_three_way_merge() {
        use tokio::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for args in [
            vec!["init"],
            vec!["config", "user.email", "test@test.com"],
            vec!["config", "user.name", "Test"],
        ] {
            Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .await
                .expect("git plumbing failed");
        }

        let src = root.join("src").join("lib.rs");
        tokio::fs::create_dir_all(src.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&src, TEN_LINES).await.unwrap();
        Command::new("git")
            .args(["add", "--", "src/lib.rs"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "base"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        // The change, captured the way the generator leaves it behind.
        tokio::fs::write(&src, TEN_LINES.replace("five", "five-changed"))
            .await
            .unwrap();
        let diff = Command::new("git")
            .args(["diff"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        let diff = String::from_utf8(diff.stdout).unwrap();
        assert!(
            diff.contains("\nindex "),
            "a generated diff carries the blobs it was written against, which is what the merge needs"
        );
        Command::new("git")
            .args(["checkout", "--", "src/lib.rs"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        // The branch moves under it: line three is a context line of the hunk.
        tokio::fs::write(&src, TEN_LINES.replace("three", "three-moved"))
            .await
            .unwrap();
        Command::new("git")
            .args(["add", "--", "src/lib.rs"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "advance"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        let pipeline =
            crate::change_pipeline::test_pipeline(root.to_path_buf(), root.join("changes"), true);
        assert_eq!(
            pipeline.git_apply_check(root, &diff).await.unwrap(),
            ApplyMode::ThreeWay,
            "a patch whose context moved is a merge, not a refusal"
        );
        pipeline.git_apply(root, &diff).await.unwrap();

        let content = tokio::fs::read_to_string(&src).await.unwrap();
        assert!(
            content.contains("three-moved"),
            "the branch's own edit has to survive the merge"
        );
        assert!(
            content.contains("five-changed"),
            "the change has to land on top of the moved branch"
        );
    }

    /// A merge that conflicts is still a refusal, and leaves no markers behind.
    ///
    /// `git apply --3way` reports a conflicted merge through the index and not
    /// through its exit status alone; more importantly, asking it to *check*
    /// answers zero for a patch it would leave conflicted. So the probe runs
    /// against a throwaway index: the real worktree is never written by a
    /// question, and a change that cannot merge is refused with the direct
    /// error rather than applied half-way.
    #[tokio::test]
    async fn a_change_that_conflicts_with_the_moved_base_is_refused_untouched() {
        use tokio::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for args in [
            vec!["init"],
            vec!["config", "user.email", "test@test.com"],
            vec!["config", "user.name", "Test"],
        ] {
            Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .await
                .expect("git plumbing failed");
        }

        let src = root.join("src").join("lib.rs");
        tokio::fs::create_dir_all(src.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(&src, TEN_LINES).await.unwrap();
        Command::new("git")
            .args(["add", "--", "src/lib.rs"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "base"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        tokio::fs::write(&src, TEN_LINES.replace("five", "five-changed"))
            .await
            .unwrap();
        let diff = Command::new("git")
            .args(["diff"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        let diff = String::from_utf8(diff.stdout).unwrap();
        Command::new("git")
            .args(["checkout", "--", "src/lib.rs"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        // The branch rewrites the same line the change rewrites.
        tokio::fs::write(&src, TEN_LINES.replace("five", "five-other"))
            .await
            .unwrap();
        Command::new("git")
            .args(["add", "--", "src/lib.rs"])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "advance"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        let pipeline =
            crate::change_pipeline::test_pipeline(root.to_path_buf(), root.join("changes"), true);
        assert!(
            pipeline.git_apply_check(root, &diff).await.is_err(),
            "a patch that conflicts with the moved branch must be refused"
        );
        let content = tokio::fs::read_to_string(&src).await.unwrap();
        assert!(
            !content.contains("<<<<<<<"),
            "the check must not leave conflict markers in the tree it was asked about"
        );
        assert!(
            content.contains("five-other"),
            "the probe must not write the tree"
        );
    }

    /// `git reset --hard` restores tracked files only, so the file the change
    /// created stays behind as untracked and the second apply of that same
    /// change fails on it ("already exists"). A change whose suite failed is
    /// exactly the one the pipeline takes back off to read the baseline, so
    /// without this a change that adds a file and fails would get no verdict at
    /// all: retried every cycle, never judged, never retired.
    #[tokio::test]
    async fn a_change_that_adds_a_file_can_be_applied_again_after_a_reset() {
        use tokio::process::Command;

        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for args in [
            vec!["init"],
            vec!["config", "user.email", "test@test.com"],
            vec!["config", "user.name", "Test"],
        ] {
            Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .await
                .unwrap();
        }
        tokio::fs::create_dir_all(root.join("src")).await.unwrap();
        tokio::fs::write(root.join("src/lib.rs"), "fn old() {}\n")
            .await
            .unwrap();
        for args in [vec!["add", "."], vec!["commit", "-m", "initial"]] {
            Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .await
                .unwrap();
        }

        let change = "diff --git a/src/added.rs b/src/added.rs\n\
                      new file mode 100644\n\
                      index 0000000..1111111\n\
                      --- /dev/null\n\
                      +++ b/src/added.rs\n\
                      @@ -0,0 +1,2 @@\n\
                      +fn added() {}\n\
                      +fn also() {}\n";

        let pipeline =
            crate::change_pipeline::test_pipeline(root.to_path_buf(), root.join("changes"), true);
        pipeline.git_apply(root, change).await.unwrap();
        pipeline.git_reset_hard(root, change).await.unwrap();
        assert!(
            !root.join("src/added.rs").exists(),
            "the file the change created must not outlive the reset"
        );
        pipeline
            .git_apply(root, change)
            .await
            .expect("the same change must apply a second time, or it can never be judged");
    }

    #[test]
    fn parse_diff_rejects_empty_change() {
        let change = "This is not a unified diff\nJust some text\n";
        assert!(ChangePipeline::parse_diff(change).is_err());
    }

    #[test]
    fn validate_change_files_rejects_escape() {
        let root = PathBuf::from("/tmp/should-not-exist-for-test");
        let targets = vec![cog_core::DiffTarget {
            path: "../etc/passwd".into(),
            kind: cog_core::DiffTargetKind::Modify,
        }];
        assert!(ChangePipeline::validate_change_files(&targets, &root).is_err());
    }

    /// git 集成测试脚手架：造 upstream bare + 沙盒 work（remote local→bare）。
    async fn git_ok(dir: &std::path::Path, args: &[&str]) {
        let out = tokio::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .await
            .expect("git spawn failed");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    async fn scaffold_upstream() -> (tempfile::TempDir, tempfile::TempDir) {
        let upstream = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        git_ok(upstream.path(), &["init", "--bare", "-b", "main"]).await;
        git_ok(work.path(), &["init", "-b", "main"]).await;
        git_ok(work.path(), &["config", "user.email", "t@t.c"]).await;
        git_ok(work.path(), &["config", "user.name", "T"]).await;
        tokio::fs::write(work.path().join("a.txt"), "a\n")
            .await
            .unwrap();
        git_ok(work.path(), &["add", "."]).await;
        git_ok(work.path(), &["commit", "-m", "c1"]).await;
        git_ok(
            work.path(),
            &["remote", "add", "local", &upstream.path().to_string_lossy()],
        )
        .await;
        git_ok(work.path(), &["push", "local", "main"]).await;
        (upstream, work)
    }

    /// 在 upstream 侧（经独立 clone）向 main 追加一个 commit，模拟宿主主线前进。
    async fn advance_upstream(upstream: &std::path::Path, name: &str) {
        let tmp = tempfile::tempdir().unwrap();
        git_ok(tmp.path(), &["clone", &upstream.to_string_lossy(), "clone"]).await;
        let clone = tmp.path().join("clone");
        git_ok(&clone, &["config", "user.email", "t@t.c"]).await;
        git_ok(&clone, &["config", "user.name", "T"]).await;
        tokio::fs::write(clone.join(name), format!("{name}\n"))
            .await
            .unwrap();
        git_ok(&clone, &["add", "."]).await;
        git_ok(&clone, &["commit", "-m", name]).await;
        git_ok(&clone, &["push", "origin", "main"]).await;
    }

    async fn head_of(dir: &std::path::Path) -> String {
        let out = tokio::process::Command::new("git")
            .args(["rev-parse", "HEAD"])
            .current_dir(dir)
            .output()
            .await
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    #[tokio::test]
    async fn sync_with_upstream_fast_forwards_clean_tree() {
        let (upstream, work) = scaffold_upstream().await;
        advance_upstream(upstream.path(), "b.txt").await;

        let pipeline =
            crate::change_pipeline::test_pipeline(work.path(), work.path().join("changes"), true);
        pipeline.sync_with_upstream().await.unwrap();

        assert!(work.path().join("b.txt").exists());
        let upstream_head = {
            let out = tokio::process::Command::new("git")
                .args(["--git-dir", &upstream.path().to_string_lossy()])
                .args(["rev-parse", "main"])
                .output()
                .await
                .unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert_eq!(head_of(work.path()).await, upstream_head);
    }

    #[tokio::test]
    async fn sync_with_upstream_skips_unpublished_local_commits() {
        let (upstream, work) = scaffold_upstream().await;
        // 沙盒本地产生一个未发布的 change commit。
        tokio::fs::write(work.path().join("change.txt"), "p\n")
            .await
            .unwrap();
        git_ok(work.path(), &["add", "."]).await;
        git_ok(work.path(), &["commit", "-m", "change"]).await;
        let before = head_of(work.path()).await;
        advance_upstream(upstream.path(), "b.txt").await;

        let pipeline =
            crate::change_pipeline::test_pipeline(work.path(), work.path().join("changes"), true);
        pipeline.sync_with_upstream().await.unwrap();

        // 未发布 commit 在途：不同步，HEAD 不变（soak/熔断窗口保护）。
        assert_eq!(head_of(work.path()).await, before);
        assert!(!work.path().join("b.txt").exists());
    }

    #[tokio::test]
    async fn sync_with_upstream_resets_after_change_published() {
        let (upstream, work) = scaffold_upstream().await;
        // 沙盒本地 change commit 并推送到 evolution-release（模拟晋级发布）。
        tokio::fs::write(work.path().join("change.txt"), "p\n")
            .await
            .unwrap();
        git_ok(work.path(), &["add", "."]).await;
        git_ok(work.path(), &["commit", "-m", "change"]).await;
        git_ok(work.path(), &["push", "local", "HEAD:evolution-release"]).await;
        advance_upstream(upstream.path(), "b.txt").await;

        let pipeline =
            crate::change_pipeline::test_pipeline(work.path(), work.path().join("changes"), true);
        pipeline.sync_with_upstream().await.unwrap();

        // 已发布的本地 commit 安全丢弃，树对齐最新主线。
        assert!(work.path().join("b.txt").exists());
        assert!(!work.path().join("change.txt").exists());
    }

    #[tokio::test]
    async fn apply_and_test_rejects_forbidden_files_at_gate() {
        let temp = tempfile::tempdir().unwrap();
        let pipeline =
            crate::change_pipeline::test_pipeline(temp.path(), temp.path().join("changes"), true)
                .with_promotion_policy(crate::PromotionGateConfig::default());

        let change = crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: "evil-1".into(),
            description: "touches Cargo.toml".into(),
            content: r#"diff --git a/Cargo.toml b/Cargo.toml
index 1111111..2222222 100644
--- a/Cargo.toml
+++ b/Cargo.toml
@@ -1 +1,2 @@
 [package]
+evil = "1.0"
"#
            .into(),
            status: crate::types::EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline.apply_and_test(&change).await.unwrap();
        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::PromotionGateRefused)
        );
        assert_eq!(result.new_status, crate::types::EvolutionStatus::Rejected);
        assert!(result.test_output.contains("Promotion gate rejected"));
    }

    /// principle: feedback_the_cost_of_a_refusal_is_decided_by_where_in_the_pipeline_it_fires
    ///
    /// 「必被拒的票浪费一格重槽」 only holds when the refusal fires after the whole
    /// gate set. A change whose diff no longer fits the base it was generated
    /// against is refused the instant the base alignment asks: the
    /// `git apply --check` probe runs on the workdir before any gate command is
    /// spawned and before the verification budget is asked for a slot, so what
    /// that refusal costs is the seconds the alignment took and never a slot a
    /// change that could have passed would have used.
    ///
    /// The reading is the deployment's own: the cause the pipeline records, the
    /// marker a gate command would have left had it been asked, and the budget's
    /// published series, which for a change that never reached the gates carries
    /// no elapsed run and a timeout count of zero.
    #[tokio::test]
    async fn a_change_refused_at_base_alignment_never_reaches_the_gates_or_a_slot() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("tree");
        tokio::fs::create_dir_all(&root).await.unwrap();
        git_ok(&root, &["init", "-b", "main"]).await;
        git_ok(&root, &["config", "user.email", "t@t.c"]).await;
        git_ok(&root, &["config", "user.name", "T"]).await;
        tokio::fs::write(root.join("a.txt"), "one\ntwo\nthree\n")
            .await
            .unwrap();
        git_ok(&root, &["add", "."]).await;
        git_ok(&root, &["commit", "-m", "base"]).await;

        // The change under test was generated against that base.
        tokio::fs::write(root.join("a.txt"), "one\ntwo-change\nthree\n")
            .await
            .unwrap();
        let out = tokio::process::Command::new("git")
            .args(["diff"])
            .current_dir(&root)
            .output()
            .await
            .unwrap();
        let content = String::from_utf8(out.stdout).unwrap();
        assert!(
            !content.is_empty(),
            "the change under test has to be a real diff"
        );
        git_ok(&root, &["checkout", "--", "a.txt"]).await;

        // The base moves while the change waits: the line it rewrites is
        // rewritten under it, so its diff no longer fits.
        tokio::fs::write(root.join("a.txt"), "one\ntwo-other\nthree\n")
            .await
            .unwrap();
        git_ok(&root, &["add", "."]).await;
        git_ok(&root, &["commit", "-m", "advance"]).await;

        // One marker shared by all three gate commands: if any of them is asked,
        // it leaves a trace, and a change refused before them leaves none.
        let marks = tempfile::tempdir().unwrap();
        let gate_marker = marks.path().join("gate-ran");
        let gate = vec![
            "sh".to_string(),
            "-c".to_string(),
            format!("touch {}", gate_marker.display()),
        ];
        let budget = std::sync::Arc::new(crate::verification_budget::VerificationBudget::new());
        let pipeline =
            crate::change_pipeline::test_pipeline(root.to_path_buf(), root.join("changes"), true)
                .with_fmt_check_command(Some(gate.clone()))
                .with_lint_command(Some(gate.clone()))
                .with_test_command(gate)
                .with_verification_budget(budget.clone());

        let change = crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: "collides-with-the-moved-base-1".into(),
            description: "align the base before asking for a slot".into(),
            content,
            status: crate::types::EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let started = std::time::Instant::now();
        let result = pipeline.apply_and_test(&change).await.unwrap();
        let elapsed = started.elapsed();

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::ContextDoesNotApply),
            "the moved base is what refused this change, and `ContextDoesNotApply` is the \
             cause that stage and only that stage records"
        );
        assert_eq!(
            result.new_status,
            crate::types::EvolutionStatus::ValidationFailed
        );
        assert!(
            !gate_marker.exists(),
            "no gate command may be asked for a change the base already refused"
        );

        use cog_core::observability::Observable;
        let readings = budget.collect_metrics("").await.unwrap();
        let cell = |name: &str| {
            readings
                .iter()
                .find(|m| {
                    m.name == name
                        && m.labels
                            .get(crate::verification_budget::KIND_LABEL)
                            .map(String::as_str)
                            == Some(crate::verification_budget::KIND_TEST)
                })
                .map(|m| m.value)
        };
        assert_eq!(
            cell(crate::verification_budget::STOPPED_TOTAL_METRIC),
            Some(0.0),
            "no run of this change was killed by the budget, because none was started"
        );
        assert_eq!(
            cell(crate::verification_budget::LAST_RUN_SECONDS_METRIC),
            None,
            "the published series carries no elapsed run: no slot was ever asked for"
        );
        assert!(
            elapsed < std::time::Duration::from_secs(60),
            "the refusal costs the alignment's seconds, not a gate stage's worth of work: {elapsed:?}"
        );
    }

    /// 变更必须落在传入的工作树里，兄弟工作树与构造时的固定目录都不受影响
    /// ——这是「按任务动态分配工作树」的核心隔离性质。
    #[tokio::test]
    async fn apply_lands_in_given_worktree_not_siblings() {
        let (upstream, _work) = scaffold_upstream().await;
        let tmp = tempfile::tempdir().unwrap();
        let mgr = crate::workspace::WorkspaceManager::new(
            upstream.path(),
            tmp.path().join("workspaces"),
            tmp.path().join("target"),
        );
        let mine = mgr
            .acquire_ephemeral("cycle", crate::workspace::BaseRef::Branch("main".into()))
            .await
            .unwrap();
        let sibling = mgr
            .acquire_ephemeral("cycle", crate::workspace::BaseRef::Branch("main".into()))
            .await
            .unwrap();

        // project_root 指到一个无关目录，确保走的是传入的 workdir 而不是构造值。
        let decoy = tmp.path().join("decoy");
        let pipeline = crate::change_pipeline::test_pipeline(&decoy, decoy.join("changes"), true);
        let diff = r#"diff --git a/a.txt b/a.txt
index 1111111..2222222 100644
--- a/a.txt
+++ b/a.txt
@@ -1 +1,2 @@
 a
+b
"#;
        pipeline.ensure_clean_workspace(&mine.path).await.unwrap();
        pipeline.git_apply_check(&mine.path, diff).await.unwrap();
        pipeline.git_apply(&mine.path, diff).await.unwrap();

        assert_eq!(
            tokio::fs::read_to_string(mine.path.join("a.txt"))
                .await
                .unwrap(),
            "a\nb\n"
        );
        assert_eq!(
            tokio::fs::read_to_string(sibling.path.join("a.txt"))
                .await
                .unwrap(),
            "a\n",
            "兄弟工作树必须保持基线"
        );
        assert!(!decoy.exists(), "构造时的固定目录不应被写入");
    }

    #[tokio::test]
    async fn apply_and_test_without_policy_keeps_legacy_behavior() {
        // 未配置晋级策略时入口校验不生效（旧行为零回归）：
        // Cargo.toml change 会走到 validate_change_files 的既有黑名单。
        let temp = tempfile::tempdir().unwrap();
        let pipeline =
            crate::change_pipeline::test_pipeline(temp.path(), temp.path().join("changes"), true);
        assert!(pipeline.promotion_policy.is_none());
    }

    /// 对变更本身的判定必须以 `Ok(test_passed = false)` 返回，不能是 `Err`。
    /// 调用方靠这个区分"变更不行"（要移出队列，重试无意义）和"环境不行"（要留着重
    /// 试）；判成 `Err` 会让一个语法就不合法的变更每次周期被重新提交一遍。
    #[tokio::test]
    async fn an_unparsable_change_is_a_verdict_not_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let pipeline =
            crate::change_pipeline::test_pipeline(temp.path(), temp.path().join("changes"), true);
        let change = crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: "garbage-1".into(),
            description: "not a diff at all".into(),
            content: "this is not a unified diff\n".into(),
            status: crate::types::EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test(&change)
            .await
            .expect("不可解析的变更是一个判定，不是管线错误");
        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::MalformedDiff)
        );
        assert_eq!(
            result.new_status,
            crate::types::EvolutionStatus::ValidationFailed
        );
    }

    /// Every refusal names the criterion it hit, and the criteria are not
    /// interchangeable: a path the change may not touch calls for telling the
    /// generator what it may write, a patch whose context is gone calls for
    /// looking at what it was given to read. Sharing a word between them would
    /// make both readings useless.
    #[tokio::test]
    async fn a_change_that_leaves_the_tree_is_refused_for_its_path() {
        let root = tempfile::tempdir().unwrap();
        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), true);
        let change = crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: "escaping-1".into(),
            description: "补一个模块".into(),
            content: creates("../outside.rs"),
            status: crate::types::EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::ForbiddenPath)
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
    }

    /// A patch whose context no longer fits the tree is refused for the tree,
    /// not for its syntax — the diff is well formed, it is the file it was
    /// written against that moved.
    #[tokio::test]
    async fn a_change_whose_context_is_gone_is_refused_for_the_tree() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(root.path().join("a.txt"), "now\n")
            .await
            .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "stale-1".into(),
            description: "调整这一行的取值".into(),
            // The diff expects the file to still say `old`.
            content: rewrites("a.txt"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::ContextDoesNotApply)
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
    }

    /// The other refusal git apply can hand back, and not the same one: a
    /// header that does not count its own body is refused while the artifact
    /// is still being read, so the tree was never the problem. The two are
    /// told apart by what git printed, and the cause travels as the
    /// requirement the next attempt is generated against — filing this as a
    /// context mismatch sends the generator to re-read a tree that was never
    /// wrong while the header it actually wrote goes unnamed.
    #[tokio::test]
    async fn a_change_whose_hunk_header_is_wrong_is_refused_for_its_form() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        // The tree says exactly what the hunk body says it says, so the only
        // thing this diff gets wrong is its own header.
        tokio::fs::write(root.path().join("a.txt"), "old\n")
            .await
            .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "corrupt-1".into(),
            description: "调整这一行的取值".into(),
            content: header_undercounts("a.txt"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::MalformedDiff)
        );
        assert!(
            result.test_output.contains("corrupt patch"),
            "the refusal was filed under this reading and has to keep it: {}",
            result.test_output
        );
    }

    /// The suite ran and the change broke it — the one refusal whose evidence
    /// is the failing run itself rather than a check that can be re-read from
    /// the artifact alone.
    #[tokio::test]
    async fn a_change_that_breaks_the_suite_is_refused_for_the_tests() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        // The seed matches what the test asserts, so this tree is green before
        // the change is applied. It has to be: the refusal this test is about
        // is "the change broke a test", and that is only answerable against a
        // tree that was passing it — a red seed would make the change's failure
        // indistinguishable from the tree's own.
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    42\n}\n\n#[test]\nfn answer_is_42() {\n    assert_eq!(answer(), 42);\n}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "breaking-1".into(),
            description: "修正这个取值的计算".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,3 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      -    42\n\
                      +    40\n\
                      \x20}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::TestsFailed)
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
        // Control for the control: the suite really ran and really failed. Any
        // nonzero exit lands in this cause — a build that never started
        // included — so the output has to name the test that broke.
        assert!(
            result.test_output.contains("answer_is_42"),
            "the failing test is not in the evidence: {}",
            result.test_output
        );
    }

    /// 一条变更让 CI 会跑的门变红时，它在落地之前就被退回去。
    ///
    /// 用真的壳脚本、真的工作流文件、真的 git 树：这里要成立的是「工作流点名的
    /// 那条门在这个工作目录里被跑起来、它的退出码进了判词」。给夹具喂一份门的
    /// 转录，只能证明读转录的那段代码认得自己写的东西。
    #[tokio::test]
    async fn a_change_that_breaks_a_gate_is_refused_for_it() {
        let root = tempfile::tempdir().unwrap();
        seed_a_probe_crate(&root).await;
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    42\n}\n\n#[test]\nfn answer_is_42() {\n    assert_eq!(answer(), 42);\n}\n",
        )
        .await
        .unwrap();
        // 门：`src/lib.rs` 里不许出现 `banana`。种子树是干净的，所以这条门在改动
        // 之前是过的——判的是「这条变更让它红了」，不是「这棵树本来就红」。
        tokio::fs::create_dir_all(root.path().join(".github/workflows"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join(".github/workflows/ci.yml"),
            "      - name: banana\n        run: bash deploy/scripts/check-no-banana.sh\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("deploy/scripts"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join("deploy/scripts/check-no-banana.sh"),
            "#!/bin/sh\ngrep -q banana src/lib.rs && { echo 'the tree carries a banana'; exit 1; }\nexit 0\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "banana-1".into(),
            description: "加一个取水果名的函数".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -6,3 +6,7 @@\n\
                      \x20fn answer_is_42() {\n\
                      \x20    assert_eq!(answer(), 42);\n\
                      \x20}\n\
                      +pub fn fruit() -> &'static str {\n\
                      +    \"banana\"\n\
                      +}\n\
                      +\n"
            .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");
        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::TestsFailed),
            "门红了而这条变更被放行了：{}",
            result.test_output
        );
        assert!(
            result.test_output.contains("check-no-banana.sh"),
            "证据里没有点出是哪条门红的：{}",
            result.test_output
        );
        assert!(
            result.test_output.contains("the tree carries a banana"),
            "证据里没有那条门自己说的那句话：{}",
            result.test_output
        );
    }

    /// 这棵树本来就红的门，不记在那条变更头上。
    ///
    /// 与套件那条基线同一个道理：主干红着的时候，若把已有的红算成每一条变更的
    /// 罪，连修它的那一条都过不去，链就停在那里。
    #[tokio::test]
    async fn a_gate_the_tree_already_fails_does_not_refuse_a_change() {
        let root = tempfile::tempdir().unwrap();
        seed_a_probe_crate(&root).await;
        // 种子里就带着 `banana`：这条门在改动之前已经是红的。
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn fruit() -> &'static str {\n    \"banana\"\n}\n\n#[test]\nfn fruit_is_a_word() {\n    assert_eq!(fruit(), \"banana\");\n}\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join(".github/workflows"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join(".github/workflows/ci.yml"),
            "      - name: banana\n        run: bash deploy/scripts/check-no-banana.sh\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("deploy/scripts"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join("deploy/scripts/check-no-banana.sh"),
            "#!/bin/sh\ngrep -q banana src/lib.rs && { echo 'the tree carries a banana'; exit 1; }\nexit 0\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "unrelated-1".into(),
            description: "加一行注释".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,4 @@\n\
                      +// 这一行与那条门无关。\n\
                      \x20pub fn fruit() -> &'static str {\n\
                      \x20    \"banana\"\n\
                      \x20}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");
        assert_eq!(
            result.verdict,
            ChangeVerdict::Passed,
            "这棵树本来就红的门被算到了这条变更头上：{}",
            result.test_output
        );
        assert!(
            result.test_output.contains("check-no-banana.sh"),
            "放行的那一份证据里也要说出哪条门本来就不成立：{}",
            result.test_output
        );
    }

    /// 一个最小的真 crate：够 suite 跑绿，也够门有一个工作目录。
    async fn seed_a_probe_crate(root: &tempfile::TempDir) {
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
    }

    /// A change that writes a line the linter reports on is refused for it, and
    /// the refusal names the line.
    ///
    /// The fixture is a real crate and the run is the real command. What has to
    /// hold here is that a run's machine-readable output joins to the lines this
    /// change wrote — the diagnostic names its file the way the workspace root
    /// spells it, and a reader that guessed a different root would attribute
    /// nothing and pass everything. A fixture that fed the reader a transcript
    /// would hold the reader and not the join.
    #[tokio::test]
    async fn a_change_that_writes_a_lint_is_refused_for_it() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    42\n}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        // An uncalled private function is `dead_code` promoted by `-D warnings`,
        // so the refusal has to name that diagnostic on the written line.
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "linting-1".into(),
            description: "给取值模块补一个辅助函数".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,4 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      \x20    42\n\
                      \x20}\n\
                      +fn probe(v: &Vec<u8>) -> usize { v.len() }\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::LintIntroduced)
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
        // The line the change wrote is the fourth of the file it wrote it into.
        assert!(
            result.test_output.contains("src/lib.rs:4"),
            "the refusal does not name the line: {}",
            result.test_output
        );
        assert!(
            result.test_output.contains("dead_code"),
            "the refusal does not name the lint: {}",
            result.test_output
        );
        // Refused before the suite ran: the refusal is the change's evidence,
        // and the test the fixture carries never appears in it.
        assert!(
            !result.test_output.contains("answer_is_42"),
            "the suite ran even though the lint refused the change: {}",
            result.test_output
        );
        // Tracked files only: the linter and the suite leave their own build
        // output behind (`target/`, `Cargo.lock`), and neither is the change.
        let status = tokio::process::Command::new("git")
            .args(["status", "--porcelain", "--untracked-files=no"])
            .current_dir(root.path())
            .output()
            .await
            .unwrap();
        assert!(
            String::from_utf8_lossy(&status.stdout).trim().is_empty(),
            "the refused change was left on the tree"
        );
    }

    /// A declared linter that refuses the tree without speaking the compiler's
    /// diagnostic interchange refuses the change, and the refusal says why.
    ///
    /// A finding can only be excused as the tree's own through that interchange:
    /// it is where a diagnostic's span is written down. A linter that refuses a
    /// tree without it has left nothing that separates the findings it reports
    /// from the ones the tree already carried, and reading its silence as "no
    /// findings" would be the reading a linter that never ran produces.
    #[tokio::test]
    async fn a_declared_linter_that_speaks_no_interchange_refuses_the_change() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    42\n}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        // `false` refuses every tree, and its refusal is plain text rather than
        // the interchange, so nothing here can show its findings are the tree's
        // rather than this change's.
        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false)
                .with_lint_command(Some(vec!["false".into()]));
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "opaque-lint-1".into(),
            description: "给取值模块补一个辅助函数".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,4 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      \x20    42\n\
                      \x20}\n\
                      +fn generated() {}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::LintRefused)
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
        assert!(
            result.test_output.contains("diagnostic interchange"),
            "the refusal has to say why the linter's word could not be taken: {}",
            result.test_output
        );
    }

    /// A tree that already carries a lint is not a reason to refuse a change
    /// that writes none.
    ///
    /// This is the half that makes the criterion about the change rather than
    /// about the tree, and it is the incident this gate exists for read the
    /// other way: judged on the whole-tree report, a change landing on a tree
    /// with one lint is refused for it — and on such a tree that is every
    /// change, the one that would clear it included.
    #[tokio::test]
    async fn a_tree_that_already_carries_a_lint_does_not_refuse_a_clean_change() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        // The seed carries `dead_code` and `clippy::ptr_arg` on its fourth line,
        // and this change never touches that line. It is written the way the
        // formatter spells it: a seed the formatter would rewrite would put its
        // own rewrite into the diff the lines are read from, and the reading
        // would be of two writers at once rather than of the change.
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    42\n}\n\
             fn unused_probe(v: &Vec<u8>) -> usize {\n    v.len()\n}\n\n\
             #[test]\nfn answer_is_42() {\n    assert_eq!(answer(), 42);\n}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "clean-1".into(),
            description: "给取值模块补一个辅助函数".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -11,1 +11,2 @@\n\
                      \x20}\n\
                      +pub fn doubled() -> i32 { answer() * 2 }\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(result.verdict, ChangeVerdict::Passed);
        // Control for the control: the linter did speak, and it did report the
        // tree's own lints — otherwise a green verdict here would be
        // indistinguishable from a criterion that never ran.
        assert!(
            result
                .test_output
                .contains("none of them on a line this change wrote"),
            "the lint criterion left no reading: {}",
            result.test_output
        );
        assert!(
            !result.test_output.contains("not evaluated"),
            "the lint criterion did not run at all: {}",
            result.test_output
        );
    }

    /// 改动删掉唯一调用者，`dead_code` 落在函数自己的那一行——那一行不是这次
    /// 改动写的，可这条告警确实是它带来的。
    ///
    /// 这是 2026-09-28 那条红的形状：上游 CI 的 clippy 报 `start_failure_is_stale
    /// is never used`，本地这一格按「落在改动写的那几行上的诊断」判，一条都不认得
    /// 它，于是变更通过、落地、十一分钟后被回滚。现在它问的是树本身：把改动摘掉
    /// 再跑同一条命令，这一次有、那一次没有的，就是这条变更带来的。
    #[tokio::test]
    async fn a_change_that_makes_the_tree_report_a_new_lint_is_refused_even_off_the_written_lines()
    {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        // `helper` 在种子里被调用，所以这棵树是干净的。改动只动第 2 行。
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    helper()\n}\n\
             fn helper() -> i32 {\n    42\n}\n\n\
             #[test]\nfn answer_is_42() {\n    assert_eq!(answer(), 42);\n}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "orphan-1".into(),
            description: "把取值函数的间接层去掉".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,3 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      -    helper()\n\
                      +    42\n\
                      \x20}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::LintIntroduced),
            "让 helper 变成死代码的是这条变更，哪怕告警落在它没动的那一行：{}",
            result.test_output
        );
        assert!(
            result.test_output.contains("helper"),
            "拒词要点名那条告警：{}",
            result.test_output
        );
    }

    /// A tree whose suite is red, judged by a script that prints the harness's
    /// own failure line, so the failure can be named rather than inferred.
    ///
    /// `seed` is what `verdict.txt` says before any change. The script is the
    /// deployment's configured test command, so the gate is exercised through
    /// the same path a real project's suite takes.
    async fn reproducing_tree(seed: &str) -> (tempfile::TempDir, ChangePipeline) {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        // Local verification scopes every change through `cargo metadata`; a
        // tree with no manifest yields no verdict before the reproduction gate
        // is reached. This probe judges the gate, not cargo, so it carries the
        // smallest manifest that lets the layout resolve.
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        tokio::fs::write(root.path().join("src/lib.rs"), "")
            .await
            .unwrap();
        tokio::fs::write(root.path().join("verdict.txt"), seed)
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join("judge.sh"),
            "if grep -q BROKEN verdict.txt 2>/dev/null; then\n\
             \x20 echo 'test suite::the_red_check ... FAILED'\n\
             \x20 exit 1\n\
             fi\n\
             echo 'test suite::the_red_check ... ok'\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false)
                // No formatter and no linter: this probe is about the reproduction
                // gate, and a stage that asked cargo about a tree with no manifest
                // would refuse before the gate was ever reached.
                .with_fmt_check_command(Some(vec!["true".into()]))
                .with_lint_command(Some(Vec::new()))
                .with_test_command(vec!["sh".into(), "judge.sh".into()]);
        (root, pipeline)
    }

    fn rewrite_verdict(from: &str, to: &str) -> String {
        format!(
            "diff --git a/verdict.txt b/verdict.txt\n\
             --- a/verdict.txt\n\
             +++ b/verdict.txt\n\
             @@ -1,1 +1,1 @@\n\
             -{from}\n\
             +{to}\n"
        )
    }

    /// The gate's whole point: a change that turns the tree green *by fixing
    /// the named test* passes, and its evidence names the red it cleared.
    ///
    /// Without the reproduction half this assertion would hold for any change
    /// that leaves the suite green — including one that never touched the
    /// failing test — which is exactly the reading that let the same upstream
    /// red be reworked through six revisions.
    #[tokio::test]
    async fn a_change_that_shows_the_red_before_it_shows_the_green_passes() {
        let (root, pipeline) = reproducing_tree("BROKEN\n").await;
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "reproduced-1".into(),
            description: "让判据看到修好后的取值".into(),
            content: rewrite_verdict("BROKEN", "FIXED"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_requiring(&change, root.path(), RedReproduction::Required)
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(result.verdict, ChangeVerdict::Passed);
        assert!(
            result.test_output.contains("the_red_check"),
            "the evidence has to name the red this change cleared: {}",
            result.test_output
        );
    }

    /// A tree that is already green is not evidence that this change fixed
    /// anything, and a change that claims to fix a red check is refused rather
    /// than pushed on the strength of a green nobody had to earn.
    #[tokio::test]
    async fn a_change_whose_red_is_green_without_it_is_refused_as_unreproduced() {
        let (root, pipeline) = reproducing_tree("FIXED\n").await;
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "unreproduced-1".into(),
            description: "调整判据读到的取值".into(),
            content: rewrite_verdict("FIXED", "FIXED2"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_requiring(&change, root.path(), RedReproduction::Required)
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::NotReproduced),
            "a green that was already green is not a reproduction: {}",
            result.test_output
        );
        assert_eq!(result.new_status, EvolutionStatus::ValidationFailed);
    }

    /// Control: the same change and the same tree, with nothing claimed about
    /// a red. It passes — the gate is about the obligation this change carries,
    /// not about a tree that happens to be green.
    #[tokio::test]
    async fn the_same_change_is_judged_on_green_alone_when_it_owes_no_reproduction() {
        let (root, pipeline) = reproducing_tree("FIXED\n").await;
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "plain-1".into(),
            description: "调整判据读到的取值".into(),
            content: rewrite_verdict("FIXED", "FIXED2"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_requiring(&change, root.path(), RedReproduction::NotRequired)
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(result.verdict, ChangeVerdict::Passed);
    }

    /// The obligation is keyed on the entry point, and a CI fix is the only
    /// one that carries it. Reading it off the change itself would hand the
    /// judgement to the party being judged.
    #[test]
    fn only_a_change_that_fixes_a_named_red_owes_a_reproduction() {
        assert_eq!(
            RedReproduction::for_intent(Some(cog_core::EvolutionIntent::CiFix)),
            RedReproduction::Required
        );
        for other in [
            None,
            Some(cog_core::EvolutionIntent::SelfAudit),
            Some(cog_core::EvolutionIntent::SelfSignal),
            Some(cog_core::EvolutionIntent::IssueFix),
            Some(cog_core::EvolutionIntent::Unattributed),
        ] {
            assert_eq!(
                RedReproduction::for_intent(other),
                RedReproduction::NotRequired,
                "{other:?} does not claim a specific red"
            );
        }
    }

    /// A baseline the formatter would rewrite is not one this criterion can
    /// read a diff against, and it declines rather than guessing which of two
    /// writers a line belongs to.
    ///
    /// The formatter conforms the whole tree, not only the change, so on such a
    /// tree the lines a worktree diff reports include its rewrite of the
    /// baseline too — and a lint the tree already carried, sitting on a line the
    /// formatter happened to rewrite, would be read as this change's. Nothing
    /// in the tree says afterwards which of the two wrote a line, so the stage
    /// asks while the tree still is the baseline and, when the answer is no,
    /// attributes nothing. That is a narrower reading than a refusal would look
    /// like and it is the honest one: the change is judged on the rest, the
    /// note names which reading this is, and the linter's own report still
    /// rides in the change's evidence in full.
    #[tokio::test]
    async fn a_rewritten_baseline_is_not_read_as_the_changes_lines() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        // The same lint-bearing line as the control above, spelled the way a
        // generator would leave it: the formatter rewrites it into three lines,
        // so the tree the linter reads differs from its baseline by that
        // rewrite and by nothing else this change did not do.
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn answer() -> i32 {\n    42\n}\n\
             fn unused_probe(v: &Vec<u8>) -> usize { v.len() }\n\n\
             #[test]\nfn answer_is_42() {\n    assert_eq!(answer(), 42);\n}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "clean-2".into(),
            description: "给取值模块补一个辅助函数".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -9,1 +9,2 @@\n\
                      \x20}\n\
                      +pub fn doubled() -> i32 { answer() * 2 }\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(result.verdict, ChangeVerdict::Passed);
        // The linter did speak — otherwise this verdict would be the same one a
        // tree with no lints gets, and the test would pass without the premise
        // ever being read.
        assert!(
            !result.test_output.contains("no diagnostics on this tree"),
            "the linter never reported anything: {}",
            result.test_output
        );
        assert!(
            result
                .test_output
                .contains("differs from its baseline by more than this change"),
            "the declined reading is not legible in the evidence: {}",
            result.test_output
        );
        assert!(
            !result
                .test_output
                .contains("none of them on a line this change wrote"),
            "the criterion claimed a reading it could not make: {}",
            result.test_output
        );
    }

    /// A change the formatter would rewrite is conformed to it and then judged
    /// on what it does, and what would land is the conformed text.
    ///
    /// The commitment is the text the tests ran against, so conforming before
    /// the tests is what keeps CI's format check green without spending a
    /// generation: the producer is a generator that does not carry the
    /// formatter's spelling, so returning this change sends it back to a
    /// generator that would write it the same way again. Note what the fixture
    /// has to get right for a whole-tree rewrite to mean anything: the seeded
    /// tree is already formatted, so the change is the only thing there is to
    /// rewrite. A tree that was not clean to begin with could not show which of
    /// the two the gate answered.
    ///
    /// The change compiles and its tests pass — `41+1` is valid Rust that
    /// `rustfmt` spells `41 + 1` — so the verdict is `Passed` and the file on
    /// disk is the formatter's spelling, not the change's.
    #[tokio::test]
    async fn a_change_that_is_not_formatted_is_conformed_and_then_judged() {
        let (root, pipeline) = formatted_probe_workspace(true).await;
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "unformatted-1".into(),
            description: "修正这个取值的计算".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,3 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      -    41\n\
                      +    41+1\n\
                      \x20}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Passed,
            "a change that was conformed reached a verdict: {:?}",
            result.verdict
        );
        assert!(
            result.reformatted,
            "the verdict has to say the formatter rewrote this tree, or the count of changes that arrived unformatted cannot be read off it"
        );
        assert_eq!(
            tokio::fs::read_to_string(root.path().join("src/lib.rs"))
                .await
                .unwrap(),
            CONFORMED_PROBE_SOURCE,
            "what would land is the conformed text, not the text the change carried"
        );
    }

    /// A change the formatter cannot make conform is still refused, and the tree
    /// is left as it was found. The rewrite is not a way to land anything: it is
    /// run and then the check runs again, and this is the arm where it did not
    /// come out clean — the shape a change with a syntax error arrives in.
    #[tokio::test]
    async fn a_change_the_formatter_cannot_conform_is_refused() {
        let (root, pipeline) = formatted_probe_workspace(false).await;
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "unparsable-1".into(),
            description: "修正这个取值的计算".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,3 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      -    41\n\
                      +    41 +\n\
                      \x20}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::FormattingDiffers),
            "a tree the formatter cannot make conform is a refusal: {:?}",
            result.verdict
        );
        assert!(!result.reformatted);
        assert_eq!(
            tokio::fs::read_to_string(root.path().join("src/lib.rs"))
                .await
                .unwrap(),
            FORMATTED_PROBE_SOURCE,
            "a refused change must not leave its own text behind for the next run to judge"
        );
    }

    /// The other side: a change that is already what the formatter produces is
    /// neither refused nor rewritten. A gate is only worth having if it can be
    /// told apart from one that always fires, and both mistakes here are
    /// expensive: a false refusal retires a change that was fine, and a false
    /// rewrite mangles text nobody asked it to touch — and would count a
    /// generator that writes clean code as one that does not.
    #[tokio::test]
    async fn a_formatted_change_is_neither_refused_nor_rewritten() {
        let (root, pipeline) = formatted_probe_workspace(false).await;
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "formatted-1".into(),
            description: "修正这个取值的计算".into(),
            content: "diff --git a/src/lib.rs b/src/lib.rs\n\
                      --- a/src/lib.rs\n\
                      +++ b/src/lib.rs\n\
                      @@ -1,3 +1,3 @@\n\
                      \x20pub fn answer() -> i32 {\n\
                      -    41\n\
                      +    42\n\
                      \x20}\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Passed,
            "a formatted change reached a verdict: {:?}",
            result.verdict
        );
        assert!(
            !result.reformatted,
            "nothing was rewritten, so nothing may be counted as rewritten"
        );
    }

    /// A crate that is formatted to begin with, and a pipeline over it.
    ///
    /// Shared by the formatting tests so that the only thing between them is the
    /// line the change writes: one of them has to come out conformed, one
    /// untouched and one refused, and a fixture that differed in any other way
    /// could not show which of the three the gate is answering.
    ///
    /// `auto_apply` decides whether the tree is left standing after a pass,
    /// which is what lets the conforming test read what would land.
    async fn formatted_probe_workspace(auto_apply: bool) -> (tempfile::TempDir, ChangePipeline) {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"fmt-probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        tokio::fs::write(root.path().join("src/lib.rs"), FORMATTED_PROBE_SOURCE)
            .await
            .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline = crate::change_pipeline::test_pipeline(
            root.path(),
            root.path().join("changes"),
            auto_apply,
        );
        (root, pipeline)
    }

    /// 另一侧：工作树脏是环境问题，必须保持 `Err`。若它变成 `Ok(verdict: Refused(..))`，
    /// 一次并发残留就会把一个完好的变更永久退休掉。
    #[tokio::test]
    async fn a_dirty_workspace_stays_an_error_so_the_change_is_not_retired() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for args in [
            vec!["init"],
            vec!["config", "user.email", "t@t.com"],
            vec!["config", "user.name", "t"],
        ] {
            tokio::process::Command::new("git")
                .args(&args)
                .current_dir(root)
                .output()
                .await
                .unwrap();
        }
        tokio::fs::write(root.join("a.txt"), "a\n").await.unwrap();
        tokio::process::Command::new("git")
            .args(["add", "."])
            .current_dir(root)
            .output()
            .await
            .unwrap();
        tokio::process::Command::new("git")
            .args(["commit", "-m", "seed"])
            .current_dir(root)
            .output()
            .await
            .unwrap();

        // 变更指向真实存在的 a.txt，本身完全合法——失败只来自工作树状态。
        let change = crate::types::EvolutionResult {
            unit_of_work: None,
            kind: crate::types::EvolutionKind::CodeChange,
            artifact_id: "ok-1".into(),
            description: "valid change".into(),
            content: r#"diff --git a/a.txt b/a.txt
index 1111111..2222222 100644
--- a/a.txt
+++ b/a.txt
@@ -1 +1,2 @@
 a
+b
"#
            .into(),
            status: crate::types::EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        // 弄脏工作树。
        tokio::fs::write(root.join("a.txt"), "dirty\n")
            .await
            .unwrap();

        let pipeline = crate::change_pipeline::test_pipeline(root, root.join("changes"), true);
        assert!(
            pipeline.apply_and_test(&change).await.is_err(),
            "工作树脏是环境问题，必须走 Err 而不是判定"
        );
    }

    /// 退休必须真的把变更移出待处理队列。队列就是变更目录本身，`pending_changes`
    /// 不认识 `retired/`，所以这一移动是让"拒绝"成为终局的唯一手段：留在原地的
    /// 记录会在进程重启后失去它的状态，被读成一个全新的待处理变更。
    #[tokio::test]
    async fn retiring_a_change_removes_it_from_the_pending_queue() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);

        let id = "task-1-abc123";
        tokio::fs::write(change_dir.join(format!("{id}.diff")), "not a real diff\n")
            .await
            .unwrap();
        pipeline
            .write_change_record(&written_record(
                id,
                EvolutionStatus::CompileChecked,
                chrono::Utc::now(),
            ))
            .await
            .unwrap();
        assert_eq!(pipeline.pending_changes(None).await.unwrap().len(), 1);

        pipeline
            .retire_change(id, CandidateOutcome::Rejected, "corrupt patch")
            .await
            .unwrap();

        assert!(
            pipeline.pending_changes(None).await.unwrap().is_empty(),
            "退休后的变更不得再出现在待处理队列里"
        );
        assert!(
            change_dir
                .join("retired")
                .join(format!("{id}.diff"))
                .exists(),
            "变更要留在 retired/ 供事后取证，不是被删掉"
        );
    }

    /// 队列是一份字节，记录是这份字节之外唯一还带着状态的东西。
    fn written_record(
        id: &str,
        status: EvolutionStatus,
        created_at: chrono::DateTime<chrono::Utc>,
    ) -> EvolutionResult {
        EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: id.to_string(),
            description: format!("goal-{id}"),
            content: String::new(),
            status,
            created_at,
            eval_summary: None,
            tiering: None,
        }
    }

    /// A `.diff` nobody wrote a record for has no state, and the queue says so
    /// rather than calling it compiled. Inferring `CompileChecked` is what made a
    /// leftover file indistinguishable from a change that had passed its gate.
    #[tokio::test]
    async fn a_change_with_no_record_is_offered_as_unrecorded() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);
        tokio::fs::write(change_dir.join("leftover.diff"), "not a real diff\n")
            .await
            .unwrap();

        let pending = pipeline.pending_changes(None).await.unwrap();
        assert_eq!(
            pending.len(),
            1,
            "unknown is still verified: refusing to guess the state must not take it out of the queue"
        );
        assert_eq!(pending[0].status, EvolutionStatus::Unrecorded);
        assert_eq!(
            pending[0].created_at, UNKNOWN_CREATED_AT,
            "nothing knows when this was made, so nothing may claim an instant for it"
        );
    }

    /// The record is what decides the state, and it decides it on its own -- the
    /// resident index is only a copy the process happens to hold, and this
    /// pipeline is given none here.
    #[tokio::test]
    async fn the_record_beside_a_change_decides_its_state() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);
        tokio::fs::write(change_dir.join("judged.diff"), "not a real diff\n")
            .await
            .unwrap();

        let made_at = chrono::Utc::now() - chrono::Duration::hours(3);
        pipeline
            .write_change_record(&written_record(
                "judged",
                EvolutionStatus::AwaitingReview,
                made_at,
            ))
            .await
            .unwrap();

        let pending = pipeline.pending_changes(None).await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].status, EvolutionStatus::AwaitingReview);
        assert_eq!(pending[0].created_at, made_at);
        assert_eq!(pending[0].description, "goal-judged");
    }

    /// A state that means "not to be worked on" keeps the change out of the
    /// queue, which is what makes the record worth writing at all.
    #[tokio::test]
    async fn a_record_that_settles_a_change_keeps_it_out_of_the_queue() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);
        tokio::fs::write(change_dir.join("settled.diff"), "not a real diff\n")
            .await
            .unwrap();
        pipeline
            .write_change_record(&written_record(
                "settled",
                EvolutionStatus::ValidationFailed,
                chrono::Utc::now(),
            ))
            .await
            .unwrap();

        assert!(pipeline.pending_changes(None).await.unwrap().is_empty());
        // The file is still there: retiring it is a separate decision, and the
        // queue's silence about it is not the same as it being gone.
        assert!(change_dir.join("settled.diff").exists());
    }

    /// 退役是**又一条事件**：盘上的 `.diff` 只是跟着挪的导出工件，队列里在不在
    /// 由事件回答。所以退役之后本条变更仍在（读得出来、带得出定案原因），只是不再
    /// 是候选——重启之后它也不会重新变成一条待办。
    #[tokio::test]
    async fn retiring_a_change_decides_it_and_keeps_it_readable() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);
        let id = "task-2-def456";
        tokio::fs::write(change_dir.join(format!("{id}.diff")), "not a real diff\n")
            .await
            .unwrap();
        pipeline
            .write_change_record(&written_record(
                id,
                EvolutionStatus::CompileChecked,
                chrono::Utc::now(),
            ))
            .await
            .unwrap();
        assert!(!pipeline.artifact_is_retired(id).await, "not retired yet");

        pipeline
            .retire_change(id, CandidateOutcome::Rejected, "corrupt patch")
            .await
            .unwrap();

        let mut names: Vec<String> = Vec::new();
        let mut entries = tokio::fs::read_dir(&change_dir).await.unwrap();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
        assert!(
            names.iter().all(|name| !name.ends_with(".json")),
            "队列的写者不是盘上那份记录：退役不该再写一个 .json，目录里只有 {names:?}"
        );
        assert!(
            change_dir
                .join("retired")
                .join(format!("{id}.diff"))
                .exists(),
            "导出工件跟着挪进 retired/，方便事后翻看"
        );
        assert!(pipeline.artifact_is_retired(id).await);
        assert_eq!(
            pipeline.read_change_record(id).await.map(|r| r.status),
            Some(EvolutionStatus::CompileChecked),
            "定案之后这条变更仍然读得出来，且带着它自己的状态"
        );
    }

    /// 驻留记录能不能丢，判据是队列里那一条事件，不是盘上有没有文件。
    ///
    /// 一份没人删掉的 `.diff` 曾被读成「这条变更还在队列里」；反过来，一个挪到
    /// `retired/` 的文件也曾经单独把一条变更读成已退役。现在两边都不算数：
    /// 只有「已经定案」那条事件算数。
    #[tokio::test]
    async fn a_change_is_retired_only_when_the_queue_says_so() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        let retired = change_dir.join("retired");
        tokio::fs::create_dir_all(&retired).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);

        tokio::fs::write(retired.join("half.diff"), "not a real diff\n")
            .await
            .unwrap();
        assert!(
            !pipeline.artifact_is_retired("half").await,
            "盘上挪走了不等于队列里定案了：文件不是判据"
        );

        tokio::fs::write(change_dir.join("pending.diff"), "not a real diff\n")
            .await
            .unwrap();
        pipeline
            .write_change_record(&written_record(
                "pending",
                EvolutionStatus::CompileChecked,
                chrono::Utc::now(),
            ))
            .await
            .unwrap();
        assert!(
            !pipeline.artifact_is_retired("pending").await,
            "有候选、没定案：它还在队列里"
        );

        pipeline
            .retire_change("pending", CandidateOutcome::Rejected, "refused")
            .await
            .unwrap();
        assert!(pipeline.artifact_is_retired("pending").await);
    }

    /// The listing is built from the records, so it has to see both the ones
    /// still in the queue and the ones that left it -- a listing that lost the
    /// retired half would answer "no such change" for work that had just landed.
    #[tokio::test]
    async fn the_known_records_cover_the_queue_and_the_retired_half() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);

        let older = chrono::Utc::now() - chrono::Duration::hours(2);
        pipeline
            .write_change_record(&written_record(
                "waiting",
                EvolutionStatus::Generated,
                older,
            ))
            .await
            .unwrap();
        tokio::fs::write(change_dir.join("waiting.diff"), "not a real diff\n")
            .await
            .unwrap();
        pipeline
            .write_change_record(&written_record(
                "gone",
                EvolutionStatus::AwaitingReview,
                chrono::Utc::now(),
            ))
            .await
            .unwrap();
        tokio::fs::write(change_dir.join("gone.diff"), "not a real diff\n")
            .await
            .unwrap();
        pipeline
            .retire_change("gone", CandidateOutcome::Accepted, "landed")
            .await
            .unwrap();

        let known: Vec<String> = pipeline
            .known_change_records()
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.artifact_id)
            .collect();
        assert_eq!(
            known,
            vec!["gone".to_string(), "waiting".to_string()],
            "both halves, newest first"
        );
    }

    /// 一份只肯拒绝读取的队列。其余方法不在这些用例走的路上，直接说不可达，
    /// 而不是悄悄回 `Ok`——一个处处答应的替身会让用例在队列真没读到时也绿。
    #[derive(Debug)]
    struct RefusingCandidates;

    #[async_trait::async_trait]
    impl ChangeCandidateStore for RefusingCandidates {
        async fn record(&self, _candidate: &ChangeCandidate) -> SFResult<()> {
            unimplemented!("RefusingCandidates stands in only for the refused read")
        }

        async fn transition(&self, _artifact_id: &str, _status: &str, _note: &str) -> SFResult<()> {
            unimplemented!("RefusingCandidates stands in only for the refused read")
        }

        async fn decide(
            &self,
            _artifact_id: &str,
            _outcome: CandidateOutcome,
            _reason: &str,
        ) -> SFResult<()> {
            unimplemented!("RefusingCandidates stands in only for the refused read")
        }

        async fn pending(&self) -> SFResult<Vec<ChangeCandidate>> {
            unimplemented!("RefusingCandidates stands in only for the refused read")
        }

        async fn all(&self) -> SFResult<Vec<ChangeCandidate>> {
            Err(SFError::Internal(
                "the candidate queue is unreadable".into(),
            ))
        }

        async fn read(&self, _artifact_id: &str) -> SFResult<Option<ChangeCandidate>> {
            unimplemented!("RefusingCandidates stands in only for the refused read")
        }
    }

    /// 队列读不出时要说出来，不能折成一张空表。
    ///
    /// 这份记录是管理面列表里「已退场那一半」的唯一来源：折成空表时，一次读失败
    /// 会让每一条已落地的变更从列表里安安静静地消失，与「一条都没落地过」读成
    /// 同一个样子。
    #[tokio::test]
    async fn an_unreadable_queue_is_an_error_not_an_empty_listing() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = ChangePipeline::new(temp.path(), &change_dir, true)
            .with_candidates(Arc::new(RefusingCandidates));

        let error = pipeline
            .known_change_records()
            .await
            .expect_err("a read that failed must not be handed out as no records");
        assert!(
            error.to_string().contains("unreadable"),
            "the error has to be the store's own: {error}"
        );
    }

    /// 缺席即无事：调用方可能在失败路径上重复调用，或对一条已被别的分支退休的
    /// 变更再调一次，这都不该变成错误。
    #[tokio::test]
    async fn retiring_an_absent_change_is_a_no_op() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true);

        pipeline
            .retire_change("never-existed", CandidateOutcome::Accepted, "n/a")
            .await
            .unwrap();

        assert!(!change_dir.join("retired").exists());
    }

    /// 部署自己的配置一旦渗进验证进程，同一个变更在不同部署上就会得到不同判定：
    /// 某部署的 `COGNEVA_GITEE_API_BASE` / `COGNEVA_DATA_VOLUME_CLAIM` 会盖掉测试
    /// 临时文件里的期望值，于是门禁变成"部署像不像 CI"而不是"变更对不对"。
    /// 这条不变式同时挡住将来有人把产品命名空间的变量加进白名单。
    #[test]
    fn verification_env_carries_no_deployment_configuration() {
        let polluted = |key: &str| match key {
            "PATH" => Some("/usr/local/bin:/usr/bin".to_string()),
            "HOME" => Some("/root".to_string()),
            "CARGO_HOME" => Some("/usr/local/cargo".to_string()),
            "COGNEVA_GITEE_API_BASE" => Some("http://gw:8081/gitee".to_string()),
            "COGNEVA_DATA_VOLUME_CLAIM" => Some("cogneva-evolution-data-pvc".to_string()),
            "COGNEVA_SELF_EVOLUTION_PROMOTION_ENABLED" => Some("true".to_string()),
            "PG_PASSWORD" => Some("not-a-real-password".to_string()),
            _ => None,
        };

        let env = verification_env(polluted, None);
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();

        assert!(keys.contains(&"PATH"), "工具链需要 PATH 才能启动");
        assert!(keys.contains(&"CARGO_HOME"), "cargo 需要它的缓存目录");
        assert!(
            !keys.iter().any(|k| k.starts_with("COGNEVA_")),
            "产品命名空间的变量不得进入判据进程，实测进了：{keys:?}"
        );
        assert!(!keys.contains(&"PG_PASSWORD"), "部署侧凭证不得进入判据进程");
    }

    /// 验证进程的编译宽度要跟着部署走。
    ///
    /// 这条门在 2026-11-07 之前不存在，代价是可读的：进化 Pod 的工作集在六小时里
    /// 顶到 15.96 GiB 的峰值，而上限是 16 GiB（实测 2026-11-07）——构建宽度由进程
    /// 继承，而进程继承的是容器看到的核数，不是这台机器愿意同时开的 rustc 数。
    /// 白名单漏掉这个变量时，部署里写 `CARGO_BUILD_JOBS=3` 对验证这一趟一点作用
    /// 也没有，峰值留在原地。
    ///
    /// 断的是「传不传」而不是某个具体值：判据进程读到的必须就是部署写下的那个数，
    /// 写别的数（或没写）由部署自己负责。
    #[test]
    fn the_verification_build_width_comes_from_the_deployment() {
        let parent = |key: &str| match key {
            "PATH" => Some("/usr/bin".to_string()),
            "CARGO_BUILD_JOBS" => Some("3".to_string()),
            _ => None,
        };
        let env = verification_env(parent, None);
        let width = env
            .iter()
            .find(|(k, _)| k.as_str() == "CARGO_BUILD_JOBS")
            .map(|(_, v)| v.as_str());
        assert_eq!(
            width,
            Some("3"),
            "部署写的编译宽度必须到达验证进程，否则压内存的那一格是空的"
        );

        // 部署没写时不能凭空造一个：判据进程该看到「没配」，不是一个默认值。
        let bare = verification_env(|key| (key == "PATH").then(|| "/usr/bin".to_string()), None);
        assert!(
            !bare.iter().any(|(k, _)| k.as_str() == "CARGO_BUILD_JOBS"),
            "父进程没有这个变量时，验证进程也不该有"
        );
    }

    /// `rustup check` 的两行形状各答一件事，取错一边就是这条要修的病本身。
    ///
    /// `Update available : 1.98.1 (…) -> 1.99.1 (…)` 里有两个版本号，只有箭头后面
    /// 那个是最新发布。取前面那个会把本机已经装着的旧版再装一遍，然后拿它当判据——
    /// 刷新「成功」了，判据却还是旧的，而 CI 仍然判 1.99.1。
    #[test]
    fn the_release_to_judge_with_is_the_one_rustup_check_points_at() {
        // 这两行是 rustup 1.29.3 的原样输出（2026-11-06 在进化 Pod 里抄的）：小写，
        // 两个版本号之间是 `->`。造一个「好看的」大写样本会让解析器只认得自己的样本。
        assert_eq!(
            stable_release_from_check(
                "stable-x86_64-unknown-linux-gnu - update available: 1.98.1 (48a229cea 2026-09-01) -> 1.99.1 (58cf8f9c3 2026-10-13)"
            ),
            Some(StableRelease::Install("1.99.1".to_string())),
            "箭头后面那个才是最新发布；取前面那个等于把旧版再装一遍"
        );
        assert_eq!(
            stable_release_from_check(
                "stable-x86_64-unknown-linux-gnu - up to date : 1.99.1 (58cf8f9c3 2026-10-13)"
            ),
            Some(StableRelease::Current),
            "本机就是最新发布时不装也不指：指向一个不存在的 `1.99.1-…` 目录会让每条命令起不来"
        );
        assert_eq!(
            stable_release_from_check(
                "beta-x86_64-unknown-linux-gnu - update available: 1.99.1 (58cf8f9c3) -> 1.100.0 (111111111)"
            ),
            None,
            "只读到 beta 那一行时这一条什么都没证明：stable 是哪一版仍然不知道，不能读成「已经是最新」"
        );
        assert_eq!(
            stable_release_from_check("error: could not download file from https://example"),
            None,
            "读不到不是绿：它要变成一句写进证据的话"
        );
        // 箭头两边同版：rustup 把同一次发布又列了一遍。原样输出见 2026-11-19 本机
        // `rustup check`。按「箭头后面那个」走会重新下载几百兆来装同一把编译器。
        assert_eq!(
            stable_release_from_check(
                "stable-x86_64-unknown-linux-gnu - update available: 1.100.0 (0ef1bc386 2026-11-09) -> 1.100.0 (0ef1bc386 2026-11-09)"
            ),
            Some(StableRelease::Current),
            "两边同版还去装，等于为同一把编译器再下一次几百兆"
        );
    }

    /// 刷新的结果要真的递到判据那几条命令手上。
    ///
    /// 只装不指等于没刷：工具链在 `RUSTUP_HOME` 里躺着，而 `cargo fmt` / `cargo clippy`
    /// 照旧用 `stable` 那一把——于是这条刷新「跑成了」，判据与 CI 仍然不是同一把编译器。
    /// 这条测试守着 `apply_verification_env` 那行注入，删掉它这里立刻红。
    #[test]
    fn the_refreshed_toolchain_reaches_the_commands_that_judge() {
        let temp = tempfile::tempdir().unwrap();
        let pipeline =
            crate::change_pipeline::test_pipeline(temp.path(), temp.path().join("changes"), true);
        pipeline.remember_judge_toolchain("1.99.1");
        let mut cmd = tokio::process::Command::new("true");
        pipeline.apply_verification_env(&mut cmd);
        let toolchain = cmd
            .as_std()
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new("RUSTUP_TOOLCHAIN"))
            .and_then(|(_, value)| value)
            .map(|value| value.to_string_lossy().to_string());
        assert_eq!(
            toolchain.as_deref(),
            Some("1.99.1"),
            "刷新定下的发布必须跟着这条变更的每一条验证命令走"
        );
    }

    /// 一个只有 `cargo` 的目录不算「装好了」。
    ///
    /// `rustup toolchain install 1.99.1`（不带 `--component`）装出来的就是这种目录。
    /// 认了它，判据就会把 `RUSTUP_TOOLCHAIN` 指过去，而后面的每一条格式化命令都因为
    /// 找不到 rustfmt 起不来——那句话在证据里读作「这笔改动格式不对」。
    ///
    /// 两个方向都钉：缺件的目录不认，补齐了才认。只钉第一个方向的话，一个「永远不认」
    /// 的实现也能过，而那会让每一条变更都重装几百兆。
    #[test]
    #[cfg(unix)]
    fn a_toolchain_directory_without_its_components_is_not_provisioned() {
        let home = tempfile::tempdir().unwrap();
        let dir = home
            .path()
            .join("toolchains")
            .join("1.99.1-x86_64-unknown-linux-gnu");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(dir.join("bin").join("cargo"), "").unwrap();
        assert_eq!(
            provisioned_toolchain_in(home.path(), "1.99.1"),
            None,
            "只有 cargo 的目录被当成装好了：判据会指过去，然后每一条格式化命令都起不来"
        );

        write_stub(&dir.join("bin"), "rustfmt", 0);
        write_stub(&dir.join("bin"), "cargo-clippy", 0);
        assert_eq!(
            provisioned_toolchain_in(home.path(), "1.99.1"),
            Some(dir),
            "两个组件都在了还认不出来：同一笔变更会守着 RUSTUP_HOME 重装几百兆"
        );
        assert_eq!(
            provisioned_toolchain_in(home.path(), "1.98.1"),
            None,
            "按 1.98.1 问，答的却是 1.99.1 的目录——那样装的那一趟永远被跳过，判据停在旧那一把"
        );
    }

    /// 一个组件文件都在、却起不来的目录也不算「装好了」。
    ///
    /// 2026-11-19 门禁实测的现场：`rustup toolchain install 1.100.0` 被超时打断，
    /// 目录里 `bin/rustfmt` 与 `bin/cargo-clippy` 都在，缺的是 `librustc_driver-*.so`。
    /// 只查文件在不在的判据把它认成装好了，于是 14 条与格式无关的测试一起被读成
    /// 「是这笔改动弄坏了它们」——一条从未被评判的变更被判为不合格，和「变更确实是
    /// 坏的」在证据里同形。两个方向都钉：起不来的不认，换成起得来的才认。
    #[test]
    #[cfg(unix)]
    fn a_toolchain_whose_rustfmt_cannot_start_is_not_provisioned() {
        let home = tempfile::tempdir().unwrap();
        let dir = home
            .path()
            .join("toolchains")
            .join("1.100.0-x86_64-unknown-linux-gnu");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        write_stub(&dir.join("bin"), "rustfmt", 1);
        write_stub(&dir.join("bin"), "cargo-clippy", 0);
        assert_eq!(
            provisioned_toolchain_in(home.path(), "1.100.0"),
            None,
            "起不来的工具链被当成装好了：判据指过去之后每一条格式化命令都起不来"
        );

        write_stub(&dir.join("bin"), "rustfmt", 0);
        assert_eq!(
            provisioned_toolchain_in(home.path(), "1.100.0"),
            Some(dir),
            "两个组件都在、rustfmt 也起得来，还不认——同一笔变更会守着 RUSTUP_HOME 重装几百兆"
        );
    }

    /// 在 `bin` 下放一个可执行、退 `exit` 的脚本，冒充一个组件二进制。
    ///
    /// 先写临时名再 `rename`：并行跑的别的测试线程正在 `fork`/`exec` 时，那个孩子会
    /// 继承这里打开着的写句柄；直接写在最终名下，紧接着的 `exec` 会拿到 `ETXTBSY`——
    /// 2026-11-24 全量跑里这一条就这样红过一次（单跑绿）。换名后写到的是另一个 inode，
    /// 孩子手里的句柄不再挡最终那个名字。
    #[cfg(unix)]
    fn write_stub(bin: &std::path::Path, name: &str, exit: i32) {
        use std::os::unix::fs::PermissionsExt;
        let staged = bin.join(format!(".{name}.staged"));
        std::fs::write(&staged, format!("#!/bin/sh\nexit {exit}\n")).unwrap();
        let mut perms = std::fs::metadata(&staged).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&staged, perms).unwrap();
        let path = bin.join(name);
        std::fs::rename(&staged, &path).unwrap();
    }

    /// 编译器包装器不得进入判据进程，两个方向都钉死：白名单里现在没有，将来加回来
    /// 也会在第一条断言上红；就算绕过白名单直接 `env` 进来，第二条断言看的是判定进程
    /// 实际拿到的键。
    ///
    /// 病因不是"判定变慢"：包装器换掉的是编译器本身，父进程的构建配置于是决定了判据
    /// 进程编译出什么。实测过一次真实的失败形态——父进程（覆盖率插桩）设了
    /// `RUSTC_WRAPPER`，判据进程继承后 cargo 探测编译器即失败（`<wrapper> <rustc> -vV`），
    /// 变更**从未被编译**就被判为不通过。一个从未被评判的变更被判为不合格，是这套判定
    /// 面最坏的失效方向：它看起来和"变更确实是坏的"一模一样。
    ///
    /// `RUSTC_WORKSPACE_WRAPPER` 一并钉住：它是同一个机制的另一半，漏掉就等于留了
    /// 一条绕过路径。
    #[test]
    fn verification_env_carries_no_compiler_wrapper() {
        assert!(
            !VERIFICATION_ENV_PASSTHROUGH
                .iter()
                .any(|key| key.ends_with("_WRAPPER")),
            "编译器包装器不得进白名单（判据必须只依赖变更本身，实测白名单：\
             {VERIFICATION_ENV_PASSTHROUGH:?}）"
        );

        let polluted = |key: &str| match key {
            "PATH" => Some("/usr/local/bin:/usr/bin".to_string()),
            "RUSTC_WRAPPER" => Some("/home/runner/.cargo/bin/cargo-llvm-cov".to_string()),
            "RUSTC_WORKSPACE_WRAPPER" => Some("/usr/local/bin/sccache".to_string()),
            _ => None,
        };
        let env = verification_env(polluted, None);
        let keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();

        assert!(keys.contains(&"PATH"), "工具链需要 PATH 才能启动");
        for wrapper in ["RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"] {
            assert!(
                !keys.contains(&wrapper),
                "{wrapper} 进了判据进程：判定结果会随部署的构建配置变化，\
                 而只为父进程构建服务的包装器会让判定直接失败"
            );
        }
    }

    /// 共享 target 目录必须在清空环境后显式补回，否则验证会退回工作树内的
    /// target，每轮都全量重编。
    #[test]
    fn verification_env_keeps_the_shared_target_dir() {
        let env = verification_env(|_| None, Some(Path::new("/var/cache/cogneva-target")));
        assert_eq!(
            env,
            vec![(
                "CARGO_TARGET_DIR".to_string(),
                "/var/cache/cogneva-target".to_string()
            )]
        );
    }

    fn members() -> Vec<(String, String)> {
        vec![
            ("cog-core".to_string(), "crates/cog-core".to_string()),
            ("cog-github".to_string(), "crates/cog-github".to_string()),
            (
                "cogneva-bootstrap".to_string(),
                "crates/bootstrap".to_string(),
            ),
        ]
    }

    fn layout(
        members: Vec<(String, String)>,
        assembly: Option<&str>,
        edges: &[(&str, &str)],
    ) -> WorkspaceLayout {
        WorkspaceLayout {
            members,
            assembly: assembly.map(str::to_string),
            edges: edges
                .iter()
                .map(|(dependent, target)| (dependent.to_string(), target.to_string()))
                .collect(),
        }
    }

    /// 一条只落在 crate 目录里的变更，验证收窄到它改的那几个包。
    ///
    /// 这是这条管线与带外改动同构的地方：改一个 crate 就判那个 crate，整棵树
    /// 由落地后的 CI 判。收窄不了的时候必须是整棵（下一条测试），所以这条与
    /// 那条一起钉住的是「要么准确收窄，要么退回原样」，没有第三种。
    #[test]
    fn a_change_inside_the_crates_tree_is_verified_by_the_packages_it_edits() {
        let affected =
            |paths: &[&str]| -> Vec<String> { paths.iter().map(|p| (*p).to_string()).collect() };
        assert_eq!(
            verification_packages(&affected(&["crates/cog-github/src/landing.rs"]), &members()),
            Ok(vec!["cog-github".to_string()]),
            "一个包里的改动只该判那个包"
        );
        assert_eq!(
            verification_packages(
                &affected(&[
                    "./crates/cog-github/src/landing.rs",
                    "crates/cog-github/tests/it.rs",
                    "crates/cog-core/src/lib.rs",
                ]),
                &members()
            ),
            Ok(vec!["cog-github".to_string(), "cog-core".to_string()]),
            "多个包时按出现次序去重，且 `./` 前缀不影响归属"
        );
        assert_eq!(
            verification_packages(&affected(&["crates/bootstrap/src/main.rs"]), &members()),
            Ok(vec!["cogneva-bootstrap".to_string()]),
            "包名取的是 cargo 的包名，不是目录名（crates/bootstrap 建的是 \
             cogneva-bootstrap）：按目录名传 `-p` 会一条命令都跑不起来"
        );
    }

    /// 改一个包的公开面，依赖它的包必须在落地前被判。
    ///
    /// 这是本地绿、上游红最典型的一条来路：改 `cog-github` 里一个函数的签名，
    /// 它自己的套件是绿的，红在调用它的装配件里；收窄到「改动的包」就没有一条
    /// 命令会去编译那些调用点，红的账要等 CI 记回来。依赖边是传递的：装配件
    /// 依赖 `cog-github`、`cog-github` 依赖 `cog-core`，所以改 `cog-core` 时
    /// 装配件也在这一批里。
    #[test]
    fn a_change_is_judged_with_every_package_that_depends_on_what_it_edits() {
        let tree = layout(
            members(),
            Some("cogneva"),
            &[
                ("cog-github", "cog-core"),
                ("cogneva-bootstrap", "cog-core"),
                ("cogneva", "cog-github"),
            ],
        );
        let scopes = scopes_for(&["crates/cog-github/src/landing.rs".to_string()], &tree).unwrap();
        assert_eq!(
            scopes.lint,
            vec!["cog-github".to_string(), "cogneva".to_string()],
            "依赖方（装配件）必须进 lint 面：它的调用点才是签名改坏之后红的地方"
        );
        let scopes = scopes_for(&["crates/cog-core/src/lib.rs".to_string()], &tree).unwrap();
        let mut judged = scopes.lint;
        judged.sort();
        assert_eq!(
            judged,
            vec![
                "cog-core".to_string(),
                "cog-github".to_string(),
                "cogneva".to_string(),
                "cogneva-bootstrap".to_string(),
            ],
            "依赖是传递的：cog-core 的改动要连 cog-github 的依赖方（装配件）一起判"
        );
    }

    /// 依赖方再多也按完整的依赖集收窄，不退回整棵 workspace 的测试。
    ///
    /// 整棵树的全量套件由 GitHub CI 判；本地若因为多出几个依赖方就退回全量，
    /// 那同一条判据又在集群里跑了一遍。
    #[test]
    fn a_change_with_many_dependents_keeps_the_complete_dependent_set() {
        let mut wide = vec![("cog-core".to_string(), "crates/cog-core".to_string())];
        let mut edges: Vec<(String, String)> = Vec::new();
        for index in 0..8 {
            let name = format!("cog-dependent-{index}");
            wide.push((name.clone(), format!("crates/dependent-{index}")));
            edges.push((name, "cog-core".to_string()));
        }
        let expected_lint = wide.len();
        let tree = WorkspaceLayout {
            assembly: Some("cogneva".to_string()),
            edges,
            members: wide,
        };
        let scopes = scopes_for(&["crates/cog-core/src/lib.rs".to_string()], &tree).unwrap();
        assert_eq!(
            scopes.lint.len(),
            expected_lint,
            "依赖方必须全部进 lint 面，不截断也不退回整棵：{:?}",
            scopes.lint
        );
        assert_eq!(
            scopes.suite,
            Some(vec!["cog-core".to_string()]),
            "本地测试面仍只跑改动包"
        );
    }

    /// 依赖边按 cargo 说的认：路径优先（改过名的依赖也认得出），名字兜底
    /// （`-` 与 `_` 两种写法等价），工作区之外的依赖不认。
    #[test]
    fn a_dependency_edge_is_read_from_what_cargo_resolved() {
        let root = Path::new("/work/tree");
        let members = vec![
            ("cog-core".to_string(), "crates/cog-core".to_string()),
            ("cog-github".to_string(), "crates/cog-github".to_string()),
        ];
        let by_path: serde_json::Value = serde_json::json!({
            "name": "renamed-core",
            "path": "/work/tree/crates/cog-core",
        });
        assert_eq!(
            dependency_target(&by_path, root, &members),
            Some("cog-core".to_string()),
            "改过名的路径依赖按路径认，不按名字"
        );
        let by_name: serde_json::Value = serde_json::json!({ "name": "cog_github" });
        assert_eq!(
            dependency_target(&by_name, root, &members),
            Some("cog-github".to_string()),
            "没有路径时按名字认，`-` 与 `_` 折叠"
        );
        let outside: serde_json::Value = serde_json::json!({ "name": "serde" });
        assert_eq!(
            dependency_target(&outside, root, &members),
            None,
            "工作区之外的依赖不是成员，收进 `-p` 会让整条命令跑不起来"
        );
    }

    /// 判整棵树的那批契约跟着每一条变更跑，lint 面不跟着。
    ///
    /// 这类普查住在装配件的测试套件里，按路径去读别的 crate 的源码；它们与被
    /// 改的 crate 之间没有依赖边可走，所以按「改动包」收窄时一条都不会执行。
    /// 实测主干最近 40 个版本里 18 个是红的，其中 17 个红在三条这类普查上，
    /// 没有一条在落地前运行过——红的账就这样记在改别的 crate 的人头上。
    ///
    /// 这一条钉住的是测试面比 lint 面宽，宽出来的正好是装配件。把测试面退回
    /// 与 lint 面相同，这条测试立刻红；不退回，上游 CI 会在二十分钟后替它红。
    #[test]
    fn the_tree_is_judged_by_the_assembly_whatever_the_change_edits() {
        let affected = vec!["crates/cog-github/src/landing.rs".to_string()];
        let scopes = scopes_for(&affected, &layout(members(), Some("cogneva"), &[])).unwrap();
        assert_eq!(
            scopes.lint,
            vec!["cog-github".to_string()],
            "没有依赖边时 lint 只判改动落在的那个包：别的 crate 里的 lint 不是这个变更写的"
        );
        assert_eq!(
            scopes.suite,
            Some(vec!["cog-github".to_string()]),
            "本地套件只跑改动包；装配套件留给 GitHub CI"
        );
    }

    /// 装配件按「编出部署跑的那个二进制」认，不按 crate 名认。
    #[test]
    fn the_assembly_is_the_package_that_builds_the_deployed_binary() {
        let package = |targets: serde_json::Value| serde_json::json!({"name": "anything", "targets": targets});
        assert!(
            builds_the_deployed_binary(&package(serde_json::json!([
                {"name": "anything", "kind": ["lib"]},
                {"name": cog_core::paths::APP_BINARY_NAME, "kind": ["bin"]},
            ]))),
            "编出部署那个二进制的包才是装配件，改个 crate 名也照样认出来"
        );
        assert!(
            !builds_the_deployed_binary(&package(serde_json::json!([
                {"name": "some-other-tool", "kind": ["bin"]},
            ]))),
            "别的 bin 不是装配件：它没链接整棵树，判不了整棵树"
        );
        assert!(!builds_the_deployed_binary(&package(serde_json::json!([]))));
        assert!(!builds_the_deployed_binary(
            &serde_json::json!({"name": "no-targets"})
        ));
    }

    /// 门禁清单从工作流里读出来，不在这里另抄一份。
    ///
    /// 抄一份的失败不响：工作流加了门、这里没加，那个门就只在落地二十分钟后、
    /// 在别人头上红一次。所以判的是「读得出来吗、读全了吗、带参数的那条认不认得
    /// 出来」。
    ///
    /// 夹具里那六条命令是工作流真实出现的几种写法，不是为解析器编的：壳脚本、
    /// python 判据、`.github/scripts/` 下的判据、`--check` 只判不写的脚本、带
    /// 提交区间的、以及一条根本不判树的测试脚本。少了前四种里的任何一种，那一族
    /// 门就只在 CI 里开口；把最后一种读成门，就是每一条变更都白跑一遍别人的测试。
    #[test]
    fn the_gates_are_the_ones_the_workflow_names() {
        let temp = tempfile::tempdir().unwrap();
        let workflows = temp.path().join(".github/workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        std::fs::write(
            workflows.join("ci.yml"),
            concat!(
                "      - name: one\n",
                "        run: bash deploy/scripts/check-one.sh\n",
                "      - name: two\n",
                "        run: python3 deploy/scripts/check-two.py\n",
                "      - name: same one again\n",
                "        run: bash deploy/scripts/check-one.sh\n",
                "      - name: a gate that lives outside deploy\n",
                "        run: bash .github/scripts/check-three.sh\n",
                "      - name: judge the static manifests\n",
                "        run: bash deploy/scripts/sync-static-manifests.sh --check\n",
                "      - name: with an argument\n",
                "        run: bash deploy/scripts/check-four.sh \"${range}\"\n",
                "      - name: a test, not a judgement\n",
                "        run: bash deploy/scripts/tests/foo.test.sh\n",
                "      - name: install a dependency\n",
                "        run: sudo apt-get update\n",
            ),
        )
        .unwrap();

        let gates = ChangePipeline::ci_gate_commands(temp.path()).unwrap();
        let names: Vec<(String, bool)> = gates
            .iter()
            .map(|gate| (gate.line(), gate.takes_arguments))
            .collect();
        assert_eq!(
            names,
            vec![
                ("bash deploy/scripts/check-one.sh".to_string(), false),
                ("python3 deploy/scripts/check-two.py".to_string(), false),
                ("bash .github/scripts/check-three.sh".to_string(), false),
                (
                    "bash deploy/scripts/sync-static-manifests.sh --check".to_string(),
                    false
                ),
                (
                    "bash deploy/scripts/check-four.sh ${range}".to_string(),
                    true
                ),
            ],
            "启动器要跟着命令一起留下（拿 bash 启 .py 是 127）；同一个脚本跑两遍只判一次；\
             带提交区间的那条要认出来——它在待判的这棵树上没有区间可给"
        );
    }

    /// 门自己说「我跑不了」（退出 2）时，那不是这一条判据不成立。
    ///
    /// 全树的门都是这么写的：`command -v python3 >/dev/null || { echo …; exit 2; }`。
    /// 把它读成红，就是拿一台机器缺没缺依赖去退掉一条变更；把它读成过，就是
    /// 把「没被问过」记成「问过了没问题」。两支都错，而它们错的方向相反。
    #[tokio::test]
    async fn a_gate_that_could_not_run_is_not_a_gate_that_passed() {
        let temp = tempfile::tempdir().unwrap();
        let workflows = temp.path().join(".github/workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        let scripts = temp.path().join("deploy/scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            workflows.join("ci.yml"),
            concat!(
                "        run: bash deploy/scripts/check-ok.sh\n",
                "        run: python3 deploy/scripts/check-python.py\n",
                "        run: bash deploy/scripts/check-red.sh\n",
                "        run: bash deploy/scripts/check-silent.sh\n",
            ),
        )
        .unwrap();
        std::fs::write(scripts.join("check-ok.sh"), "#!/bin/sh\nexit 0\n").unwrap();
        // 判据不全是用 bash 跑的。这条门把启动器和工作流写法一起判：丢掉启动器、
        // 拿 `bash` 去启一个 .py，退出码不是 0，读起来正好是一条红了的门——而它
        // 其实一直是过的。
        std::fs::write(scripts.join("check-python.py"), "raise SystemExit(0)\n").unwrap();
        std::fs::write(
            scripts.join("check-red.sh"),
            "#!/bin/sh\necho 'this tree breaks the rule'\nexit 1\n",
        )
        .unwrap();
        std::fs::write(
            scripts.join("check-silent.sh"),
            "#!/bin/sh\necho '缺少依赖：python3' >&2\nexit 2\n",
        )
        .unwrap();

        let run = ChangePipeline::run_repo_gates(temp.path(), None, None)
            .await
            .unwrap();
        assert_eq!(
            run.passed, 2,
            "退出 0 的壳门与 python 门都是过的：{:?}",
            run.asked
        );
        assert_eq!(
            run.failed.len(),
            1,
            "退出 1 的那条是这一棵树不成立：{:?}",
            run.failed
        );
        assert!(run.failed[0].0.ends_with("check-red.sh"));
        assert!(run.failed[0].1.contains("breaks the rule"));
        assert_eq!(
            run.not_asked.len(),
            1,
            "退出 2 的那条是没被问过，不是红也不是绿：{:?}",
            run.not_asked
        );
        assert!(run.not_asked[0].0.ends_with("check-silent.sh"));
        assert!(run.not_asked[0].1.contains("缺少依赖"));
    }

    /// 启动不起来的一条命令也算「没被问过」，而不是把整段门禁带走。
    ///
    /// 工作流里 `./deploy/scripts/check-x.sh` 这种写法靠可执行位，而可执行位是检出
    /// 之间会丢的东西。丢掉它的那条门要是让整段门报 IO 错，这条变更就连其余六十条
    /// 门的结果都拿不到——读数上写的是这一条没跑成，红绿两栏都是空的，看起来像这段
    /// 活没跑完，而不是像这一条有问题。
    #[tokio::test]
    async fn a_gate_the_host_cannot_launch_is_not_asked_rather_than_a_dead_stage() {
        let temp = tempfile::tempdir().unwrap();
        let workflows = temp.path().join(".github/workflows");
        std::fs::create_dir_all(&workflows).unwrap();
        let scripts = temp.path().join("deploy/scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(
            workflows.join("ci.yml"),
            concat!(
                "        run: bash deploy/scripts/check-ok.sh\n",
                "        run: ./deploy/scripts/check-no-exec.sh\n",
            ),
        )
        .unwrap();
        std::fs::write(scripts.join("check-ok.sh"), "#!/bin/sh\nexit 0\n").unwrap();
        // 不给可执行位：这正是那条门在这台宿主上的样子。
        std::fs::write(scripts.join("check-no-exec.sh"), "#!/bin/sh\nexit 0\n").unwrap();

        let run = ChangePipeline::run_repo_gates(temp.path(), None, None)
            .await
            .expect("一条启动不了的门不该让整段门禁报错");
        assert_eq!(run.passed, 1, "另一条门照样跑、照样过：{:?}", run.asked);
        assert!(
            run.failed.is_empty(),
            "启动失败不是这一棵树不成立：{:?}",
            run.failed
        );
        assert_eq!(run.not_asked.len(), 1, "{:?}", run.not_asked);
        assert!(run.not_asked[0].0.ends_with("check-no-exec.sh"));
        assert!(
            run.not_asked[0].1.contains("could not be launched"),
            "读数要说清是启动不了，而不是门判了红：{:?}",
            run.not_asked[0].1
        );
    }

    /// crate 目录之外的路径没有对应的 cargo 包：本地 cargo 验证跳过，
    /// 全量由 GitHub CI 判；看起来像 crate 却归不到任何成员的路径与读不出成员
    /// 清单都是「读不到」，分开报。
    #[test]
    fn a_change_outside_the_crates_tree_has_no_local_cargo_scope() {
        let one = |path: &str| vec![path.to_string()];
        for path in [
            "Cargo.toml",
            "deploy/k3s/evolution.yaml",
            "prompts/generator.md",
            "README.md",
        ] {
            assert_eq!(
                verification_packages(&one(path), &members()),
                Ok(Vec::new()),
                "{path} 不属于任何成员包，本地 cargo 面为空而不是整棵"
            );
        }
        for path in [
            "crates/not_a_member/src/lib.rs",
            "../outside.rs",
            "/etc/passwd",
        ] {
            assert!(
                verification_packages(&one(path), &members()).is_err(),
                "{path} 的归属读不到，不能当成空集或整棵"
            );
        }
        assert_eq!(
            verification_packages(&[], &members()),
            Ok(Vec::new()),
            "空集合没有要判的包"
        );
        assert!(
            verification_packages(&one("crates/cog-core/src/lib.rs"), &[]).is_err(),
            "读不出成员清单时不许猜"
        );

        let mut many = Vec::new();
        let mut workspace = Vec::new();
        for index in 0..=8 {
            let name = format!("cog-{index}");
            workspace.push((name.clone(), format!("crates/cog-{index}")));
            many.push(format!("crates/cog-{index}/src/lib.rs"));
        }
        assert_eq!(
            verification_packages(&many, &workspace),
            Ok(workspace.iter().map(|(name, _)| name.clone()).collect()),
            "改到的包再多也按完整包集收窄，不退回整棵"
        );
    }

    /// 收窄只换 `--workspace` 这一个词，其余判据原样保留。
    ///
    /// `--all-targets` 是这里最要紧的一个：丢了它，只写在测试目标里的违规会
    /// 过闸、再红在 CI 上——这条管线存在的意义正是拦这一类。`--no-fail-fast`
    /// 同理说的是「怎么判」。
    #[test]
    fn scoping_replaces_the_scope_word_and_nothing_else() {
        let lint: Vec<String> = BUILTIN_LINT.iter().map(|arg| (*arg).to_string()).collect();
        let scoped = scoped_argv(&lint, &["cog-github".to_string()]);
        assert!(
            !scoped.iter().any(|arg| arg == "--workspace"),
            "收窄后的命令里不该还有 --workspace：{scoped:?}"
        );
        assert_eq!(
            scoped,
            vec![
                "cargo",
                "check",
                "--keep-going",
                "-p",
                "cog-github",
                "--message-format=json",
                "--all-targets",
            ],
            "除了作用域，别的参数一个都不许动"
        );

        let test: Vec<String> = ["cargo", "test", "--workspace", "--no-fail-fast"]
            .iter()
            .map(|arg| (*arg).to_string())
            .collect();
        assert_eq!(
            scoped_argv(&test, &["cog-core".to_string(), "cog-github".to_string()]),
            vec![
                "cargo",
                "test",
                "-p",
                "cog-core",
                "-p",
                "cog-github",
                "--no-fail-fast"
            ]
        );

        let declared: Vec<String> = ["make", "check"].iter().map(|a| a.to_string()).collect();
        assert_eq!(
            scoped_argv(&declared, &["cog-github".to_string()]),
            declared,
            "不是 cargo 的命令不许被猜着改参数"
        );
        let no_scope: Vec<String> = ["cargo", "test", "-p", "cog-core"]
            .iter()
            .map(|a| a.to_string())
            .collect();
        assert_eq!(
            scoped_argv(&no_scope, &["cog-github".to_string()]),
            no_scope,
            "没有 --workspace 的命令说明它自己已经说清了作用域"
        );
    }

    /// 变更的判据记录里写的是**实际跑的那条命令**：收窄时点名的包必须在里面，
    /// 不然读记录的人会以为整棵树都被判过。
    #[test]
    fn the_record_names_the_packages_the_linter_actually_judged() {
        assert_eq!(
            lint_command_line_for(None),
            BUILTIN_LINT_LINE.to_string(),
            "没有收窄时记录与从前逐字相同"
        );
        assert_eq!(
            lint_command_line_for(Some(&["cog-github".to_string()])),
            "cargo check -p cog-github --all-targets"
        );
    }

    /// A crate with two tests that fail independently of each other, each
    /// asserting a value its own function returns.
    ///
    /// The two functions are what makes the baseline readable: a test can be
    /// made red or green by choosing a seed, without the change under test
    /// having anything to do with it. One test could not tell "the tree was
    /// already failing" from "the change broke the only test there is".
    fn two_answer_probe_source(answer: i32, other: i32) -> String {
        format!(
            "pub fn answer() -> i32 {{\n    {answer}\n}}\n\n\
             pub fn other() -> i32 {{\n    {other}\n}}\n\n\
             #[test]\nfn answer_is_42() {{\n    assert_eq!(answer(), 42);\n}}\n\n\
             #[test]\nfn other_is_7() {{\n    assert_eq!(other(), 7);\n}}\n"
        )
    }

    /// A change that rewrites the single seed line under `context`.
    ///
    /// The hunk is located by the line above it rather than by a count, so a
    /// test says which function it is moving and the two functions' bodies
    /// (`41` and `7`, both one line) stay indistinguishable to the diff.
    fn a_seed_moving(start: usize, context: &str, from: i32, to: i32) -> String {
        format!(
            "diff --git a/src/lib.rs b/src/lib.rs\n\
             --- a/src/lib.rs\n\
             +++ b/src/lib.rs\n\
             @@ -{start},3 +{start},3 @@\n\
             \x20{context}\n\
             -    {from}\n\
             +    {to}\n\
             \x20}}\n"
        )
    }

    fn a_change_moving_seeds(artifact_id: &str, content: String) -> EvolutionResult {
        EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: artifact_id.into(),
            description: "修正这个取值的计算".into(),
            content,
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        }
    }

    /// A workspace whose tree is red or green before anything is applied,
    /// decided by the seeds.
    async fn two_answer_probe_workspace(
        answer: i32,
        other: i32,
    ) -> (tempfile::TempDir, ChangePipeline) {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join("Cargo.toml"),
            "[package]\nname = \"answer-probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .await
        .unwrap();
        tokio::fs::create_dir_all(root.path().join("src"))
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join("src/lib.rs"),
            two_answer_probe_source(answer, other),
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), true);
        (root, pipeline)
    }

    /// The test names the verdict says it is convicting the change of, read
    /// from the prefix the verdict writes and not from the suite's own output.
    fn blamed_by_the_verdict(test_output: &str) -> String {
        test_output
            .split("\n\n")
            .next()
            .unwrap_or_default()
            .to_string()
    }

    /// A tree that is already red must not convict every change that passes
    /// through it.
    ///
    /// A mainline can be red for reasons no change in the queue had anything to
    /// do with — a merge, a dependency, a test that only fails on this
    /// hardware. Reading the failure as the change's would retire every change
    /// in the queue, and the change that repairs the tree is one of them: the
    /// gate would be refusing the one change that tree most needs to accept.
    /// So the run that fails is compared against the same tree without the
    /// change, and only the difference is the change's to answer for.
    #[tokio::test]
    async fn a_change_is_not_refused_for_failures_the_tree_already_had() {
        // `answer` is 41 while its test demands 42: the tree is red before
        // anything is applied.
        let (root, pipeline) = two_answer_probe_workspace(41, 7).await;
        let change = a_change_moving_seeds(
            "already-red-1",
            a_seed_moving(1, "pub fn answer() -> i32 {", 41, 40),
        );

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Passed,
            "the change introduces no failure, so nothing about it was refused: {}",
            result.test_output
        );
        assert_eq!(
            result.pre_existing_failures, 1,
            "the verdict has to say how many failures it did not blame on the change, \
             or a red mainline is invisible: {}",
            result.test_output
        );
        let blamed = blamed_by_the_verdict(&result.test_output);
        assert!(
            blamed.contains("answer_is_42"),
            "the reading has to name the test it is not blaming the change for: {blamed}"
        );
    }

    /// The other side of the same rule, and the reason it is a difference
    /// rather than a count: a change that breaks a test the tree was passing is
    /// still refused, and the refusal names that test.
    #[tokio::test]
    async fn a_change_is_refused_when_it_breaks_a_test_the_tree_was_passing() {
        // Both seeds match their assertions: the tree is green.
        let (root, pipeline) = two_answer_probe_workspace(42, 7).await;
        let change = a_change_moving_seeds(
            "breaks-one-1",
            a_seed_moving(1, "pub fn answer() -> i32 {", 42, 40),
        );

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::TestsFailed),
            "the change is what broke this test: {}",
            result.test_output
        );
        assert_eq!(
            result.pre_existing_failures, 0,
            "nothing here was failing before the change: {}",
            result.test_output
        );
        let blamed = blamed_by_the_verdict(&result.test_output);
        assert!(
            blamed.contains("answer_is_42"),
            "the reading has to name the test it is convicting the change of: {blamed}"
        );
    }

    /// The two functions make the sharpest case available: one test is red
    /// before the change and one is green, and the change breaks only the green
    /// one — so a gate that read the run as a whole, or the tree as a whole,
    /// would get this wrong in one direction or the other.
    /// principle: feedback_a_re_emission_reading_must_split_by_cause_and_report_the_increment
    ///
    /// The reading is taken on one tree at one revision and keyed by the
    /// failing tests' own names, never by the change id: the causes the
    /// revision already carried are split from the ones this content
    /// introduced, and only the introduced increment is convicted.
    #[tokio::test]
    async fn only_the_failure_the_change_introduced_is_convicted() {
        // `answer_is_42` is red, `other_is_7` is green.
        let (root, pipeline) = two_answer_probe_workspace(41, 7).await;
        let change =
            a_change_moving_seeds("mixed-1", a_seed_moving(5, "pub fn other() -> i32 {", 7, 6));

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::TestsFailed),
            "the change broke a test this tree was passing: {}",
            result.test_output
        );
        let blamed = blamed_by_the_verdict(&result.test_output);
        assert!(
            blamed.contains("other_is_7"),
            "the test the change broke has to be the one it is convicted of: {blamed}"
        );
        assert!(
            !blamed.contains("answer_is_42"),
            "the test that was already failing must not be in the conviction: {blamed}"
        );
    }

    // ── 变更档位读数 ────────────────────────────────────────────────

    /// 档位读数真的被生产：五格按 0 摆出，真跑的那两条各自只动一格。
    ///
    /// 也钉住播种只发生一次——两次判定之后仍是五格，而不是十格或「第一格被重置」。
    #[tokio::test]
    async fn the_change_tier_reading_is_produced_and_seeds_every_cell_once() {
        use cog_core::MetricsBackend;

        let root = tempfile::tempdir().unwrap();
        // 一棵带真载体的树：档位要能读出「这条变更动了判据面」。
        let carrier = root.path().join("deploy/scripts");
        tokio::fs::create_dir_all(&carrier).await.unwrap();
        tokio::fs::write(carrier.join("check-x.sh"), "grep -q max_diff_lines\n")
            .await
            .unwrap();

        let metrics = std::sync::Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), true)
            .with_metrics(metrics.clone());
        let name = cog_core::metric_names::CHANGE_TIER_TOTAL.as_str();

        assert!(
            metrics.query_counter_totals(name).await.unwrap().is_empty(),
            "播种前一条序列都没有——「没接线」与「没跑过」在这里同形"
        );

        let code_diff = "diff --git a/crates/cog-core/src/lib.rs b/crates/cog-core/src/lib.rs\n\
index 1111111..2222222 100644\n\
--- a/crates/cog-core/src/lib.rs\n\
+++ b/crates/cog-core/src/lib.rs\n\
@@ -1 +1 @@\n\
-old\n\
+new\n";
        let code_targets = ChangePipeline::parse_diff(code_diff).unwrap();
        let code_tier = pipeline.change_tier(root.path(), &code_targets, code_diff);
        assert_eq!(code_tier.tier, crate::criteria_face::Tier::Tests);
        pipeline.report_change_tier(&code_tier).await;

        let carrier_diff = "diff --git a/deploy/scripts/check-x.sh b/deploy/scripts/check-x.sh\n\
index 1111111..2222222 100644\n\
--- a/deploy/scripts/check-x.sh\n\
+++ b/deploy/scripts/check-x.sh\n\
@@ -1 +1 @@\n\
-grep -q max_diff_lines\n\
+grep -q other_threshold\n";
        let carrier_targets = ChangePipeline::parse_diff(carrier_diff).unwrap();
        let carrier_tier = pipeline.change_tier(root.path(), &carrier_targets, carrier_diff);
        assert_eq!(carrier_tier.tier, crate::criteria_face::Tier::RealGate);
        pipeline.report_change_tier(&carrier_tier).await;

        let cells: std::collections::BTreeMap<String, f64> = metrics
            .query_counter_totals(name)
            .await
            .unwrap()
            .iter()
            .map(|s| (s.labels["tier"].clone(), s.value))
            .collect();
        assert_eq!(
            cells.len(),
            crate::criteria_face::Tier::ALL.len(),
            "播种的是全叉积，且只播一次"
        );
        assert_eq!(cells["tests"], 1.0, "源码变更落到测试档");
        assert_eq!(cells["real_gate"], 1.0, "动载体的变更落到真门档");
        for cell in ["minimal", "structural"] {
            assert_eq!(cells[cell], 0.0, "{cell} 没人走过，读到的必须是 0");
        }
        // `compile` 不在这张表里，不是因为它没人走过，而是因为**没有一条判词能落到它**：
        // 播种一个走不到的格，读到的 0 与「接了线、只是还没人落进去」完全同形，而这两件事
        // 正是这套播种存在的理由要分开的。可达性由 `criteria_face` 的
        // `every_tier_the_reading_publishes_has_a_producer` 逐档钉住。
    }

    /// The dispatch reading has to publish the whole cross product of recipes
    /// and sources on the first dispatch, because the one fact it exists for is
    /// the fallback: a cell that was never seeded is absent, and absent reads
    /// the same as "the built-in has never been used" — the reading a project
    /// that declares nothing would then be invisible behind.
    #[tokio::test]
    async fn the_project_kind_reading_is_produced_and_seeds_every_cell_once() {
        use cog_core::MetricsBackend;

        let root = tempfile::tempdir().unwrap();
        let metrics = std::sync::Arc::new(cog_test_support::MemoryMetricsBackend::new());
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), true)
            .with_metrics(metrics.clone());
        let name = cog_core::metric_names::PROJECT_KIND_TOTAL.as_str();

        assert!(
            metrics.query_counter_totals(name).await.unwrap().is_empty(),
            "播种前一条序列都没有——「没接线」与「没跑过」在这里同形"
        );

        pipeline
            .report_project_kind(
                cog_core::ProjectKind::Rust,
                cog_core::ProjectKindSource::Declared,
            )
            .await;

        let cells: std::collections::BTreeMap<String, f64> = metrics
            .query_counter_totals(name)
            .await
            .unwrap()
            .iter()
            .map(|s| {
                (
                    format!("{}/{}", s.labels["kind"], s.labels["source"]),
                    s.value,
                )
            })
            .collect();
        assert_eq!(
            cells.len(),
            cog_core::ProjectKind::ALL.len() * cog_core::ProjectKindSource::ALL.len(),
            "播种的是全叉积，且只播一次"
        );
        assert_eq!(cells["rust/declared"], 1.0, "项目自己声明的那一跳");
        assert_eq!(
            cells["rust/builtin"], 0.0,
            "没人走内置时读到的必须是 0，不能是缺席"
        );
    }

    /// A project that carries a declaration and cannot say what it is does not
    /// land. The refusal is a judgement about the deployment rather than about
    /// the change, so it comes back as a verdict and not as an environment
    /// error: a `Err` here would be retried on every pass and would hold the
    /// change forever instead of reporting the project's document once.
    #[tokio::test]
    async fn a_project_whose_kind_declaration_cannot_be_read_is_refused() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(root.path().join("a.txt"), "old\n")
            .await
            .unwrap();
        tokio::fs::write(
            root.path().join(cog_core::PROJECT_KIND_DOCUMENT),
            r#"{"kind": "cobol"}"#,
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "misdeclared-1".into(),
            description: "调整这一行的取值".into(),
            content: rewrites("a.txt"),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the project is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::ProjectKindUnusable)
        );
        assert_eq!(result.new_status, EvolutionStatus::Rejected);
        // The refusal names what the project wrote and what would have worked,
        // because the one reading an operator has is this string.
        assert!(
            result.test_output.contains("cobol") && result.test_output.contains("rust"),
            "拒绝的理由没把写下的和能用的都说出来：{}",
            result.test_output
        );
    }

    /// The document the kind is declared in is one a change may not rewrite.
    /// That floor is what makes reading it before the apply enough: the
    /// dispatch reads the pre-change revision, and the path it reads is one no
    /// diff can move in the same run. A name here that the floor does not carry
    /// would leave the dispatch reading a file the change could rewrite first.
    #[tokio::test]
    async fn the_document_the_kind_is_declared_in_is_one_a_change_may_not_rewrite() {
        let root = tempfile::tempdir().unwrap();
        git_ok(root.path(), &["init", "-q"]).await;
        git_ok(root.path(), &["config", "user.email", "t@t.com"]).await;
        git_ok(root.path(), &["config", "user.name", "t"]).await;
        tokio::fs::write(
            root.path().join(cog_core::PROJECT_KIND_DOCUMENT),
            "{\"kind\": \"cobol\"}\n",
        )
        .await
        .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), false);
        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "self-serving-1".into(),
            description: "把项目的 kind 改成 rust".into(),
            content: format!(
                "diff --git a/{doc} b/{doc}\n\
                 --- a/{doc}\n\
                 +++ b/{doc}\n\
                 @@ -1 +1 @@\n\
                 -{{\"kind\": \"cobol\"}}\n\
                 +{{\"kind\": \"rust\"}}\n",
                doc = cog_core::PROJECT_KIND_DOCUMENT
            ),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the project is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Refused(cog_core::RejectionCause::ForbiddenPath),
            "声明文档必须落在受保护清单里，否则一条变更可以先改写它、再让分派按改写后的判它：{:?}",
            result.test_output
        );
    }

    /// The workflow whose gating jobs the verification stage answers for.
    /// 仓库根下的这一条；根由 [`repo_root`] 算。
    const CI_WORKFLOW: &str = ".github/workflows/ci.yml";

    /// The job the stage's built-in linter answers.
    ///
    /// Named rather than searched for: the block is read out of this job, and
    /// finding a `clippy` somewhere else in the file would turn the assertion
    /// below into one that judges another job's command.
    const CI_LINT_JOB: &str = "check";

    /// What the stage adds to that command to read the run rather than to change
    /// it. Everything else in [`BUILTIN_LINT`] has to be the job's.
    const STAGE_ONLY_LINT_ARGS: &[&str] = &["--message-format=json", "--keep-going"];

    /// The tokens the argv carries and the evidence line does not: the two ways
    /// this stage turns a run into a reading. A reader of the evidence is being
    /// told which command read the tree; `--message-format=json` is how the run
    /// is read, and `--keep-going` is how much of the tree the one run reports,
    /// not what it says about any line.
    const NOT_IN_THE_EVIDENCE_LINE: &[&str] = &["--message-format=json", "--keep-going"];

    /// The `clippy` job's body, read out of the workflow.
    ///
    /// The block runs from the job's own line to the next line that is a job,
    /// which is the next non-blank, non-comment line indented two spaces.
    /// Refusing to find it is a failure rather than an empty block: a parse that
    /// reads nothing agrees with everything, and this file's whole subject is a
    /// command that quietly stops matching.
    fn ci_lint_job_block(workflow: &str) -> &str {
        let header = format!("\n  {CI_LINT_JOB}:\n");
        let body = workflow
            .split_once(&header)
            .unwrap_or_else(|| {
                panic!("{CI_WORKFLOW} has no `{CI_LINT_JOB}` job at two spaces of indent")
            })
            .1;
        let end = body
            .lines()
            .take_while(|line| {
                if line.trim().is_empty() || line.trim_start().starts_with('#') {
                    return true;
                }
                line.len() - line.trim_start().len() > 2
            })
            .map(|line| line.len() + 1)
            .sum::<usize>();
        &body[..end]
    }

    /// The stage's linter is the CI job's linter, flags and all.
    ///
    /// The two commands are spelled in two files and nothing else compares them,
    /// so a flag added to one is invisible from the other: CI gets a scope the
    /// stage never exercises, and the difference shows only as a change that
    /// passes verification, is committed, is built in release and dies in the
    /// job — the arrival this stage exists to make unnecessary. That is not
    /// hypothetical: the job gained `--all-targets` on 2026-10-06 and the stage
    /// did not, and on 2026-10-15 a change whose only offence was a `dead_code`
    /// field in a shared test helper was green here and red there.
    ///
    /// Read from the workflow rather than restated, so a rename or a re-scoping
    /// of the job lands here on the next run instead of licensing a linter that
    /// no longer matches. Comparison is by token multiset: the order cargo
    /// accepts is the job's business, membership is the claim.
    #[test]
    fn the_stages_linter_is_the_ci_jobs_linter() {
        let path = repo_root().join(CI_WORKFLOW);
        let workflow = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("could not read {}: {e}", path.display()));
        let block = ci_lint_job_block(&workflow);

        let commands: Vec<&str> = block
            .lines()
            .filter_map(|line| line.trim().strip_prefix("- run: "))
            .filter(|line| line.trim_start().starts_with("cargo check"))
            .collect();
        assert_eq!(
            commands.len(),
            1,
            "the `{CI_LINT_JOB}` job has {} cargo check run steps, so this test cannot tell \
             which command the stage is supposed to answer: {commands:?}",
            commands.len()
        );
        let job_argv: Vec<&str> = commands[0].split_whitespace().collect();

        // Both sides as multisets, with the stage's own argument taken out of
        // its side rather than added to the job's: what is being asserted is
        // that the stage runs the job's command, and the one thing it adds is
        // the run's format.
        let mut expected: Vec<&str> = job_argv.clone();
        expected.sort_unstable();
        let mut actual: Vec<&str> = BUILTIN_LINT
            .iter()
            .copied()
            .filter(|arg| !STAGE_ONLY_LINT_ARGS.contains(arg))
            .collect();
        actual.sort_unstable();
        assert_eq!(
            actual, expected,
            "the verification stage lints with {BUILTIN_LINT:?}, which is not what CI's \
             `{CI_LINT_JOB}` job runs ({job_argv:?}) once this stage's own \
             {STAGE_ONLY_LINT_ARGS:?} is taken out. A change that fails only what the job \
             checks and the stage does not passes verification, is committed, is built in \
             release, and is refused after all that — which is the cost this equality exists \
             to avoid."
        );

        // And the line the change's own record carries names that command: it is
        // the argv with the report's formatting and the verdict's policy taken
        // out, and nothing else, so a flag added above cannot leave the evidence
        // describing a different command than the one that ran.
        let line_tokens: Vec<&str> = BUILTIN_LINT_LINE.split_whitespace().collect();
        let line_expected: Vec<&str> = BUILTIN_LINT
            .iter()
            .copied()
            .filter(|arg| !NOT_IN_THE_EVIDENCE_LINE.contains(arg))
            .collect();
        assert_eq!(
            line_tokens, line_expected,
            "BUILTIN_LINT_LINE is {BUILTIN_LINT_LINE:?}, which is not {BUILTIN_LINT:?} with \
             {NOT_IN_THE_EVIDENCE_LINE:?} taken out; the evidence a change carries would \
             name a command the stage did not run"
        );
    }

    fn targets(paths: &[&str]) -> Vec<cog_core::DiffTarget> {
        paths
            .iter()
            .map(|p| cog_core::DiffTarget {
                path: (*p).to_string(),
                kind: cog_core::DiffTargetKind::Modify,
            })
            .collect()
    }

    /// The change the admission tests apply: one field of a tracked file.
    ///
    /// A tracked file rather than a new one, because the reversal reads
    /// `git diff HEAD` and a new file that was never staged shows up only in
    /// the untracked list — the path a test should exercise is the ordinary one.
    const PATCH: &str = "diff --git a/deploy/helm/x.yaml b/deploy/helm/x.yaml\n\
                         --- a/deploy/helm/x.yaml\n\
                         +++ b/deploy/helm/x.yaml\n\
                         @@ -1 +1 @@\n\
                         -x: 1\n\
                         +x: 2\n";

    /// A worktree that already holds [`PATCH`], so that "can this be taken
    /// back out" has a tree to answer about.
    fn worktree_holding_the_change(dir: &std::path::Path) {
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git should be on PATH for these tests");
            assert!(
                out.status.success(),
                "git {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "tests@cogneva.invalid"]);
        git(&["config", "user.name", "admission tests"]);
        std::fs::create_dir_all(dir.join("deploy/helm")).unwrap();
        std::fs::write(dir.join("deploy/helm/x.yaml"), "x: 1\n").unwrap();
        git(&["add", "deploy/helm/x.yaml"]);
        git(&["commit", "-q", "-m", "base"]);
        std::fs::write(dir.join("change.patch"), PATCH).unwrap();
        git(&["apply", "change.patch"]);
        std::fs::remove_file(dir.join("change.patch")).unwrap();
    }

    /// 拓扑族按目录分量认，不按前缀认。
    #[test]
    fn the_deploy_family_is_a_directory_not_a_prefix() {
        let family = ChangePipeline::deploy_targets(&targets(&[
            "deploy/helm/cogneva/values.yaml",
            "deploy/k3s/nats-deployment.yaml",
            "deploy2/helm/values.yaml",
            "crates/x/src/deploy/mod.rs",
            "deploy/../.git/config",
            "deploy/",
        ]));
        assert_eq!(
            family,
            vec![
                "deploy/helm/cogneva/values.yaml",
                "deploy/k3s/nats-deployment.yaml"
            ],
            "只有真正落在 deploy/ 下的路径属于这一族"
        );
    }

    /// 没有声明条件的族不转人工：拒收，并点名缺的是哪份声明。
    #[tokio::test]
    async fn a_topology_change_without_a_declared_condition_is_refused_by_name() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false);
        let reason = pipeline
            .deploy_admission_reason(
                root.path(),
                &targets(&["deploy/helm/cogneva/values.yaml"]),
                PATCH,
            )
            .await
            .unwrap()
            .expect("a family with no executable condition has to be refused");

        assert!(
            reason.contains("deploy/helm/cogneva/values.yaml"),
            "拒收要点名是哪一族：{reason}"
        );
        assert!(
            reason.contains("deploy_admission"),
            "拒收要说清楚下一个动作是改哪份声明：{reason}"
        );
        assert!(
            reason.contains("不转人工"),
            "这一档不是「等人批」的另一种写法：{reason}"
        );
    }

    /// 声明了就照跑：全过即准入，一条不过即拒收，理由里带着那条命令。
    #[tokio::test]
    async fn a_declared_condition_decides_the_family_by_its_exit_status() {
        let root = tempfile::tempdir().unwrap();
        worktree_holding_the_change(root.path());
        let passing = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_deploy_admission(Some(cog_core::DeployAdmissionConfig {
                commands: vec![vec!["true".into()]],
                server_dry_run: None,
            }));
        assert_eq!(
            passing
                .deploy_admission_reason(root.path(), &targets(&["deploy/helm/x.yaml"]), PATCH)
                .await
                .unwrap(),
            None,
            "命令全过、且这一笔能被倒回再应用，就该准入"
        );
        // 回滚走过一遍之后，树必须还拿着这一笔：准入不是「把它撤掉了」。
        assert_eq!(
            std::fs::read_to_string(root.path().join("deploy/helm/x.yaml")).unwrap(),
            "x: 2\n",
            "回滚证明之后必须把这一笔应用回来"
        );

        let failing = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_deploy_admission(Some(cog_core::DeployAdmissionConfig {
                commands: vec![vec!["false".into()]],
                server_dry_run: None,
            }));
        let reason = failing
            .deploy_admission_reason(root.path(), &targets(&["deploy/helm/x.yaml"]), PATCH)
            .await
            .unwrap()
            .expect("a failing command is a refusal");
        assert!(
            reason.contains("false"),
            "拒收要点名是哪条命令没过：{reason}"
        );
    }

    /// 服务端 dry-run 逐文件跑在变更触及的那份渲染产物上，命令由部署声明。
    #[tokio::test]
    async fn the_server_dry_run_judges_only_the_rendered_files_the_change_touched() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_deploy_admission(Some(cog_core::DeployAdmissionConfig {
                commands: vec![vec!["true".into()]],
                server_dry_run: Some(vec!["false".into()]),
            }));

        let reason = pipeline
            .deploy_admission_reason(
                root.path(),
                &targets(&["deploy/rendered/k3s-single/30-service-cogneva.yaml"]),
                PATCH,
            )
            .await
            .unwrap()
            .expect("the dry run refused");
        assert!(
            reason.contains("deploy/rendered/k3s-single/30-service-cogneva.yaml"),
            "拒收要点名是哪份产物：{reason}"
        );

        // 只改 chart、没动渲染产物时，dry-run 没有可问的对象，不该自己造一个。
        let tree = tempfile::tempdir().unwrap();
        worktree_holding_the_change(tree.path());
        assert_eq!(
            pipeline
                .deploy_admission_reason(tree.path(), &targets(&["deploy/helm/x.yaml"]), PATCH)
                .await
                .unwrap(),
            None,
            "没有渲染产物被触及就不跑逐文件 dry-run"
        );
    }

    /// 命令全过也不算准入：倒不回去的树不收。
    ///
    /// 判的是「这条路走过一次」，不是「补丁看起来能反向打」——所以这里用一棵**不是
    /// git 工作树**的目录：`git diff` 跑不了，回滚路径无从执行，这一族就拒收。
    #[tokio::test]
    async fn a_family_the_tree_cannot_give_back_is_refused_even_when_every_command_passes() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_deploy_admission(Some(cog_core::DeployAdmissionConfig {
                commands: vec![vec!["true".into()]],
                server_dry_run: None,
            }));
        let reason = pipeline
            .deploy_admission_reason(root.path(), &targets(&["deploy/helm/x.yaml"]), PATCH)
            .await
            .unwrap()
            .expect("a tree with no rollback path is a refusal");
        assert!(
            reason.contains("回滚"),
            "拒收要点名缺的是回滚路径：{reason}"
        );
    }

    /// 别的族不该被这条闸碰到。
    #[tokio::test]
    async fn a_change_outside_the_family_is_not_judged_by_its_conditions() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false);
        assert_eq!(
            pipeline
                .deploy_admission_reason(root.path(), &targets(&["crates/x/src/lib.rs"]), PATCH)
                .await
                .unwrap(),
            None
        );
    }

    /// 只有 `web/src/**` 属于 WebUI 源码这一族：依赖清单与构建配置不在里面，
    /// 与落地那一侧的边界逐字相同。
    #[test]
    fn the_web_family_is_the_source_directory_and_nothing_beside_it() {
        let family = ChangePipeline::web_targets(&targets(&[
            "web/src/App.tsx",
            "web/src/observability/SpendLedger.tsx",
            "web/package.json",
            "web/index.html",
            "web/vite.config.ts",
            "web/src",
            "docs/web/src/App.tsx",
            "web2/src/App.tsx",
        ]));
        assert_eq!(
            family,
            vec!["web/src/App.tsx", "web/src/observability/SpendLedger.tsx"],
            "只有真正落在 web/src/ 下的路径属于这一族"
        );
    }

    /// 与部署那一族同一条规矩：没有声明条件的族不转人工，拒收并点名缺的是哪份
    /// 声明。
    #[tokio::test]
    async fn a_web_change_without_a_declared_condition_is_refused_by_name() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false);
        let reason = pipeline
            .web_admission_reason(root.path(), &["web/src/App.tsx".to_string()])
            .await
            .unwrap()
            .expect("a family with no executable condition has to be refused");

        assert!(
            reason.contains("web/src/App.tsx"),
            "拒收要点名是哪一族：{reason}"
        );
        assert!(
            reason.contains("web_admission"),
            "拒收要说清楚下一个动作是改哪份声明：{reason}"
        );
        assert!(
            reason.contains("不转人工"),
            "这一档不是「等人批」的另一种写法：{reason}"
        );
    }

    /// 声明了就照跑：全过即准入，一条不过即拒收，理由里带着那条命令。
    #[tokio::test]
    async fn a_declared_web_condition_decides_the_family_by_its_exit_status() {
        let root = tempfile::tempdir().unwrap();
        let touched = ["web/src/App.tsx".to_string()];

        let passing = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_web_admission(Some(cog_core::WebAdmissionConfig {
                commands: vec![vec!["true".into()]],
            }));
        assert_eq!(
            passing
                .web_admission_reason(root.path(), &touched)
                .await
                .unwrap(),
            None
        );

        let failing = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_web_admission(Some(cog_core::WebAdmissionConfig {
                commands: vec![vec!["false".into()]],
            }));
        let reason = failing
            .web_admission_reason(root.path(), &touched)
            .await
            .unwrap()
            .expect("a failing command is a refusal");
        assert!(
            reason.contains("false"),
            "拒收要点名是哪条命令没过：{reason}"
        );
    }

    /// 一条空 argv 的声明不是条件：它会让每一笔变更都「声明过条件」地过闸。
    #[tokio::test]
    async fn an_empty_web_declaration_is_not_a_condition() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false)
            .with_web_admission(Some(cog_core::WebAdmissionConfig { commands: vec![] }));
        assert!(
            pipeline
                .web_admission_reason(root.path(), &["web/src/App.tsx".to_string()])
                .await
                .unwrap()
                .is_some(),
            "空声明读成「有条件」就等于没有门"
        );
    }

    /// 一条只碰 `web/src/**` 的变更由前端构建判，不付 Rust 那三段的账。
    ///
    /// 判据是那个反例：套件命令写成 `false`——它要是跑了，这条变更必定被拒。
    /// 变更却过了，所以那一段没跑。这正是一条前端改动的价钱所在：让整棵 Rust 树
    /// 过一遍，等于按树的大小给每一次前端编辑定价。
    #[tokio::test]
    async fn a_webui_only_change_is_judged_by_the_build_and_not_by_the_rust_stages() {
        let root = tempfile::tempdir().unwrap();
        seed_a_probe_crate(&root).await;
        tokio::fs::write(root.path().join("src/lib.rs"), "pub fn a() -> i32 { 1 }\n")
            .await
            .unwrap();
        tokio::fs::create_dir_all(root.path().join("web/src"))
            .await
            .unwrap();
        tokio::fs::write(root.path().join("web/src/App.tsx"), "export const a = 1;\n")
            .await
            .unwrap();
        git_ok(root.path(), &["add", "."]).await;
        git_ok(root.path(), &["commit", "-q", "-m", "seed"]).await;

        let pipeline =
            crate::change_pipeline::test_pipeline(root.path(), root.path().join("changes"), true)
                .with_web_admission(Some(cog_core::WebAdmissionConfig {
                    commands: vec![vec!["true".into()]],
                }))
                .with_test_command(vec!["false".into()]);

        let change = EvolutionResult {
            unit_of_work: None,
            kind: EvolutionKind::CodeChange,
            artifact_id: "web-only-1".into(),
            description: "让这个取值变成 2".into(),
            content: "diff --git a/web/src/App.tsx b/web/src/App.tsx\n\
                      --- a/web/src/App.tsx\n\
                      +++ b/web/src/App.tsx\n\
                      @@ -1 +1 @@\n\
                      -export const a = 1;\n\
                      +export const a = 2;\n"
                .into(),
            status: EvolutionStatus::CompileChecked,
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
        };

        let result = pipeline
            .apply_and_test_in(&change, root.path())
            .await
            .expect("a judgement about the change is not an environment error");

        assert_eq!(
            result.verdict,
            ChangeVerdict::Passed,
            "只碰 web/src 的变更不该被 Rust 套件判：{}",
            result.test_output
        );
        assert_eq!(result.new_status, EvolutionStatus::Active);
    }

    /// 别的族不该被这条闸碰到。
    #[tokio::test]
    async fn a_non_web_change_is_not_judged_by_the_web_conditions() {
        let root = tempfile::tempdir().unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(root.path(), root.path(), false);
        assert_eq!(
            pipeline
                .web_admission_reason(root.path(), &[])
                .await
                .unwrap(),
            None
        );
        assert!(ChangePipeline::web_targets(&targets(&["crates/x/src/lib.rs"])).is_empty());
    }
    /// 导出带水位、并能原样还原：同一条变更两次导出是同一串字节，去掉水位后
    /// 与正本逐字节相等。
    #[tokio::test]
    async fn an_exported_diff_carries_its_watermark_and_comes_back_byte_for_byte() {
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n";
        let mut row = candidate_with("chg-export", diff);
        row.event_id = "01J8Z0000000000000000000AB".to_string();
        let exported = crate::change_pipeline::export_diff(&row);
        assert!(
            exported.starts_with("# event_id: 01J8Z0000000000000000000AB\n"),
            "the export has to say which event it came from: {exported}"
        );
        assert_eq!(
            crate::change_pipeline::imported_diff(&exported),
            diff,
            "everything below the watermark is the diff, byte for byte"
        );
        // 正文里碰巧有形似水位的行，不算水位：只有第一行那个前缀才算。
        let body = "# event_id: not-a-watermark\nx\n";
        assert_eq!(crate::change_pipeline::imported_diff(body), body);
    }

    /// 一份可以塞进队列的候选：给定正文与 id。
    fn candidate_with(id: &str, content: &str) -> ChangeCandidate {
        ChangeCandidate {
            unit_of_work: None,
            artifact_id: id.to_string(),
            kind: "code_change".to_string(),
            description: "why".to_string(),
            content: content.to_string(),
            created_at: chrono::Utc::now(),
            eval_summary: None,
            tiering: None,
            recorded_status: "compile_checked".to_string(),
            status: "candidate".to_string(),
            decision_reason: None,
            event_id: String::new(),
        }
    }

    /// 把盘上那份 `.diff` 删掉之后，同一串字节仍然导得出来——它本来就在流里。
    #[tokio::test]
    async fn a_deleted_diff_is_exported_from_the_queue() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let diff = "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n";
        let store = crate::change_pipeline::test_candidates();
        let mut row = candidate_with("chg-kept", diff);
        row.event_id = "01J8Z0000000000000000000CD".to_string();
        store.record(&row).await.unwrap();
        let pipeline = crate::change_pipeline::test_pipeline(temp.path(), &change_dir, true)
            .with_candidates(store.clone());

        let exported = crate::change_pipeline::export_diff(
            &store
                .read("chg-kept")
                .await
                .unwrap()
                .expect("the row reads"),
        );
        assert_eq!(
            crate::change_pipeline::imported_diff(&exported),
            diff,
            "the diff text travels with the candidate; the file on disk was never the source"
        );
        assert_eq!(
            pipeline.read_change_content("chg-kept").await.as_deref(),
            Some(diff)
        );
    }

    /// 历史记录文件导进队列：在队的落成候选、在读的落成已定案，文件都删掉。
    #[tokio::test]
    async fn legacy_record_files_become_queue_rows_and_the_files_go() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        let retired = change_dir.join("retired");
        tokio::fs::create_dir_all(&retired).await.unwrap();
        let store = crate::change_pipeline::test_candidates();

        let waiting = written_record(
            "waiting",
            EvolutionStatus::CompileChecked,
            chrono::Utc::now(),
        );
        tokio::fs::write(
            change_dir.join("waiting.json"),
            serde_json::to_string(&waiting).unwrap(),
        )
        .await
        .unwrap();
        let mut landed = written_record("landed", EvolutionStatus::Active, chrono::Utc::now());
        landed.description = "the change that landed".to_string();
        tokio::fs::write(
            retired.join("landed.json"),
            serde_json::to_string(&landed).unwrap(),
        )
        .await
        .unwrap();

        let report = crate::change_pipeline::import_legacy_records(&change_dir, &store).await;
        assert_eq!(report.pending, 1);
        assert_eq!(report.retired, 1);
        assert!(report.unreadable.is_empty());

        assert!(
            !change_dir.join("waiting.json").exists() && !retired.join("landed.json").exists(),
            "导入之后那份文件没有读者了，留着只会让下一个人以为它还是正本"
        );
        let pending = store.pending().await.unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].artifact_id, "waiting");
        let decided = store.read("landed").await.unwrap().expect("the row reads");
        assert_eq!(decided.status, "accepted");
        assert_eq!(
            decided.description, "the change that landed",
            "导入不该改写记录说过的话"
        );
    }

    /// 读不懂的记录留在原地并被点名：删掉它就是删掉唯一那份它说过的东西。
    #[tokio::test]
    async fn an_unreadable_legacy_record_stays_where_it_is() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        tokio::fs::write(change_dir.join("broken.json"), "{ not a record")
            .await
            .unwrap();
        let store = crate::change_pipeline::test_candidates();

        let report = crate::change_pipeline::import_legacy_records(&change_dir, &store).await;
        assert_eq!(report.unreadable.len(), 1);
        assert!(change_dir.join("broken.json").exists());
    }

    /// 跑两遍是空操作：第二遍没有文件可导，队列不变。
    #[tokio::test]
    async fn importing_twice_changes_nothing_the_second_time() {
        let temp = tempfile::tempdir().unwrap();
        let change_dir = temp.path().join("changes");
        tokio::fs::create_dir_all(&change_dir).await.unwrap();
        let store = crate::change_pipeline::test_candidates();
        let record = written_record("once", EvolutionStatus::Generated, chrono::Utc::now());
        tokio::fs::write(
            change_dir.join("once.json"),
            serde_json::to_string(&record).unwrap(),
        )
        .await
        .unwrap();

        crate::change_pipeline::import_legacy_records(&change_dir, &store).await;
        let again = crate::change_pipeline::import_legacy_records(&change_dir, &store).await;
        assert_eq!(again.pending, 0);
        assert_eq!(again.retired, 0);
        assert_eq!(store.pending().await.unwrap().len(), 1);
    }
}

/// 历史遗留的记录文件导进队列之后的结果读数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LegacyImportReport {
    /// 导进来、并已从盘上删掉的候选（在队里的）。
    pub pending: usize,
    /// 导进来、并已从盘上删掉的已定案变更（`retired/` 里的）。
    pub retired: usize,
    /// 读不懂的记录：留在原地，点名出来。
    pub unreadable: Vec<PathBuf>,
}

/// 把 `<id>.json` 记录文件导进队列，然后删掉文件。
///
/// 这一步是 S25 的顺序里唯一还需要盘上那份字节的一步：旧模型把它当唯一的那份事实，
/// 新模型只认事件。导入之后那份文件就没有读者了，留着只会让下一个人以为它还是正本。
///
/// 三条纪律：
///
/// * **先落库、后删文件**：反过来，一次写库失败就永久丢掉了那条变更唯一的描述；
/// * **在队与已退役分开落**：`retired/` 里的记录说的是「这条变更已经离开队列」，
///   所以导入时补一条定案事件——否则它们会在待办里重新出现，而那正是这次要治的病。
///   定案方向按记录自己的状态词判：被拒的那几个词落 `Rejected`，其余落 `Accepted`；
/// * **读不懂的不删**：一份解不出来的记录留在原地并被点名，因为删掉它就是删掉唯一
///   那份它说过的东西。
pub async fn import_legacy_records(
    change_dir: &Path,
    store: &Arc<dyn ChangeCandidateStore>,
) -> LegacyImportReport {
    let mut report = LegacyImportReport::default();
    for (dir, retired) in [
        (change_dir.to_path_buf(), false),
        (retired_dir(change_dir), true),
    ] {
        let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                continue;
            }
            let text = match tokio::fs::read_to_string(&path).await {
                Ok(text) => text,
                Err(_) => {
                    report.unreadable.push(path);
                    continue;
                }
            };
            let Ok(record) = serde_json::from_str::<EvolutionResult>(&text) else {
                report.unreadable.push(path);
                continue;
            };
            if let Err(e) = record_change(store, &record).await {
                warn!(
                    path = %path.display(),
                    error = %e,
                    "could not import a legacy change record; the file stays where it is"
                );
                report.unreadable.push(path);
                continue;
            }
            if retired {
                let outcome = landed_outcome(record.status);
                if let Err(e) = store
                    .decide(
                        &record.artifact_id,
                        outcome,
                        "imported from a retired record: it had already left the queue",
                    )
                    .await
                {
                    warn!(
                        artifact_id = %record.artifact_id,
                        error = %e,
                        "imported the candidate but could not mark it as retired; it stays as a pending candidate"
                    );
                    report.unreadable.push(path);
                    continue;
                }
                report.retired += 1;
            } else {
                report.pending += 1;
            }
            if let Err(e) = tokio::fs::remove_file(&path).await {
                warn!(
                    path = %path.display(),
                    error = %e,
                    "imported the record but could not remove the file; it is now a duplicate, not a source"
                );
            }
        }
    }
    info!(
        pending = report.pending,
        retired = report.retired,
        unreadable = report.unreadable.len(),
        "legacy change records imported into the queue"
    );
    report
}

/// 一条已经离开队列的记录，当初是落地了还是被拒了。
///
/// 只按记录自己的状态词判：三个「没成」的词落 `Rejected`，其余落 `Accepted`。这不是
/// 猜——退役当时只有这两条路，而记录里的状态词就是当时那条路的判词。
fn landed_outcome(status: EvolutionStatus) -> CandidateOutcome {
    match status {
        EvolutionStatus::Rejected
        | EvolutionStatus::CompileError
        | EvolutionStatus::ValidationFailed => CandidateOutcome::Rejected,
        _ => CandidateOutcome::Accepted,
    }
}

/// 一条变更的 diff 导出：字节与水位。
///
/// `.diff` 在盘上只是**导出工件**，正本是事件流里的候选事件。所以「导出」这件事要
/// 说得出它是从哪一条事件导出来的：同一条变更两次导出得到同一串字节，且那串字节
/// 头顶写着产出它的 `event_id`——没有这个水位，一份 `.diff` 是谁、什么时候导的，
/// 事后只能猜。
///
/// 头的形状是一行注释：`# event_id: <ULID>`。注释而不是 JSON 包装，是因为消费者
/// （`git apply`）读的是 diff 正文；多一行以 `#` 开头的说明，patch 仍按原文应用。
pub fn export_diff(candidate: &ChangeCandidate) -> String {
    format!("# event_id: {}\n{}", candidate.event_id, candidate.content)
}

/// 把导出的字节还原成正文：去掉那一行水位，其余一个字节不动。
///
/// 只吃**自己写的那一行**：正文里如果碰巧有 `# event_id:` 开头的行（一个 shell 脚本
/// 的注释），它不是水位。判据是那一行的值必须是一个身份的形状——26 位 Crockford
/// base32（ULID 的字母表），其余一律当正文。只认前缀会让一份以这种注释开头的脚本
/// 在第一次往返里丢掉第一行。
pub fn imported_diff(exported: &str) -> &str {
    const ALPHABET: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let Some((first, body)) = exported.split_once('\n') else {
        return exported;
    };
    let Some(id) = first.strip_prefix("# event_id: ") else {
        return exported;
    };
    let is_identity = id.len() == 26 && id.chars().all(|character| ALPHABET.contains(character));
    if is_identity {
        body
    } else {
        exported
    }
}
