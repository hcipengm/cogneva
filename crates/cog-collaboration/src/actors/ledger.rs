//! `cogneva ledger status`：读五格任务事实，说还剩几条、每条差什么。
//!
//! 五格的正本是任务本身的一等字段；任务图里读到的就是唯一读面。批次规则是
//! `TaskCells::is_in_batch`，状态由任务结局与差距现算。
//!
//! 任务图工作区由 `COGNEVA_TODO_TASK_GRAPH` 或本机声明文件的 `task-graph:` 行给出；
//! 都没有就报「读不到」并退非零——不回落另一本账。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use cog_core::contract::task_cells::TaskCells;
use cog_core::{RoundOpened, SFError, SFResult, StateBackend, Task};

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
    /// 触点不明确而不进批的条目：未标触点，或标了 `touches: unknown`。
    /// 它们仍是未落的工作，留在读面里；补出触点后才有资格进下一批。
    pub held: HashMap<String, String>,
    /// 每条的触点（差距格尾部的 `｜ touches: …`）。
    pub touches: HashMap<String, Vec<String>>,
    /// 这一份任务图里的原始任务行，按 id 索引。定批返回的是同一批任务的
    /// 固定快照，后续 planner / generator / evaluator 与逐条写回都读这一份。
    tasks_by_id: HashMap<String, Task>,
}

/// 一轮开出来后固定的工作集：id、任务事实与轮次身份是一份快照，后续不再从
/// 别的账本或一份新计划反推。
#[derive(Debug, Clone)]
pub(crate) struct PinnedBatch {
    pub workspace: String,
    pub round: String,
    pub actor: String,
    pub items: Vec<TaskCells>,
    pub tasks: Vec<Task>,
}

impl PinnedBatch {
    /// 交给 planner / generator / evaluator 的同一份批次读数。任务事实只取
    /// 控制器需要的字段，五格由 `items` 单独给出，避免模型读两份不同的格子。
    pub(crate) fn prompt_context(&self) -> serde_json::Value {
        serde_json::json!({
            "round": self.round,
            "workspace": self.workspace,
            "items": self.items,
            "tasks": self.tasks.iter().map(|task| serde_json::json!({
                "id": task.id,
                "task_type": task.task_type,
                "input": prompt_input(&task.input),
                "design_docs": task.design_docs,
            })).collect::<Vec<_>>(),
        })
    }
}

/// 任务输入进入角色提示词的投影。
///
/// 原则原文由角色从唯一正本匹配后单独注入 `context.principles`；任务行里
/// 可能残留的旧 `principles` / `planner_principles` 副本不再随着每条任务重发。
/// 两份同样的字既多付 token，也会在原则正本更新后变成漂移副本。
pub(crate) fn prompt_input(input: &serde_json::Value) -> serde_json::Value {
    let mut projected = input.clone();
    if let Some(fields) = projected.as_object_mut() {
        fields.remove(cog_core::INPUT_PRINCIPLES);
        fields.remove(cog_core::INPUT_PLANNER_PRINCIPLES);
    }
    projected
}

impl LedgerView {
    /// 任务行读成同一组条目：五格是任务行的投影，不是另一份记录。
    pub fn from_tasks(origin: String, tasks: &[cog_core::Task]) -> Self {
        use cog_core::contract::task_cells::LedgerState;
        let mut view = Self {
            origin,
            items: Vec::new(),
            reached: HashSet::new(),
            exempt: HashSet::new(),
            held: HashMap::new(),
            touches: HashMap::new(),
            tasks_by_id: tasks
                .iter()
                .map(|task| (task.id.clone(), task.clone()))
                .collect(),
        };
        for task in tasks {
            let Some(mut item) = task.cells() else {
                continue;
            };
            // 终态失败不是待办：失败回流新意图，旧行不再每一轮被重新拉进批。
            if task.status == cog_core::TaskStatus::Failed {
                view.held.insert(
                    task.id.clone(),
                    "终态失败 — 失败回流新意图，这一轮不排".to_string(),
                );
                continue;
            }
            let (gap, _) = gap_and_touches(&item.gap);
            item.gap = gap;
            let (declared, touches_unknown) = task_explicit_touches(task);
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
            if touches_unknown {
                view.held
                    .insert(task.id.clone(), "touches: unknown — 这一轮不排".to_string());
                continue;
            }
            // 定批只收触点明确的条目。未标触点留在任务事实里，但这一轮不进批。
            let explicit = view
                .touches
                .get(&task.id)
                .is_some_and(|paths| !paths.is_empty());
            if item.state != LedgerState::Exempt && !explicit {
                view.held
                    .insert(task.id.clone(), "未标触点 — 这一轮不排".to_string());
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
pub async fn load_view(backend: Option<&dyn StateBackend>) -> Result<LedgerView, String> {
    let Some(workspace) = declared_task_graph() else {
        return Err(
            "台账读不到：本机声明没说它住在任务图的哪个工作区（COGNEVA_TODO_TASK_GRAPH）"
                .to_string(),
        );
    };
    load_view_for_workspace(backend, &workspace).await
}

/// 带内执行已经知道任务事实住在哪个工作区，不再从本机声明猜。
pub(crate) async fn load_view_for_workspace(
    backend: Option<&dyn StateBackend>,
    workspace: &str,
) -> Result<LedgerView, String> {
    let Some(backend) = backend else {
        return Err(missing_backend_message(workspace));
    };
    let tasks = backend
        .dag_get_all_tasks(workspace)
        .await
        .map_err(|e| format!("任务图读不到（工作区 {workspace}）：{e}"))?;
    Ok(LedgerView::from_tasks(
        format!("任务图 {workspace}"),
        &tasks,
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
    let mut held: Vec<(&String, &String)> = view.held.iter().collect();
    held.sort_by(|a, b| a.0.cmp(b.0));
    println!(
        "ledger: {}（{} 条未完成 / {} 条读到）",
        view.origin,
        open.len() + held.len(),
        view.items.len() + held.len()
    );
    for item in &open {
        println!("  未完成 {}  {}", item.id, item.gap);
    }
    for (id, reason) in held {
        println!("  未落（不进批：{reason}） {id}");
    }
    if open.is_empty() && view.held.is_empty() {
        0
    } else {
        1
    }
}

/// `cogneva ledger <action>` 的分派。只留任务事实读面（`status`）、事件流轮次
/// （`open`/`close`）与本机编译纪律（`compiled`）；别的名字点名说没有，不静默成功。
pub async fn run(
    events: Option<std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    match std::env::args().nth(2).as_deref() {
        Some("status") | None => status(backend).await,
        Some("open") => open(events.as_ref(), backend).await,
        Some("close") => close(events.as_ref()).await,
        Some("compiled") => compiled(events.as_ref()).await,
        Some(other) => {
            eprintln!("ledger: 不认识的动作 `{other}`（今天有 `status`、`open [--batch S19,S20]`、`close` 与 `compiled`）");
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
pub(crate) fn task_touch_declarations(task: &cog_core::Task) -> (Vec<String>, bool) {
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

/// The explicit touches a task carries anywhere: the gap suffix, the input
/// declarations, or its observable surfaces. The batch selector and the
/// pre-batch planner both read this one function so a row cannot be eligible
/// to one side and unplanned to the other.
pub(crate) fn task_explicit_touches(task: &cog_core::Task) -> (Vec<String>, bool) {
    let (_, suffix) = gap_and_touches(&task.gap);
    let suffix_unknown = marks_unknown_touches(&suffix);
    let mut touches = touches_of_suffix(&suffix).unwrap_or_default();
    let (input_touches, input_unknown) = task_touch_declarations(task);
    touches.extend(input_touches);
    touches.sort();
    touches.dedup();
    (touches, suffix_unknown || input_unknown)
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
        Some(events) => match events.open_rounds().await {
            Ok(rounds) => rounds
                .into_iter()
                .filter(|round| !round.code_rev.trim().is_empty())
                .max_by_key(|round| round.at)
                .map(|round| round.code_rev),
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

    fn ids(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| s.to_string()).collect()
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
        ];
        let view = LedgerView::from_tasks("任务图 test".into(), &tasks);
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
        assert!(
            view.held
                .get("N04")
                .is_some_and(|why| why.contains("unknown")),
            "touches: unknown 的条目仍要留在读面：它还是未落的活"
        );
        assert!(
            view.held.contains_key("N06"),
            "未标触点的条目仍要留在读面：它还是未落的活"
        );
    }

    #[test]
    fn a_round_whose_runner_is_gone_is_reclaimable() {
        use cog_core::{Task as LedgerTask, TaskStatus, TaskType};
        let make = |id: &str, status: TaskStatus| {
            let mut task = LedgerTask::new(id, TaskType::DagNode, serde_json::json!({}));
            task.status = status;
            task
        };
        let tasks = vec![
            make("DSC-1", TaskStatus::Pending),
            make("A1", TaskStatus::Pending),
            make("A2", TaskStatus::Cancelled),
        ];
        let round = |actor: &str, batch: &[&str]| RoundOpened {
            round: "round-1".into(),
            ledger_rev: String::new(),
            code_rev: String::new(),
            batch: batch.iter().map(|id| (*id).to_string()).collect(),
            actor: actor.into(),
            at: chrono::Utc::now(),
        };
        assert!(
            round_has_no_live_runner(&round("ralph:DSC-1", &["A1"]), &tasks),
            "a pending owning task means its old runner is gone"
        );
        let mut running = make("DSC-2", TaskStatus::Running);
        running.status = TaskStatus::Running;
        let mut tasks_with_running = tasks.clone();
        tasks_with_running.push(running);
        assert!(!round_has_no_live_runner(
            &round("ralph:DSC-2", &["A1"]),
            &tasks_with_running
        ));
        let mut restarted = make("DSC-3", TaskStatus::Running);
        restarted.updated_at = chrono::Utc::now() + chrono::Duration::seconds(5);
        let mut tasks_with_restart = tasks.clone();
        tasks_with_restart.push(restarted);
        assert!(
            round_has_no_live_runner(&round("ralph:DSC-3", &["A1"]), &tasks_with_restart),
            "a task that moved after the round opened is a new attempt; the old round is stale"
        );
        assert!(
            !round_has_no_live_runner(&round("worker", &["A1", "A2"]), &tasks),
            "a foreign actor's round is never closed by another opener"
        );
        assert!(!round_has_no_live_runner(
            &round("worker", &["A2", "missing"]),
            &tasks
        ));
    }

    /// 库连上了而一条也没有 = 0 条（`Ok` 的空视图）；读不到是 `Err`。两者不混。
    #[test]
    fn an_empty_task_graph_is_zero_rows_not_an_unreadable_ledger() {
        let view = LedgerView::from_tasks("任务图 empty".into(), &[]);
        assert!(view.items.is_empty());
        assert!(view.reached.is_empty() && view.exempt.is_empty());
        assert_eq!(view.origin, "任务图 empty");
    }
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
    backend: Option<&dyn StateBackend>,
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
fn event_round(batch: &[String], code_rev: &str) -> RoundOpened {
    event_round_for(batch, code_rev, &actor())
}

fn event_round_for(batch: &[String], code_rev: &str, actor: &str) -> RoundOpened {
    RoundOpened {
        round: format!(
            "round-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ),
        ledger_rev: String::new(),
        code_rev: code_rev.to_string(),
        batch: batch.to_vec(),
        actor: actor.to_string(),
        at: chrono::Utc::now(),
    }
}

/// Whether the round's runner is gone, so a new opener may close it.
///
/// A round opened by a PGE run names its owning task as `ralph:<task_id>`.
/// If that task is no longer `Running` (or is gone from the graph), no runner
/// can close the round any more; leaving it open turns every later opener
/// into `RoundBusy` until a human closes it. A round opened by any other
/// actor is not ours to steal or close.
fn round_has_no_live_runner(round: &RoundOpened, tasks: &[Task]) -> bool {
    if let Some(task_id) = round.actor.strip_prefix("ralph:") {
        if task_id.is_empty() {
            return false;
        }
        return match tasks.iter().find(|task| task.id == task_id) {
            // A task that moved after this round opened is a newer attempt:
            // the old runner is gone even though the task is Running again.
            Some(task) => {
                task.status != cog_core::TaskStatus::Running || task.updated_at > round.at
            }
            None => true,
        };
    }
    false
}

/// 带内定批与开轮：只读任务事实，先把这一批选出来并钉进事件流，再把同一份
/// 固定快照交回执行链。没有合格任务时返回 `Ok(None)`，不拿“没有轮”冒充全量。
pub(crate) async fn open_round_for_workspace(
    workspace: &str,
    asked: Option<&[String]>,
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn StateBackend>,
    actor: &str,
) -> SFResult<Option<PinnedBatch>> {
    let Some(backend) = backend else {
        return Err(SFError::Config(missing_backend_message(workspace)));
    };
    let tasks = backend.dag_get_all_tasks(workspace).await?;
    let Some(events) = events else {
        return Err(SFError::Config(
            "这一轮只写在事件流上：没有事件流连接".into(),
        ));
    };
    let open_rounds = events.open_rounds().await?;
    let mut live_rounds = Vec::new();
    for round in open_rounds {
        if round_has_no_live_runner(&round, &tasks) {
            if let Err(e) = events.close(&round.round, actor).await {
                tracing::warn!(
                    round = %round.round,
                    error = %e,
                    "the open round's runner is gone, but the stale round could not be closed"
                );
            }
        } else {
            live_rounds.push(round);
        }
    }

    // A restarted execution resumes the round it already pinned instead of
    // opening a second batch for the same work. The event is the only source
    // of the fixed batch identity.
    if let Some(own) = live_rounds.iter().find(|round| round.actor == actor) {
        let own_round = own.round.clone();
        let mut tasks_in_batch = Vec::new();
        for task_id in &own.batch {
            if let Some(task) = tasks.iter().find(|task| &task.id == task_id) {
                if task.orchestration() == cog_core::TaskOrchestration::Pge
                    && !matches!(
                        task.status,
                        cog_core::TaskStatus::Completed
                            | cog_core::TaskStatus::Failed
                            | cog_core::TaskStatus::Cancelled
                    )
                {
                    tasks_in_batch.push(task.clone());
                }
            }
        }
        let items: Vec<TaskCells> = tasks_in_batch
            .iter()
            .filter_map(|task| task.cells())
            .collect();
        if !items.is_empty() {
            return Ok(Some(PinnedBatch {
                workspace: workspace.to_string(),
                round: own_round,
                actor: actor.to_string(),
                items,
                tasks: tasks_in_batch,
            }));
        }
        if let Err(e) = events.close(&own_round, actor).await {
            tracing::warn!(round = %own_round, error = %e, "empty resumed round could not be closed");
        }
        live_rounds.retain(|round| round.round != own_round);
    }

    let occupied: std::collections::HashSet<String> = live_rounds
        .iter()
        .flat_map(|round| round.batch.iter().cloned())
        .collect();
    // PGE 的批只覆盖开放任务。确定任务由常驻员工直接执行，不能因为也带着
    // 三格就被吸进同一轮 PGE，更不能被 PGE 代表任务重复收口。
    let pge_tasks: Vec<Task> = tasks
        .iter()
        .filter(|task| {
            task.orchestration() == cog_core::TaskOrchestration::Pge && !occupied.contains(&task.id)
        })
        .cloned()
        .collect();
    let view = LedgerView::from_tasks(format!("任务图 {workspace}"), &pge_tasks);
    let selected = cog_core::contract::task_cells::select_batch(&view.items, asked)
        .map_err(SFError::Validation)?;
    if selected.is_empty() {
        return Ok(None);
    }
    let items: Vec<TaskCells> = selected.into_iter().cloned().collect();
    let batch: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
    let mut selected_tasks = Vec::with_capacity(items.len());
    for item in &items {
        let task = view.tasks_by_id.get(&item.id).cloned().ok_or_else(|| {
            SFError::Validation(format!(
                "定批选出了任务 {}，但任务图快照里读不到这一条",
                item.id
            ))
        })?;
        selected_tasks.push(task);
    }
    let (code_rev, _) = git(
        &std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        &["rev-parse", "HEAD"],
    );
    let round = event_round_for(&batch, &code_rev, actor);
    events.open(&round).await?;
    Ok(Some(PinnedBatch {
        workspace: workspace.to_string(),
        round: round.round,
        actor: actor.to_string(),
        items,
        tasks: selected_tasks,
    }))
}

/// `cogneva ledger close`：把这一轮合上。轮次只认事件流，不在本地留第二份记录。
pub async fn close(events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>) -> i32 {
    let Some(events) = events else {
        eprintln!("ledger: 这一轮只写在事件流上：没有事件流连接");
        return 2;
    };
    let open = match events.open_rounds().await {
        Ok(rounds) if !rounds.is_empty() => rounds,
        Ok(_) => {
            eprintln!("ledger: 没有开着的一轮");
            return 1;
        }
        Err(e) => {
            eprintln!("ledger: 事件流读不到：{e}");
            return 2;
        }
    };
    let actor = actor();
    for current in &open {
        if let Err(e) = events.close(&current.round, &actor).await {
            eprintln!("ledger: 这一轮没关成（{}）：{e}", current.round);
            return 2;
        }
        println!(
            "ledger: 这一轮关了（事件流，{}），本批 {} 条",
            current.round,
            current.batch.len()
        );
    }
    0
}
