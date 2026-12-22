//! `cogneva ledger status`：读五格任务事实，说还剩几条、每条差什么。
//!
//! 五格的正本是任务本身的一等字段；任务图里读到的就是唯一读面。批次规则是
//! `TaskCells::is_in_batch`，状态由任务结局与差距现算。
//!
//! 任务图工作区由 `COGNEVA_TODO_TASK_GRAPH` 或本机声明文件的 `task-graph:` 行给出；
//! 都没有就报「读不到」并退非零——不回落另一本账。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

/// 「这一批真有这么大」那本读数在哪。名字只写一次：读的人与写的人各拼一遍，
/// 改名时只改一处不会有任何东西红，只让那一侧永远读一个没人写的名字。
const CLOSED_ROUNDS_ENV: &str = "COGNEVA_CLOSED_ROUNDS";

/// 编译账本在哪。垫片写它、`compiled` 与「下一步」都读它——名字只写一次。
const COMPILE_LEDGER_ENV: &str = "COGNEVA_COMPILE_LEDGER";

/// 这一笔是谁做的。读不到就是默认的那个词——它不是权限，是事件上的署名。
const ACTOR_ENV: &str = "COGNEVA_ACTOR";

fn actor() -> String {
    std::env::var(ACTOR_ENV).unwrap_or_else(|_| "worker".to_string())
}

/// 本机声明文件的相对 HOME 路径：任务图工作区从它的 `task-graph:` 行读。
const DECLARATION_REL: &str = ".config/cogneva/todo-ledger";

/// 五格住在任务图的哪个工作区：环境变量优先，其次本机声明的 `task-graph:` 那一行。
pub const TASK_GRAPH_ENV: &str = "COGNEVA_TODO_TASK_GRAPH";

fn declaration_file() -> Option<PathBuf> {
    std::env::var("HOME")
        .ok()
        .map(|home| PathBuf::from(home).join(DECLARATION_REL))
}

pub fn declared_task_graph() -> Option<String> {
    if let Ok(value) = std::env::var(TASK_GRAPH_ENV) {
        let value = value.trim();
        if !value.is_empty() {
            return Some(value.to_string());
        }
    }
    let text = std::fs::read_to_string(declaration_file()?).ok()?;
    text.lines().find_map(|line| {
        let line = line.trim();
        if line == "task-graph" {
            return Some("default".to_string());
        }
        line.strip_prefix("task-graph:")
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .map(str::to_string)
    })
}

/// 五格读出来的样子：判定只认任务图里读到的这一份。
///
/// 过滤是同一条：已落且差距为空的不进批次；写着 `touches: unknown` 的这一轮不排；
/// 已豁免的不进批次；未标触点的不进批次。
pub struct LedgerView {
    /// 打印用：读到的是哪一份（`任务图 <workspace>`）。
    pub origin: String,
    /// 还在批次里的条目。
    pub items: Vec<cog_core::contract::task_cells::TaskCells>,
    /// 到了终态的那些（已落且差距为空）。
    pub reached: HashSet<String>,
    /// 属主豁免的那些（已豁免）：不做、也不再追。
    pub exempt: HashSet<String>,
    /// 每条的触点（差距格尾部的 `｜ touches: …`）。
    pub touches: HashMap<String, Vec<String>>,
    /// 任务图工作区的仓（如能读到）。
    pub round_repo: Option<String>,
}

impl LedgerView {
    /// 任务行读成同一组条目：五格是任务行的投影，不是另一份记录。
    pub fn from_tasks(
        origin: String,
        tasks: &[cog_core::Task],
        round_repo: Option<String>,
    ) -> Self {
        use cog_core::contract::task_cells::LedgerState;
        let mut view = Self {
            origin,
            items: Vec::new(),
            reached: HashSet::new(),
            exempt: HashSet::new(),
            touches: HashMap::new(),
            round_repo,
        };
        for task in tasks {
            if task.input.get("wait_reason").and_then(|v| v.as_str())
                == Some("awaiting_design_doc_projection")
            {
                continue;
            }
            let Some(mut item) = task.cells() else {
                continue;
            };
            let (gap, suffix) = gap_and_touches(&item.gap);
            item.gap = gap;
            let (input_touches, input_unknown) = task_touch_declarations(task);
            let mut declared = touches_of_suffix(&suffix).unwrap_or_default();
            declared.extend(input_touches);
            declared.sort();
            declared.dedup();
            if !declared.is_empty() {
                view.touches.insert(task.id.clone(), declared);
            }
            // 导入把五格的 `已豁免` 写成 Cancelled（任务图没有第二种「做完了以外的
            // 收口」）；这里读回来。`Task::ledger_state` 不这么做：员工页读的是
            // 「做完没有」，撤回的一件没有交付，在那里读成未落。
            if task.status == cog_core::TaskStatus::Cancelled {
                item.state = LedgerState::Exempt;
            }
            match item.state {
                LedgerState::Exempt => {
                    view.exempt.insert(task.id.clone());
                }
                LedgerState::Reached => {
                    view.reached.insert(task.id.clone());
                    if item.gap_is_empty() {
                        continue;
                    }
                }
                LedgerState::Open => {}
            }
            if marks_unknown_touches(&suffix) || input_unknown {
                continue;
            }
            // 定批只收触点明确的条目。未标触点留在任务事实里，但这一轮不进批。
            let explicit = view
                .touches
                .get(&task.id)
                .is_some_and(|paths| !paths.is_empty());
            if item.state != LedgerState::Exempt && !explicit {
                continue;
            }
            view.items.push(item);
        }
        view
    }
}

/// 库连接缺失时的同一句话：点名缺的那一个变量。
///
/// 「这一侧没有库连接」读不出是宿主没有库、变量没设，还是连不上；三种都长成
/// 同一句话，而修法完全不同。把变量名写进判词，读的人才知道该去设哪个。
fn missing_backend_message(workspace: &str) -> String {
    format!(
        "台账已迁进任务图（工作区 {workspace}），但 COGNEVA_DATABASE_URL 未设置或连不上：读不到不是 0 条"
    )
}

/// 读任务图里的五格。读不到与 0 条分开：没有工作区声明、没有库连接都是 `Err`；
/// 库连上了而一条带五格的任务也没有是 `Ok` 的空视图。
pub async fn load_view(backend: Option<&dyn cog_core::StateBackend>) -> Result<LedgerView, String> {
    let Some(workspace) = declared_task_graph() else {
        return Err(
            "台账读不到：本机声明没说它住在任务图的哪个工作区（COGNEVA_TODO_TASK_GRAPH）"
                .to_string(),
        );
    };
    let Some(backend) = backend else {
        return Err(missing_backend_message(&workspace));
    };
    let tasks = backend
        .dag_get_all_tasks(&workspace)
        .await
        .map_err(|e| format!("任务图读不到（工作区 {workspace}）：{e}"))?;
    Ok(LedgerView::from_tasks(
        format!("任务图 {workspace}"),
        &tasks,
        None,
    ))
}

/// 读这一本台账并打印未完成的那几条。
///
/// 退 1 表示「还有没做完的」，退 0 表示整本都到了终态；读不到退 2——三种情况分开，
/// 因为「读不到」与「都做完了」在只看退出码的调用方眼里是同一件事。
pub async fn status(backend: Option<&dyn cog_core::StateBackend>) -> i32 {
    let view = match load_view(backend).await {
        Ok(view) => view,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    let open: Vec<_> = view.items.iter().filter(|i| i.is_in_batch()).collect();
    println!(
        "ledger: {}（{} 条未完成 / {} 条读到）",
        view.origin,
        open.len(),
        view.items.len()
    );
    for item in &open {
        println!("  未完成 {}  {}", item.id, item.gap);
    }
    if open.is_empty() {
        0
    } else {
        1
    }
}

/// `cogneva ledger <action>` 的分派。今天有 `status`、`next`、`open`、`close`、
/// `stop-gate` 与 `compiled`；别的名字点名说没有，不静默成功——一个不认识的子命令
/// 退 0 会被读成「跑过了」。
pub async fn run(
    events: Option<std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    match std::env::args().nth(2).as_deref() {
        Some("status") | None => status(backend).await,
        Some("next") => next(backend).await,
        Some("open") => open(events.as_ref(), backend).await,
        Some("close") => close(events.as_ref(), backend).await,
        Some("stop-gate") => stop_gate(events.as_ref(), backend).await,
        Some("compiled") => compiled(events.as_ref()).await,
        Some(other) => {
            eprintln!("ledger: 不认识的动作 `{other}`（今天有 `status`、`next`、`open [--batch S19,S20]`、`close`、`stop-gate` 与 `compiled`）");
            2
        }
    }
}

fn split_gap_suffix(cell: &str) -> (String, String) {
    if let Some(at) = cell.find('｜') {
        let rest = &cell[at..];
        if rest
            .trim_start_matches('｜')
            .trim_start()
            .starts_with("touches:")
        {
            return (cell[..at].trim().to_string(), rest.to_string());
        }
    }
    (cell.trim().to_string(), String::new())
}

/// The explicit touch declarations a task carries outside the legacy gap
/// suffix: `touches`, `scope`, or the selectors of its observable surfaces.
fn task_touch_declarations(task: &cog_core::Task) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut unknown = false;
    let mut add = |value: &serde_json::Value| match value {
        serde_json::Value::String(text) => {
            let text = text.trim();
            if text.is_empty() {
                return;
            }
            if text.starts_with("unknown") {
                unknown = true;
                return;
            }
            for part in text.split([',', '，']) {
                let part = part.trim();
                if !part.is_empty() {
                    out.push(part.to_string());
                }
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                if let Some(text) = item.as_str() {
                    let text = text.trim();
                    if text.starts_with("unknown") {
                        unknown = true;
                    } else if !text.is_empty() {
                        out.push(text.to_string());
                    }
                }
            }
        }
        _ => {}
    };
    if let Some(value) = task.input.get("touches") {
        add(value);
    }
    if let Some(value) = task.input.get("scope") {
        add(value);
    }
    for surface in task.observable_surfaces() {
        let selector = surface.selector.trim();
        if !selector.is_empty() {
            out.push(selector.to_string());
        }
    }
    (out, unknown)
}

/// 差距格里的触点尾巴：`｜ touches: a.rs, b.rs` 或旧写法 `| touches: …`。
///
/// 两种分隔符都认：导入的旧行里两种写法都有，只认一种会让另一半的触点在任务图这一侧
/// 静默消失——「没写触点」与「写了但读不出」在编辑门上同形。
fn gap_and_touches(cell: &str) -> (String, String) {
    let (gap, suffix) = split_gap_suffix(cell);
    if !suffix.is_empty() {
        return (gap, suffix);
    }
    if let Some(at) = cell.find("| touches:") {
        return (cell[..at].trim().to_string(), cell[at..].to_string());
    }
    (cell.trim().to_string(), String::new())
}

/// `… touches: a.rs, b.rs（注）` 里的路径。`unknown` 是「这一轮不排」，不是触点：
/// 读者要把这两种分开，不然一条不排的待办会被编辑门要求「动到它的触点」。
fn touches_of_suffix(suffix: &str) -> Option<Vec<String>> {
    let at = suffix.find("touches:")?;
    let raw = suffix[at + "touches:".len()..]
        .split('|')
        .next()
        .unwrap_or("")
        .trim();
    if raw.starts_with("unknown") {
        return None;
    }
    let paths: Vec<String> = raw
        .split([',', '，'])
        .map(|p| p.split(['（', '(']).next().unwrap_or("").trim().to_string())
        .filter(|p| !p.is_empty())
        .collect();
    Some(paths)
}

fn marks_unknown_touches(suffix: &str) -> bool {
    suffix
        .find("touches:")
        .map(|at| {
            suffix[at + "touches:".len()..]
                .trim_start()
                .starts_with("unknown")
        })
        .unwrap_or(false)
}

/// `gate` 的三种结局。分三个而不是 `Result<(), String>`：读不到与拒是两件事。
pub enum GateOutcome {
    Allow(String),
    Refuse(String),
    Unreadable(String),
}

/// `cogneva ledger compiled`：编译纪律——这一推的内容，是不是在最后一次编辑之后编过；
/// 这一批编了几次。
///
/// 账本由编译垫片每调用一次记一行（时间、工作树、参数、HEAD、指纹）。判据两条：
/// 涉及的文件里最新的一次修改晚于这棵树上最后一次编译 ⇒ 拒；次数是**读数**不是判据
/// （属主 2026-11-21：红了改到绿，跑几次就记几次）。
///
/// 返回码：0 过、1 拒、3 没判（账本读不到、基线读不出、没有改动——「量不到」不是零次）。
pub async fn compiled(events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>) -> i32 {
    let mut root = std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let mut base = std::env::var("COGNEVA_PUSH_BASE").unwrap_or_else(|_| "origin/main".to_string());
    let mut ledger = std::path::PathBuf::from(
        std::env::var(COMPILE_LEDGER_ENV)
            .unwrap_or_else(|_| format!("{}/.local/state/cogneva/compile-ledger.tsv", home())),
    );
    let args: Vec<String> = std::env::args().skip(3).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--root" if i + 1 < args.len() => {
                root = args[i + 1].clone();
                i += 2;
            }
            "--base" if i + 1 < args.len() => {
                base = args[i + 1].clone();
                i += 2;
            }
            "--ledger" if i + 1 < args.len() => {
                ledger = std::path::PathBuf::from(&args[i + 1]);
                i += 2;
            }
            _ => i += 1,
        }
    }
    let pinned = match events {
        Some(events) => match events.current().await {
            Ok(Some(round)) => (!round.code_rev.trim().is_empty()).then_some(round.code_rev),
            Ok(None) => None,
            Err(e) => {
                eprintln!("ledger: 事件流读不到：{e}");
                return 3;
            }
        },
        None => None,
    };
    judge_compile_discipline(&root, &base, &ledger, pinned.as_deref())
}

/// 垫片记下的那些编译时刻（只这一棵树、只编译类的子命令）。
fn compile_times(
    ledger: &std::path::Path,
    worktree: &str,
) -> Option<Vec<chrono::DateTime<chrono::Utc>>> {
    let text = std::fs::read_to_string(ledger).ok()?;
    let here =
        std::fs::canonicalize(worktree).unwrap_or_else(|_| std::path::PathBuf::from(worktree));
    let mut times = Vec::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 || !is_compile_argv(parts[2]) {
            continue;
        }
        let where_ =
            std::fs::canonicalize(parts[1]).unwrap_or_else(|_| std::path::PathBuf::from(parts[1]));
        if where_ != here {
            continue;
        }
        if let Ok(at) = chrono::DateTime::parse_from_rfc3339(parts[0]) {
            times.push(at.with_timezone(&chrono::Utc));
        }
    }
    times.sort();
    Some(times)
}

/// 这一条 cargo 参数是不是「一次编译」：第一个不是选项的词是 `check`/`build`/`test` 之类。
fn is_compile_argv(argv: &str) -> bool {
    const COUNTS: [&str; 10] = [
        "check", "build", "test", "clippy", "run", "bench", "doc", "nextest", "install", "fix",
    ];
    const SKIPS: [&str; 9] = [
        "fmt",
        "metadata",
        "tree",
        "locate-project",
        "pkgid",
        "vendor",
        "search",
        "login",
        "publish",
    ];
    let sub = argv.split_whitespace().find(|t| !t.starts_with('-'));
    match sub {
        Some(word) if !SKIPS.contains(&word) => COUNTS.contains(&word),
        _ => false,
    }
}

fn judge_compile_discipline(
    root: &str,
    base: &str,
    ledger: &std::path::Path,
    pinned: Option<&str>,
) -> i32 {
    let Some(times) = compile_times(ledger, root) else {
        println!("compile-discipline: 这台机器没有编译账本（未装垫片），这一推没判。");
        return 3;
    };
    if times.is_empty() {
        println!("compile-discipline: 这棵树上没有编译记录，这一推不判。");
        return 0;
    }
    // 基准：这一轮开工时的代码 rev（与另外两道门同一个数），没有就用 `--base`。
    let baseline = pinned
        .map(str::to_string)
        .unwrap_or_else(|| base.to_string());
    let (diff, ok) = git(root, &["diff", "--name-only", &baseline]);
    if !ok {
        eprintln!("compile-discipline: git diff {baseline} 读不出来 —— 这一推没判。");
        return 3;
    }
    let files: Vec<std::path::PathBuf> = diff
        .lines()
        .filter(|l| l.trim().ends_with(".rs"))
        .map(|l| std::path::Path::new(root).join(l.trim()))
        .collect();
    if files.is_empty() {
        println!("compile-discipline: 与基线相比没有改动，这一推不判。");
        return 0;
    }
    let newest = files
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok()?.modified().ok())
        .map(chrono::DateTime::<chrono::Utc>::from)
        .max();
    let last = *times.last().expect("checked non-empty");
    let Some(newest) = newest else {
        println!("compile-discipline: 涉及的文件都读不到修改时间，这一推不判。");
        return 3;
    };
    if newest > last {
        eprintln!(
            "FAIL: 这一推涉及的文件在最后一次编译之后又改过。\n      最新的修改：{}；最后一次编译：{}\n      先把这一批编辑全部做完，再编译一次；这就是「默认全量编辑」的判据。",
            newest.to_rfc3339(),
            last.to_rfc3339()
        );
        return 1;
    }
    // 这一批最早的提交时刻：`<base>..HEAD` 里最大的那一个。
    let (stamps, _) = git(root, &["log", "--format=%ct", &format!("{base}..HEAD")]);
    let first = stamps
        .split_whitespace()
        .filter_map(|s| s.parse::<i64>().ok())
        .max()
        .and_then(|s| chrono::DateTime::<chrono::Utc>::from_timestamp(s, 0))
        .unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC);
    let in_batch = times.iter().filter(|t| **t >= first).count();
    let source = if pinned.is_some() {
        "这一轮的 code_rev"
    } else {
        "基线"
    };
    println!(
        "compile-discipline: 按{source} {} 判；一批 {in_batch} 次编译，最后一次在全部编辑之后。",
        &baseline[..baseline.len().min(12)]
    );
    0
}

/// 当前开着的一轮：只从事件流读。读不到与「没有开着的一轮」分开——前者是
/// `Err`，不能折成 `None`。
async fn current_round_payload(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    _view: &LedgerView,
) -> Result<Option<serde_json::Value>, String> {
    let Some(events) = events else {
        return Err("这一轮只写在事件流上：没有事件流连接".into());
    };
    match events.current().await {
        Ok(Some(round)) => Ok(Some(serde_json::json!({
            "round": round.round,
            "ledger_rev": round.ledger_rev,
            "code_rev": round.code_rev,
            "batch": round.batch,
            "actor": round.actor,
            "opened_at": round.at.to_rfc3339(),
        }))),
        Ok(None) => Ok(None),
        Err(e) => Err(format!("事件流读不到：{e}")),
    }
}

/// `cogneva ledger stop-gate`：收工钩子要的那一问——**现在能不能停**。
///
/// 三态是它自己的协议，不由人挑：0 可以停（没有开着的一轮，或这一轮已做完）、
/// 2 不许停（开着的一轮还有缺口）、3 判不了（书读不出来）。`status` 的裸往返码答不了
/// 这一问：那边「没有轮」与「有缺口」都是非零，按码分支会把「没有轮」读成「没关」。
pub async fn stop_gate(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    let view = match load_view(backend).await {
        Ok(view) => view,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 3;
        }
    };
    let payload = match current_round_payload(events, &view).await {
        Ok(Some(payload)) => payload,
        Ok(None) => return 0,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 3;
        }
    };
    let outcome = gate_verdict_payload(&view, payload);
    let code = stop_exit(&outcome);
    match outcome {
        GateOutcome::Allow(summary) => println!("{summary}"),
        GateOutcome::Refuse(message) => eprintln!("{message}"),
        GateOutcome::Unreadable(message) => eprintln!("ledger: {message}"),
    }
    code
}

/// 收工门的三种结局各退什么。0 可以停、2 不许停、3 判不了——「没有轮」在调用方
/// 更早的一步就退 0 了（那是「可以停」，不是「判不了」）。
fn stop_exit(outcome: &GateOutcome) -> i32 {
    match outcome {
        GateOutcome::Allow(_) => 0,
        GateOutcome::Refuse(_) => 2,
        GateOutcome::Unreadable(_) => 3,
    }
}

fn gate_verdict_payload(view: &LedgerView, payload: serde_json::Value) -> GateOutcome {
    let repo = view.round_repo.clone().unwrap_or_default();
    let batch: Vec<String> = payload
        .get("batch")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    if batch.is_empty() {
        return GateOutcome::Refuse("这一轮的批次是空的：没有一条待办说过要做什么".into());
    }
    let code_rev = payload
        .get("code_rev")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let first_rev = payload
        .get("first_rev")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    // 开门那一刻进批的条目，之后可能被属主豁免：豁免不是交付，但它也不是「这一批
    // 要做完」里的一条。少了这一格，一次属主豁免会让每一推都永远红在「还有未完成
    // 待办」上，而唯一的出路是把豁免写成已落——把没做的事读成一次交付。
    let reached = view.reached.clone();
    let exempt = view.exempt.clone();
    let item_touches = view.touches.clone();

    let tree = std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let mut touched: Vec<String> = match git(&tree, &["diff", "--name-only", &code_rev]) {
        (out, true) => out
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    // 台账仓那一侧也在这一轮里被改：那一侧的改动面同样算「这一批动了什么」。
    if !first_rev.is_empty() {
        if let (out, true) = git(&repo, &["diff", "--name-only", &first_rev]) {
            touched.extend(
                out.lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>(),
            );
        }
    }
    let base = std::env::var("COGNEVA_GATE_BASE").unwrap_or_else(|_| "origin/main".to_string());
    let messages = match git(&tree, &["log", "--format=%B", &format!("{base}..HEAD")]) {
        (out, true) => out,
        _ => return GateOutcome::Unreadable(format!("提交信息读不到（{base}..HEAD）")),
    };
    let bound = closed_batch_bound();
    match judge_gate(
        &batch,
        &reached,
        &exempt,
        &touched,
        &messages,
        &item_touches,
        bound,
    ) {
        Ok(done) => GateOutcome::Allow(format!(
            "ledger: 台账这一批 {} 条（属主豁免 {} 条），这一推 {} 条到了终态。",
            batch.len(),
            batch.iter().filter(|id| exempt.contains(*id)).count(),
            done
        )),
        Err(e) => GateOutcome::Refuse(e),
    }
}

/// 这一推的判词。纯函数：批、到了的那几条、动过的文件、提交信息、每条的触点、
/// 这个宿主收过的最大一批（`None` = 量不到）。
pub fn judge_gate(
    batch: &[String],
    reached: &std::collections::HashSet<String>,
    exempt: &std::collections::HashSet<String>,
    touched: &[String],
    messages: &str,
    item_touches: &std::collections::HashMap<String, Vec<String>>,
    closed_bound: Option<usize>,
) -> Result<usize, String> {
    let done = batch.iter().filter(|id| reached.contains(*id)).count();
    let untouched: Vec<&String> = batch
        .iter()
        .filter(|id| !reached.contains(*id) && !exempt.contains(*id))
        .collect();
    if untouched.is_empty() {
        return Ok(done);
    }
    let splits = splits_of(messages);
    if splits.is_empty() {
        return Err(format!(
            "FAIL: 台账上还有 {} 条未完成待办没做完，提交信息里也没有 \
             `Split: <1-4> — <S 号…> — <理由>`。\n      {}",
            untouched.len(),
            untouched
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ));
    }
    // 点名看**并集**：每一条声明各自豁免它点的那几条，后一笔的窄声明不该把前一
    // 笔的豁免一起取消。
    let declared: std::collections::HashSet<&String> =
        splits.iter().flat_map(|s| s.declared.iter()).collect();
    let unaccounted: Vec<&String> = untouched
        .iter()
        .copied()
        .filter(|id| !declared.contains(id))
        .collect();
    if !unaccounted.is_empty() {
        return Err(format!(
            "FAIL: 这些未完成待办既没做完也没被 `Split:` 点名：{}",
            unaccounted
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("、")
        ));
    }
    // 理由各自再判一次真假：一条早已不成立的旧理由不能永远替人豁免。
    for split in &splits {
        judge_split(split, touched, item_touches, closed_bound)?;
    }
    Ok(done)
}

/// 提交信息里的那一行拆批声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Split {
    pub kind: char,
    pub declared: Vec<String>,
    pub detail: String,
}

/// 从提交信息里读 `Split: <1-4> — <S 号…> — <理由>`；读不到就是没有声明。
pub fn split_of(messages: &str) -> Option<Split> {
    splits_of(messages).into_iter().next()
}

/// 提交信息里的**每一条**拆批声明，按出现顺序（新到旧）。
///
/// 每一条都留下来，因为台账说「拆的理由与它排除的那几条一起进历史」，而推之前每
/// 一条理由都要**再判一次真假**：只认最新一条时，后一笔一个更窄的声明会把更早那
/// 笔的豁免整条盖掉（2026-11-24 实测：一笔只点名 3 条的声明让另一笔点名的 18 条
/// 全部变回「既没做也没点名」）；反过来，只取并集而不判理由，会让一条早已不成立
/// 的旧理由永远替人豁免。
pub fn splits_of(messages: &str) -> Vec<Split> {
    let mut out = Vec::new();
    for line in messages.lines() {
        let rest = match line.trim().strip_prefix("Split:") {
            Some(r) => r.trim(),
            None => continue,
        };
        let mut parts = rest.splitn(3, '—');
        let Some(kind) = parts.next().map(|k| k.trim()).filter(|k| !k.is_empty()) else {
            continue;
        };
        let Some(declared_raw) = parts.next() else {
            continue;
        };
        let detail = parts.next().unwrap_or("").trim().to_string();
        let declared: Vec<String> = declared_raw
            .split(|c: char| c == ',' || c == '，' || c.is_whitespace())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        out.push(Split {
            kind: kind.chars().next().unwrap_or('?'),
            declared,
            detail,
        });
    }
    out
}

/// 这条路径动的是回不去的东西：回滚一次提交回不到原状。
pub fn irreversible(path: &str) -> bool {
    let p = path.trim_start_matches("./");
    if p.ends_with(".test.sh") || p.split('/').any(|seg| seg == "tests") {
        return false;
    }
    p.starts_with("deploy/")
        || p.starts_with("scripts/host/")
        || p.starts_with("migrations/")
        || p.contains("/migrations/")
}

/// 三条理由逐条判真假。第 2 条（失败不可归因）机器判不了真假，只要求点名测试目标。
fn judge_split(
    split: &Split,
    touched: &[String],
    item_touches: &std::collections::HashMap<String, Vec<String>>,
    closed_bound: Option<usize>,
) -> Result<(), String> {
    match split.kind {
        '3' => {
            let batch_irr: Vec<&String> = touched.iter().filter(|p| irreversible(p)).collect();
            let excl_irr: Vec<&String> = split
                .declared
                .iter()
                .filter_map(|id| item_touches.get(id))
                .flatten()
                .filter(|p| irreversible(p))
                .collect();
            if !batch_irr.is_empty() && !excl_irr.is_empty() {
                return Err(format!(
                    "FAIL: Split: 3 说不可逆或不对称，但两侧都碰了不可回退的面：这一批动了 {}，\
                     被排除的那几条也要动 {}。两侧都回不去，拆开并没有把不可回退的那一侧单独拎出来",
                    batch_irr
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("、"),
                    excl_irr
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join("、"),
                ));
            }
            if batch_irr.is_empty() && excl_irr.is_empty() {
                return Err(
                    "FAIL: Split: 3 说不可逆或不对称，但两侧都没碰 deploy/、migrations/、\
                     scripts/host/——没有「回滚一次提交回不到原状」的东西，这条理由不成立"
                        .into(),
                );
            }
            Ok(())
        }
        '4' => {
            let Some(bound) = closed_bound else {
                return Err(
                    "FAIL: Split: 4 说这些一次读不完，但这个宿主还没有收过任何一批——\
                     量不到，不许当成读得完"
                        .into(),
                );
            };
            if split.declared.len() <= bound {
                return Err(format!(
                    "FAIL: Split: 4 说这些读不完，但这个宿主收过 {bound} 条一批：这一侧只有 \
                     {} 条，不算读不完",
                    split.declared.len()
                ));
            }
            Ok(())
        }
        '2' => {
            let names_a_target = split.detail.contains(".rs")
                || split.detail.contains("tests/")
                || split.detail.contains("test_");
            if !names_a_target {
                return Err("FAIL: Split: 2 要点名会重叠的测试目标（文件或测试名）".into());
            }
            Ok(())
        }
        other => Err(format!(
            "FAIL: Split: {other} 不在三条里（只认 2 归因 / 3 不可逆 / 4 读不完）"
        )),
    }
}

/// 这个宿主上真的收过的最大一批是几条（`rounds-closed.tsv` 第 3 格）。
/// 读不到就是 `None`（量不到），不是 0。
fn closed_batch_bound() -> Option<usize> {
    let path = std::path::PathBuf::from(
        std::env::var(CLOSED_ROUNDS_ENV)
            .unwrap_or_else(|_| format!("{}/.local/state/cogneva/rounds-closed.tsv", home())),
    );
    let text = std::fs::read_to_string(path).ok()?;
    let mut best: Option<usize> = None;
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        if let Ok(size) = parts[2].parse::<usize>() {
            best = Some(best.map_or(size, |b: usize| b.max(size)));
        }
    }
    best
}

/// 「下一步是什么」，由三样读数算出来：这一本的未完成条数、工作树干不干净、
/// 编译账里这一棵树的最后一条。
///
/// 与台账读者放在一起，是因为它们读的是同一件事的四面：写了什么（台账）、动没动
/// （工作树）、编没编（编译账）。顺序就是流程的顺序——先改完，再编一次，最后才谈推。
pub fn decide(open_rows: usize, dirty: bool, compiled_head: Option<&str>, head: &str) -> String {
    if open_rows > 0 {
        return format!("继续编辑——还有 {open_rows} 条未完成");
    }
    if dirty {
        return "先提交（编译垫片在脏树上不编）".to_string();
    }
    match compiled_head {
        None => "编译一次（这个宿主还没有这棵树的编译账）".to_string(),
        Some(compiled) if compiled != head => format!(
            "编译一次（账上最后一次编的是 {}，此刻 HEAD 是 {}）",
            &compiled[..compiled.len().min(12)],
            &head[..head.len().min(12)]
        ),
        Some(_) => "推（先跑 `deploy/scripts/check-before-push.sh`；绿了才推）".to_string(),
    }
}

#[allow(clippy::items_after_test_module)] // 测试模块之后还有这一族的收尾项：顺序不动它
#[cfg(test)]
mod tests {
    #[test]
    fn a_missing_backend_names_the_variable_that_would_supply_it() {
        let message = super::missing_backend_message("default");
        assert!(message.contains("COGNEVA_DATABASE_URL"), "{message}");
        assert!(message.contains("default"), "{message}");
    }

    use super::*;
    /// 关轮那一行读数：时刻、第一次开工的基准、这一批几条、都是谁——四格用制表符分开，
    /// 读的人按第 3 格取「这个宿主收过多大的一批」。
    #[test]
    fn a_closed_round_writes_its_size_on_one_line() {
        let line = closed_round_line(
            "2026-11-24T01:02:03Z",
            "abcdef1234567890",
            &["N01".to_string(), "N02".to_string()],
        );
        let cells: Vec<&str> = line.split('\t').collect();
        assert_eq!(cells.len(), 4);
        assert_eq!(cells[1], "abcdef123456");
        assert_eq!(cells[2], "2");
        assert_eq!(cells[3], "N01,N02");
    }

    /// 带内开轮与 CLI 开轮读的是同一段判读：批是全部未完成那些，差距随行走。
    #[test]
    fn a_round_opened_from_inside_reads_the_same_batch_the_cli_does() {
        use cog_core::contract::task_cells::{LedgerState, TaskCells};
        let cell = |id: &str, gap: &str, state: LedgerState| TaskCells {
            id: id.into(),
            terminal: "到终态".into(),
            now: "没到".into(),
            gap: gap.into(),
            state,
        };
        let items = vec![
            cell("A1", "缺的是：接线", LedgerState::Open),
            cell("A2", "—", LedgerState::Reached),
            cell("A3", "缺的是：用例", LedgerState::Open),
        ];
        let (batch, gaps) = batch_and_gaps(&items, None).expect("这本台账读得懂");
        assert_eq!(batch, vec!["A1".to_string(), "A3".to_string()]);
        assert_eq!(
            gaps.get("A1").and_then(|v| v.as_str()),
            Some("缺的是：接线"),
            "这一轮钉下的书要带着每条还差什么，接着做的人读轮就知道"
        );
        assert!(!gaps.contains_key("A2"), "到了终态的那条不进批");
    }

    /// 读数只数这一批里真的到了终态的那几条：钉进去 3 条、到位 1 条的轮记 1，不记 3。
    /// 记 3 的话，下一个 `Split: 4` 的界就被抬到 3，而那一轮并没有读到 3 条。
    #[test]
    fn a_half_finished_round_counts_only_what_it_reached() {
        let batch = vec!["N01".to_string(), "N02".to_string(), "N03".to_string()];
        let reached: std::collections::HashSet<String> = ["N02".to_string()].into_iter().collect();
        assert_eq!(reached_of(&batch, &reached), vec!["N02".to_string()]);
        let line = closed_round_line(
            "2026-11-24T01:02:03Z",
            "abcdef1234567890",
            &reached_of(&batch, &reached),
        );
        assert_eq!(line.split('\t').nth(2), Some("1"));
        assert_eq!(line.split('\t').nth(3), Some("N02"));
    }
    fn ids(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    fn set(words: &[&str]) -> std::collections::HashSet<String> {
        words.iter().map(|s| s.to_string()).collect()
    }

    fn touches(pairs: &[(&str, &[&str])]) -> std::collections::HashMap<String, Vec<String>> {
        pairs
            .iter()
            .map(|(id, paths)| {
                (
                    id.to_string(),
                    paths.iter().map(|p| p.to_string()).collect::<Vec<_>>(),
                )
            })
            .collect()
    }

    /// 事件流那本书：批次原样带着，`ledger_rev` 是空串（这本台账没有版本坐标）。
    #[test]
    fn the_event_book_carries_the_batch_and_no_version() {
        let round = event_round(&ids(&["N01", "N02"]), "abc123");
        assert_eq!(round.batch, ids(&["N01", "N02"]));
        assert_eq!(round.ledger_rev, "");
        assert_eq!(round.code_rev, "abc123");
        assert!(!round.round.is_empty());
    }

    struct FakeRoundEvents {
        current: Option<cog_core::RoundOpened>,
    }

    #[async_trait::async_trait]
    impl cog_core::RoundEvents for FakeRoundEvents {
        fn writer(&self) -> &str {
            "test"
        }
        async fn open(&self, _round: &cog_core::RoundOpened) -> cog_core::SFResult<()> {
            Ok(())
        }
        async fn current(&self) -> cog_core::SFResult<Option<cog_core::RoundOpened>> {
            Ok(self.current.clone())
        }
        async fn close(&self, _round: &str, _actor: &str) -> cog_core::SFResult<()> {
            Ok(())
        }
    }

    /// 事件流是轮次的正本：即使旧 git 记录地址在场，读者也读事件流里开着的那一轮。
    #[tokio::test]
    async fn the_event_stream_round_wins_over_the_git_record() {
        let events: std::sync::Arc<dyn cog_core::RoundEvents> =
            std::sync::Arc::new(FakeRoundEvents {
                current: Some(cog_core::RoundOpened {
                    round: "round-event".into(),
                    ledger_rev: String::new(),
                    code_rev: "abc123".into(),
                    batch: ids(&["N01"]),
                    actor: "test".into(),
                    at: chrono::Utc::now(),
                }),
            });
        let view = LedgerView {
            origin: "任务图 test".into(),
            items: Vec::new(),
            reached: HashSet::new(),
            exempt: HashSet::new(),
            touches: HashMap::new(),
            round_repo: Some("/nonexistent-repo".into()),
        };
        let payload = current_round_payload(Some(&events), &view)
            .await
            .expect("event stream readable")
            .expect("round open");
        assert_eq!(payload["round"], "round-event");
        assert_eq!(payload["batch"], serde_json::json!(["N01"]));
        assert_eq!(payload["code_rev"], "abc123");
    }

    /// 收工门的三态码：允许 0、拒 2、判不了 3。裸 `status` 的往返码分不出这三件事。
    #[test]
    fn the_stop_gate_answers_in_three_codes() {
        assert_eq!(stop_exit(&GateOutcome::Allow("ok".into())), 0);
        assert_eq!(stop_exit(&GateOutcome::Refuse("no".into())), 2);
        assert_eq!(stop_exit(&GateOutcome::Unreadable("?".into())), 3);
    }

    /// 哪些 cargo 调用算「一次编译」：只读的元数据查询不算，也不要求它们之后重编。
    #[test]
    fn only_a_compile_counts_as_a_compile() {
        assert!(is_compile_argv("test --workspace"));
        assert!(is_compile_argv("check -p cog-core"));
        assert!(is_compile_argv("-v build"));
        assert!(!is_compile_argv("metadata --format-version 1"));
        assert!(!is_compile_argv("fmt"));
        assert!(!is_compile_argv("--version"));
    }

    /// 整批到终态：不问提交信息。
    #[test]
    fn a_batch_that_reached_its_terminal_passes_without_a_split() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01", "N02"]);
        assert_eq!(
            judge_gate(
                &batch,
                &reached,
                &Default::default(),
                &[],
                "",
                &Default::default(),
                None
            ),
            Ok(2)
        );
    }

    /// 没做完又没点名：拒，而且把没做完的逐条列出来。
    #[test]
    fn an_unfinished_row_that_is_not_named_is_refused_by_name() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        let verdict = judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            "",
            &Default::default(),
            None,
        )
        .unwrap_err();
        assert!(verdict.contains("N02"), "判词没点名：{verdict}");
        assert!(verdict.contains("Split:"), "判词没说修法：{verdict}");
    }

    /// 属主豁免的那几条是开门之后才写下的：门按台账现读的现算，豁免不是未完成，
    /// 也不许逼着把豁免写成「已落」（那是把没做的事读成一次交付）。
    #[test]
    fn an_exempted_batch_item_is_not_an_unfinished_one() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        let exempt = set(&["N02"]);
        assert_eq!(
            judge_gate(
                &batch,
                &reached,
                &exempt,
                &[],
                "",
                &Default::default(),
                None
            ),
            Ok(1)
        );
    }

    /// 点名了、理由也成立（第 3 条：只有这一批碰了不可回退的面）。
    #[test]
    fn a_split_that_carries_the_irreversible_side_alone_holds() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        let touched = ids(&["deploy/helm/values.yaml"]);
        let messages = "Split: 3 — N02 — 迁移要单独落地\n";
        let verdict = judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &touched,
            messages,
            &Default::default(),
            None,
        );
        assert_eq!(verdict, Ok(1));
    }

    /// 两侧都碰不可回退的面：拆开没有把那一侧拎出来，理由不成立。
    #[test]
    fn a_split_whose_both_sides_are_irreversible_is_refused() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        let touched = ids(&["deploy/helm/values.yaml"]);
        let item_touches = touches(&[("N02", &["migrations/postgres/127_x.up.sql"])]);
        let messages = "Split: 3 — N02 — 迁移要单独落地\n";
        let verdict = judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &touched,
            messages,
            &item_touches,
            None,
        )
        .unwrap_err();
        assert!(verdict.contains("两侧都碰"), "{verdict}");
    }

    /// 两侧都不碰：没有回不去的东西，理由不成立。
    #[test]
    fn a_split_with_no_irreversible_face_at_all_is_refused() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        let touched = ids(&["crates/a/src/lib.rs"]);
        let messages = "Split: 3 — N02 — 迁移要单独落地\n";
        let verdict = judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &touched,
            messages,
            &Default::default(),
            None,
        )
        .unwrap_err();
        assert!(verdict.contains("两侧都没碰"), "{verdict}");
    }

    /// 第 4 条：界是这个宿主真收过的最大一批；量不到不许当成读得完。
    #[test]
    fn a_split_of_four_is_sized_by_what_this_host_has_closed() {
        let batch = ids(&["N01", "N02", "N03"]);
        let reached = set(&["N01"]);
        let messages = "Split: 4 — N02, N03 — 一次读不完\n";
        // 收过 5 条一批：这一侧只有 2 条，不算读不完。
        assert!(judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            messages,
            &Default::default(),
            Some(5)
        )
        .is_err());
        // 量不到：不许当成读得完。
        assert!(judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            messages,
            &Default::default(),
            None
        )
        .is_err());
        // 收过 1 条一批：2 条确实比它大。
        assert_eq!(
            judge_gate(
                &batch,
                &reached,
                &Default::default(),
                &[],
                messages,
                &Default::default(),
                Some(1)
            ),
            Ok(1)
        );
    }

    /// 第 2 条要点名会重叠的测试目标；第 5 条不在三条里。
    #[test]
    fn a_split_reason_must_name_a_test_or_be_one_of_the_three() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        let vague = "Split: 2 — N02 — 失败了\n";
        assert!(judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            vague,
            &Default::default(),
            None,
        )
        .is_err());
        let named = "Split: 2 — N02 — 与 crates/a/tests/x.rs 重叠\n";
        assert_eq!(
            judge_gate(
                &batch,
                &reached,
                &Default::default(),
                &[],
                named,
                &Default::default(),
                None,
            ),
            Ok(1)
        );
        let out_of_set = "Split: 5 — N02 — 随便\n";
        assert!(judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            out_of_set,
            &Default::default(),
            None,
        )
        .is_err());
    }

    /// 两条声明各自点名一样：并集算数，后一笔的窄声明不取消前一笔记的豁免。
    #[test]
    fn every_split_line_counts_toward_the_same_batch() {
        let batch = ids(&["N01", "N02", "N03"]);
        let reached = set(&["N01"]);
        let messages = "Split: 2 — N02 — 与 crates/a/tests/x.rs 重叠\n\
                        Split: 2 — N03 — 与 crates/b/tests/y.rs 重叠\n";
        assert_eq!(
            judge_gate(
                &batch,
                &reached,
                &Default::default(),
                &[],
                messages,
                &Default::default(),
                None,
            ),
            Ok(1)
        );
        // 并集漏一条时仍拒，并点名漏掉的那一条。
        let narrow = "Split: 2 — N02 — 与 crates/a/tests/x.rs 重叠\n";
        let verdict = judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            narrow,
            &Default::default(),
            None,
        )
        .unwrap_err();
        assert!(verdict.contains("N03"), "{verdict}");
    }

    /// 每条理由各自再判一次：一条早已不成立的旧理由不能永远替人豁免。
    #[test]
    fn an_old_reason_that_no_longer_holds_is_refused() {
        let batch = ids(&["N01", "N02"]);
        let reached = set(&["N01"]);
        // 旧声明用第 4 条（一次读不完），而这一侧只有 1 条、宿主收过 5 条一批：
        // 那条理由今天不成立。新声明用第 2 条，理由成立。
        let messages = "Split: 4 — N02 — 一次读不完\n\
                        Split: 2 — N02 — 与 crates/a/tests/x.rs 重叠\n";
        let verdict = judge_gate(
            &batch,
            &reached,
            &Default::default(),
            &[],
            messages,
            &Default::default(),
            Some(5),
        )
        .unwrap_err();
        assert!(verdict.contains("读不完"), "{verdict}");
    }

    /// 声明那一行的形状：编号、点名的条、理由三段，缺一段就是没有声明。
    #[test]
    fn a_split_line_is_read_as_three_parts() {
        let split = split_of("subject\n\nSplit: 3 — N02，S07 — 回不去的面要单独落地\n").unwrap();
        assert_eq!(split.kind, '3');
        assert_eq!(split.declared, ids(&["N02", "S07"]));
        assert!(split.detail.contains("回不去"));
        assert!(split_of("没有这一行").is_none());
    }

    /// 顺序就是流程：先改完，再提交，再编一次，最后才谈推。
    #[test]
    fn the_next_step_follows_the_order_of_the_flow() {
        assert!(decide(3, false, None, "abc").starts_with("继续编辑"));
        assert!(decide(0, true, None, "abc").starts_with("先提交"));
        assert!(decide(0, false, None, "abc").contains("还没有这棵树的编译账"));
        assert!(decide(0, false, Some("old"), "new").contains("编译一次"));
        assert!(decide(0, false, Some("same"), "same").starts_with("推"));
    }

    /// 任务图画出的五格与文件读出的是同一组：已落且差距为空的、`touches: unknown`
    /// 的都不进批；撤回的一条读作豁免；差距里不再带着触点尾巴。
    #[test]
    fn the_task_graph_is_the_same_five_cells_as_the_file() {
        use cog_core::{Task, TaskStatus, TaskType};
        let make = |id: &str, status: TaskStatus, gap: &str| {
            let mut task = Task::new(id, TaskType::DagNode, serde_json::json!({}));
            task = task.with_cells("到终态", "现在", gap);
            task.status = status;
            task
        };
        let tasks = vec![
            make(
                "N01",
                TaskStatus::Pending,
                "缺的是：接线 ｜ touches: crates/a.rs, crates/b.rs（注）",
            ),
            make("N02", TaskStatus::Completed, "—"),
            make("N03", TaskStatus::Cancelled, "属主 2026-12-05 豁免：不再追"),
            make(
                "N04",
                TaskStatus::Pending,
                "缺的是：用例 ｜ touches: unknown — 这一轮不排",
            ),
            make(
                "N05",
                TaskStatus::Completed,
                "缺的是：还写着差距 ｜ touches: crates/c.rs",
            ),
            make("N06", TaskStatus::Pending, "缺的是：没标触点"),
            {
                let mut waiting = make(
                    "N07",
                    TaskStatus::Pending,
                    "缺的是：等文档投影 ｜ touches: crates/d.rs",
                );
                waiting.input["wait_reason"] = serde_json::json!("awaiting_design_doc_projection");
                waiting
            },
        ];
        let view = LedgerView::from_tasks("任务图 test".into(), &tasks, Some("/repo".into()));
        let ids: Vec<&str> = view.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["N01", "N03", "N05"],
            "豁免的那条仍在「读到」里；已落且差距为空、`touches: unknown` 与未标触点的不进"
        );
        assert!(!view
            .items
            .iter()
            .find(|i| i.id == "N03")
            .unwrap()
            .is_in_batch());
        assert!(view.reached.contains("N02"));
        assert!(
            !view.reached.contains("N05"),
            "完成却还写着差距，不许冒充终态"
        );
        assert!(view.exempt.contains("N03"));
        assert_eq!(
            view.touches.get("N01").map(Vec::as_slice),
            Some(["crates/a.rs".to_string(), "crates/b.rs".to_string()].as_slice())
        );
        assert_eq!(
            view.items[0].gap, "缺的是：接线",
            "差距不再带着触点尾巴：编辑门读的是差距本身"
        );
        assert!(!view.touches.contains_key("N04"), "unknown 不是一份触点");
        assert!(!ids.contains(&"N06"), "未标触点的条目不进批");
        assert!(!ids.contains(&"N07"), "等待文档投影的条目不进批");
    }

    /// 库连上了而一条也没有 = 0 条（`Ok` 的空视图）；读不到是 `Err`。两者不混。
    #[test]
    fn an_empty_task_graph_is_zero_rows_not_an_unreadable_ledger() {
        let view = LedgerView::from_tasks("任务图 empty".into(), &[], None);
        assert!(view.items.is_empty());
        assert!(view.reached.is_empty() && view.exempt.is_empty());
        assert_eq!(view.origin, "任务图 empty");
    }
}

/// 这一棵树在这本编译账里的最后一条（时间、树、参数、HEAD、指纹）。
fn last_compile_for(tree: &str) -> Option<String> {
    let path = std::path::PathBuf::from(
        std::env::var(COMPILE_LEDGER_ENV)
            .unwrap_or_else(|_| format!("{}/.local/state/cogneva/compile-ledger.tsv", home())),
    );
    let text = std::fs::read_to_string(path).ok()?;
    let mut found = None;
    for line in text.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 4 && parts[1] == tree {
            found = Some(parts[3].to_string());
        }
    }
    found
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// 跑一次 `git -C <tree> <args>`，返回 stdout（失败给空串：读不到不是「没有」，
/// 调用方按「量不到」处理——这里只把空串与退出码交上去）。
fn git(tree: &str, args: &[&str]) -> (String, bool) {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(tree)
        .args(args)
        .output();
    match out {
        Ok(o) => (
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
            o.status.success(),
        ),
        Err(_) => (String::new(), false),
    }
}

/// `cogneva ledger next`：把下一步打出来。退 0 表示有下一步（总有），退 2 读不到台账。
pub async fn next(backend: Option<&dyn cog_core::StateBackend>) -> i32 {
    let view = match load_view(backend).await {
        Ok(view) => view,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    let open = view.items.iter().filter(|i| i.is_in_batch()).count();
    let tree = std::env::current_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let (status, ok) = git(&tree, &["status", "--porcelain"]);
    if !ok {
        eprintln!("ledger: 工作树读不到（{tree}）");
        return 2;
    }
    let (head, _) = git(&tree, &["rev-parse", "HEAD"]);
    let compiled = last_compile_for(&tree);
    println!(
        "ledger: {}",
        decide(open, !status.is_empty(), compiled.as_deref(), &head)
    );
    0
}

/// 带内的开轮：进化循环与人对平台做的事走同一段代码、同一本事件流。
///
/// 与 `cogneva ledger open` 的差别只有一处：它不打印、不读命令行，把成败交回调用方。
pub async fn pin_round(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> Result<Vec<String>, String> {
    pin_round_selected(None, events, backend).await
}

/// 同 [`pin_round`]，但这一批可以由定批的那一侧**显式点名**：默认仍是台账上全部
/// 未完成的，点名只筛不改顺序；点了一个台账上没有的标记是错误，不是更小的批。
pub async fn pin_round_selected(
    asked: Option<&[String]>,
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> Result<Vec<String>, String> {
    let view = load_view(backend).await?;
    let (batch, _gaps) = batch_and_gaps(&view.items, asked)?;
    if batch.is_empty() {
        return Ok(batch);
    }
    let Some(events) = events else {
        return Err("这一轮只写在事件流上：没有事件流连接".into());
    };
    let (code_rev, _) = git(
        &std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        &["rev-parse", "HEAD"],
    );
    let round = event_round(&batch, &code_rev);
    events
        .open(&round)
        .await
        .map(|()| batch)
        .map_err(|e| format!("这一轮没写进事件流：{e}"))
}

/// 台账条目 →（这一轮的批，每条的差距）。批是**全部未完成**那些，与 CLI 同一段判读。
fn batch_and_gaps(
    items: &[cog_core::contract::task_cells::TaskCells],
    asked: Option<&[String]>,
) -> Result<(Vec<String>, serde_json::Map<String, serde_json::Value>), String> {
    let in_batch: Vec<cog_core::contract::task_cells::TaskCells> = items
        .iter()
        .filter(|item| item.is_in_batch())
        .cloned()
        .collect();
    let selected = cog_core::contract::task_cells::select_batch(&in_batch, asked)?;
    let batch: Vec<String> = selected.iter().map(|i| i.id.clone()).collect();
    let gaps: serde_json::Map<String, serde_json::Value> = selected
        .iter()
        .map(|i| (i.id.clone(), serde_json::Value::String(i.gap.clone())))
        .collect();
    Ok((batch, gaps))
}

/// `cogneva ledger open`：把这一批钉进书里。
///
/// 一批是什么由台账现算（未完成、且没写 `touches: unknown` 的那些），三格里的「差距」
/// 随行走——接着做的人打开轮就读得到每条还差什么，不必把整本台账重判一遍。
/// 重钉继承 `first_rev`：那一格是「自开工以来」的基准，不能因为重钉被清零。
/// 这一轮要做的那些条目由谁点名：`--batch S19,S20`。没给时是台账上全部未完成的。
fn asked_batch() -> Result<Option<Vec<String>>, String> {
    let args: Vec<String> = std::env::args().skip(3).collect();
    let Some(at) = args.iter().position(|arg| arg == "--batch") else {
        return Ok(None);
    };
    let value = args
        .get(at + 1)
        .ok_or("--batch 后面没有跟标记（形如 S19,S20）")?;
    let ids: Vec<String> = value
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    if ids.is_empty() {
        return Err("--batch 一条都没点：至少给一个标记，或者不要传这一项".into());
    }
    Ok(Some(ids))
}

pub async fn open(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    let view = match load_view(backend).await {
        Ok(view) => view,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    let asked = match asked_batch() {
        Ok(asked) => asked,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    let selected = match cog_core::contract::task_cells::select_batch(&view.items, asked.as_deref())
    {
        Ok(selected) => selected,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    if selected.is_empty() {
        println!("ledger: 台账里没有未完成的待办。");
        return 0;
    }
    let batch: Vec<String> = selected.iter().map(|i| i.id.clone()).collect();
    let Some(events) = events else {
        eprintln!("ledger: 这一轮只写在事件流上：没有事件流连接");
        return 2;
    };
    let (code_rev, _) = git(
        &std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        &["rev-parse", "HEAD"],
    );
    let round = event_round(&batch, &code_rev);
    match events.open(&round).await {
        Ok(()) => {
            println!(
                "ledger: 轮开在事件流上（{}），这一批 {} 条",
                round.round,
                batch.len()
            );
            0
        }
        Err(e) => {
            eprintln!("ledger: 这一轮没写进事件流：{e}");
            2
        }
    }
}

/// 把这一轮的书写进 git 那本，返回写进去的载荷。
///
/// **重钉不改量程，两个坐标都不改**：批次清单按新台账重算（这是重钉的用途），而
/// 「自开工以来改了什么」的基准必须留在第一次开工那一刻。2026-11-21 实测：只护住
/// `first_rev` 而让 `code_rev` 跟着重钉走，结果 33 条里只有 1 条读作「动过」——
/// 重钉一次，做过的活全部变回没做。
/// 事件流那本书上的一轮：批次、代码坐标、发起方。`ledger_rev` 是空串——平台自己的
/// 变更账在库里，没有版本坐标；空串说的是这件事，不是「没有台账」。
fn event_round(batch: &[String], code_rev: &str) -> cog_core::RoundOpened {
    cog_core::RoundOpened {
        round: format!(
            "round-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ),
        ledger_rev: String::new(),
        code_rev: code_rev.to_string(),
        batch: batch.to_vec(),
        actor: actor(),
        at: chrono::Utc::now(),
    }
}

/// 书的载荷。拆出来是因为它是这一轮「是什么」的全部可判内容：批、每条的缺口、两个
/// 坐标与第一次开工的基准。写进去的是什么，读的人就该读到什么。
/// 书里已经记着的那一格（没有书、读不到、或那一格是空的：`None`）。
/// `cogneva ledger close`：把这一轮合上，并记下「这一批真有这么大」的读数。
pub async fn close(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    let view = match load_view(backend).await {
        Ok(view) => Some(view),
        Err(error) => {
            eprintln!("ledger: 五格读不到（{error}）——这一轮照关，读数留空");
            None
        }
    };
    let Some(events) = events else {
        eprintln!("ledger: 这一轮只写在事件流上：没有事件流连接");
        return 2;
    };
    let current = match events.current().await {
        Ok(Some(round)) => round,
        Ok(None) => {
            eprintln!("ledger: 没有开着的一轮");
            return 1;
        }
        Err(e) => {
            eprintln!("ledger: 事件流读不到：{e}");
            return 2;
        }
    };
    let actor = actor();
    if let Err(e) = events.close(&current.round, &actor).await {
        eprintln!("ledger: 这一轮没关成：{e}");
        return 2;
    }
    let now = chrono::Utc::now().to_rfc3339();
    let reached: std::collections::HashSet<String> = match &view {
        Some(view) => view.reached.clone(),
        None => {
            eprintln!(
                "ledger: 五格读不到——这一轮关了，但那条界没有新增样本（量不到，不当成 0，也不当成 {}）",
                current.batch.len()
            );
            println!(
                "ledger: 这一轮关了，本批 {} 条（读数没写）",
                current.batch.len()
            );
            return 0;
        }
    };
    let done = reached_of(&current.batch, &reached);
    let line = closed_round_line(&now, &current.ledger_rev, &done);
    let ledger_path_file = std::path::PathBuf::from(
        std::env::var(CLOSED_ROUNDS_ENV)
            .unwrap_or_else(|_| format!("{}/.local/state/cogneva/rounds-closed.tsv", home())),
    );
    if let Some(dir) = ledger_path_file.parent() {
        cog_core::ignore_lost!(std::fs::create_dir_all(dir));
    }
    use std::io::Write;
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&ledger_path_file)
    {
        Ok(mut f) => {
            cog_core::ignore_lost!(writeln!(f, "{line}"));
        }
        Err(e) => eprintln!(
            "ledger: 读数没写进去：{}（{e}）——这一轮关了，但那条界没有新增样本",
            ledger_path_file.display()
        ),
    }
    println!(
        "ledger: 这一轮关了（事件流，{}），本批 {} 条，到了 {} 条",
        current.round,
        current.batch.len(),
        done.len()
    );
    0
}

/// 这一批里真的到了终态的那几条（读数的分子）。
fn reached_of(batch: &[String], reached: &std::collections::HashSet<String>) -> Vec<String> {
    batch
        .iter()
        .filter(|id| reached.contains(*id))
        .cloned()
        .collect()
}

/// 关轮那一刻写下的那一行读数：时刻、第一次开工的基准、这一批几条、都是谁。
fn closed_round_line(now: &str, first_rev: &str, batch: &[String]) -> String {
    format!(
        "{now}\t{}\t{}\t{}",
        first_rev.chars().take(12).collect::<String>(),
        batch.len(),
        batch.join(",")
    )
}
