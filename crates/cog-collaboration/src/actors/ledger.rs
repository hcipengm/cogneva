//! `cogneva ledger status`：读五格台账，说还剩几条、每条差什么。
//!
//! 它住在 evaluator 这一层，因为「这条还差什么」是判者的问题，不是编排的问题：
//! 编排把活推进，判者回答「到了没有」；同一本台账，读它的人与判它的人是同一个角色。
//!
//! 这是把「台账怎么读」从带外的 Python 读者搬进产品的第一段：读法是
//! `cog_core::contract::ledger_item::parse_md`，批次规则是
//! `LedgerItem::is_in_batch`，两处都与平台自己的类型是同一份，不另写一套。
//!
//! 台账地址的解析顺序与产品别处一致：`COGNEVA_TODO_SOURCE` → `COGNEVA_TODO_LEDGER`
//! → 本机声明 `~/.config/cogneva/todo-ledger` 的第一行。都没有就报「读不到」并退
//! 非零——不回落共享清单（两个工人读同一本，其中一边的活永远没人做）。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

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

/// 显式地址的两个环境变量：只在这个模块里读，所以名字住在这里而不是 `cog_core::env`
/// （那里只放多于一个 crate 读的名字）。
const SOURCE_ENV: &str = "COGNEVA_TODO_SOURCE";
const LEDGER_ENV: &str = "COGNEVA_TODO_LEDGER";

/// 本机声明文件的相对 HOME 路径：解析地址与读第二行（任务图工作区）用同一段。
const DECLARATION_REL: &str = ".config/cogneva/todo-ledger";

/// 这台机器上这一本台账在哪。
pub fn ledger_path() -> Result<PathBuf, String> {
    let source = std::env::var(SOURCE_ENV).ok();
    let ledger = std::env::var(LEDGER_ENV).ok();
    let declared = std::env::var("HOME")
        .ok()
        .map(|h| PathBuf::from(h).join(DECLARATION_REL));
    resolve_ledger_path(source.as_deref(), ledger.as_deref(), declared.as_deref())
}

/// 台账地址的解析顺序：两个环境变量 → 本机声明文件的第一行。
///
/// 拆出来是因为顺序本身就是判据：「这个 worker 读的是不是**它自己那一本**」靠这一条，
/// 而它只在环境里可测。两个变量都在时前者优先；空串与 `md:` 前缀都是同一个地址的
/// 两种写法，不切前缀的那一版会把 `/home/...` 切成 `me/...`，读写都落在一个凭空造
/// 出来的相对路径上。
pub fn resolve_ledger_path(
    source: Option<&str>,
    ledger: Option<&str>,
    declared: Option<&std::path::Path>,
) -> Result<PathBuf, String> {
    for value in [source, ledger].into_iter().flatten() {
        let value = value.trim();
        if !value.is_empty() {
            let path = value.strip_prefix("md:").unwrap_or(value);
            return Ok(PathBuf::from(path));
        }
    }
    let host = declared.ok_or_else(|| "没有 HOME，也没有显式台账地址".to_string())?;
    let first = std::fs::read_to_string(host)
        .map_err(|e| format!("台账地址读不到：{}（{e}）", host.display()))?;
    let line = first
        .lines()
        .next()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| format!("{} 是空的：这一台机器没有声明台账", host.display()))?;
    Ok(PathBuf::from(line))
}

/// 五格住在任务图的哪个工作区：环境变量优先，其次本机声明的 `task-graph:` 那一行。
///
/// 声明仍然带着台账地址，因为轮书（`refs/cogneva/round`）住在它所在的那个仓里：
/// 文件退役之后，那一版坐标还在原处，推前门读的还是同一本书。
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

/// 显式地址（测试与夹具）：只有文件，不回落任务图——夹具点了一个不存在的文件时，
/// 回落到库会把「读不到」静默换成另一本账。
fn explicit_ledger_file() -> Option<PathBuf> {
    for var in [SOURCE_ENV, LEDGER_ENV] {
        let Ok(value) = std::env::var(var) else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        return Some(PathBuf::from(value.strip_prefix("md:").unwrap_or(value)));
    }
    None
}

/// 五格读出来的样子：盘上那一本与任务图里的投影读成同一个形状，判定只认它。
///
/// 两种来源的过滤是同一条：已落且差距为空的不进批次；写着 `touches: unknown` 的
/// 这一轮不排；已豁免的不进批次。分开写两套会让「同一批在文件里 12 条、在库里
/// 13 条」这种差别没有任何东西红。
pub struct LedgerView {
    /// 打印用：读到的是哪一份（文件路径或 `任务图 <workspace>`）。
    pub origin: String,
    /// 还在批次里的条目（与 `parse_md` 同形、同过滤）。
    pub items: Vec<cog_core::contract::ledger_item::LedgerItem>,
    /// 到了终态的那些（已落且差距为空）。
    pub reached: HashSet<String>,
    /// 属主豁免的那些（已豁免）：不做、也不再追。
    pub exempt: HashSet<String>,
    /// 每条的触点（差距格尾部的 `｜ touches: …`）。
    pub touches: HashMap<String, Vec<String>>,
    /// 轮书所在的那个仓（台账地址所在仓）。
    pub round_repo: Option<String>,
}

impl LedgerView {
    pub fn from_text(
        origin: String,
        text: &str,
        round_repo: Option<String>,
    ) -> Result<Self, String> {
        let touches = touches_by_id(text);
        let parsed = cog_core::contract::ledger_item::parse_md(text)?;
        // 定批只收触点明确的条目：没标触点或标了 unknown 的不进批。unknown 在
        // parse_md 里已被剔掉；这里补掉「压根没写 touches」的那一拨。豁免条目
        // 不在批里，但仍在读到的这一族里，留作读数。
        let items = parsed
            .into_iter()
            .filter(|item| {
                item.state == cog_core::contract::ledger_item::LedgerState::Exempt
                    || touches.get(&item.id).is_some_and(|paths| !paths.is_empty())
            })
            .collect();
        Ok(Self {
            origin,
            items,
            reached: cog_core::contract::ledger_item::reached_ids(text)
                .into_iter()
                .collect(),
            exempt: cog_core::contract::ledger_item::exempt_ids(text)
                .into_iter()
                .collect(),
            touches,
            round_repo,
        })
    }

    /// 任务行读成同一组条目：五格是任务行的投影，不是另一份记录。
    pub fn from_tasks(
        origin: String,
        tasks: &[cog_core::Task],
        round_repo: Option<String>,
    ) -> Self {
        use cog_core::contract::ledger_item::LedgerState;
        let mut view = Self {
            origin,
            items: Vec::new(),
            reached: HashSet::new(),
            exempt: HashSet::new(),
            touches: HashMap::new(),
            round_repo,
        };
        for task in tasks {
            let Some(mut item) = task.ledger_item() else {
                continue;
            };
            let (gap, suffix) = gap_and_touches(&item.gap);
            item.gap = gap;
            if let Some(paths) = touches_of_suffix(&suffix) {
                view.touches.insert(task.id.clone(), paths);
            }
            // 导入把五格的 `已豁免` 写成 Cancelled（任务图没有第二种「做完了以外的
            // 收口」）；这里读回来。`Task::ledger_state` 不这么做：员工页读的是
            // 「做完没有」，撤回的一件没有交付，在那里读成未落。
            if task.status == cog_core::TaskStatus::Cancelled {
                item.state = LedgerState::Exempt;
            }
            match item.state {
                LedgerState::Exempt => {
                    // 与 `parse_md` 同一处：豁免的条目仍在「读到」里（它有一条记录），
                    // 只是 `is_in_batch` 为假；不进 `items` 会让读数少掉这一族。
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
            if marks_unknown_touches(&suffix) {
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

fn repo_of(path: &Path) -> Option<String> {
    let dir = path.parent()?.display().to_string();
    let (repo, ok) = git(&dir, &["rev-parse", "--show-toplevel"]);
    (ok && !repo.is_empty()).then_some(repo)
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

/// 读台账：显式文件 → 声明的文件 → 声明说它住在任务图时读任务图。
///
/// 「读不到」与「0 条」分开：文件不在、没有声明、没有库连接都是 `Err`；库连上了
/// 而一条 ledger_item 行也没有是 `Ok` 的空视图。
pub async fn load_view(backend: Option<&dyn cog_core::StateBackend>) -> Result<LedgerView, String> {
    if let Some(path) = explicit_ledger_file() {
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("台账读不到：{}（{e}）", path.display()))?;
        return LedgerView::from_text(path.display().to_string(), &text, repo_of(&path));
    }
    let path = ledger_path()?;
    let origin = path.display().to_string();
    if path.is_file() {
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("台账读不到：{origin}（{e}）"))?;
        return LedgerView::from_text(origin, &text, repo_of(&path));
    }
    let Some(workspace) = declared_task_graph() else {
        return Err(format!(
            "台账读不到：{origin}（文件不在，本机声明也没说它住在任务图的哪个工作区）"
        ));
    };
    let Some(backend) = backend else {
        return Err(missing_backend_message(&workspace));
    };
    let tasks = backend
        .dag_get_tasks_of_type(
            &workspace,
            cog_core::contract::ledger_item::LEDGER_ITEM_KIND,
        )
        .await
        .map_err(|e| format!("任务图读不到（工作区 {workspace}）：{e}"))?;
    Ok(LedgerView::from_tasks(
        format!("任务图 {workspace}"),
        &tasks,
        repo_of(&path),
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

/// `cogneva ledger <action>` 的分派。今天有 `status`、`next`、`open` 与 `close`；别的名字点名说没有，
/// 不静默成功——一个不认识的子命令退 0 会被读成「跑过了」。
pub async fn run(
    events: Option<std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    match std::env::args().nth(2).as_deref() {
        Some("status") | None => status(backend).await,
        Some("next") => next(backend).await,
        Some("open") => open(events.as_ref(), backend).await,
        Some("close") => close(events.as_ref(), backend).await,
        Some("gate") => gate(events.as_ref(), backend).await,
        Some("editing") => editing(events.as_ref(), backend).await,
        Some("stop-gate") => stop_gate(events.as_ref(), backend).await,
        Some("compiled") => compiled(events.as_ref()).await,
        Some("edit") => edit(backend).await,
        Some(other) => {
            eprintln!("ledger: 不认识的动作 `{other}`（今天有 `status`、`next`、`open [--batch S19,S20]`、`close`、`gate`、`editing`、`stop-gate`、`compiled` 与 `edit <ID> [--status <未落|已落|已豁免>] [--gap <差距>] [--now <现在>]`）");
            2
        }
    }
}

/// `cogneva ledger edit <ID> [--status <未落|已落|已豁免>] [--gap <差距>] [--now <现在>] [--file <台账>]`
/// 的进程入口。台账在盘上时改那一行；已迁进任务图时改那一行任务。
pub async fn edit(backend: Option<&dyn cog_core::StateBackend>) -> i32 {
    let args: Vec<String> = std::env::args().skip(3).collect();
    if let Some(path) = explicit_ledger_file() {
        return edit_args_on(path, &args);
    }
    match ledger_path() {
        Ok(path) if path.is_file() => edit_args_on(path, &args),
        Ok(path) => match declared_task_graph() {
            Some(workspace) => graph_edit(&args, backend, &workspace).await,
            None => {
                eprintln!(
                    "ledger edit: 台账读不到 {}（文件不在，本机声明也没说它住在任务图）",
                    path.display()
                );
                2
            }
        },
        Err(error) => {
            eprintln!("ledger edit: {error}");
            2
        }
    }
}

fn edit_args_on(path: PathBuf, args: &[String]) -> i32 {
    let mut with_file: Vec<String> = vec!["--file".to_string(), path.display().to_string()];
    with_file.extend(args.iter().cloned());
    edit_args(with_file)
}

/// 编辑参数：文件与任务图共用一套解析、一套谓词——同一句话在两处各写一遍，迟早
/// 对同一条记录给出相反的判词。
struct EditArgs {
    id: String,
    /// `None` = 这一笔不动状态（只改现在／差距）。
    state: Option<cog_core::contract::ledger_item::LedgerState>,
    gap: Option<String>,
    /// 「现在」那一格：做完到哪一步、此刻的读数。
    now: Option<String>,
    file: Option<PathBuf>,
}

fn parse_edit_args(args: &[String]) -> Result<EditArgs, (i32, String)> {
    use cog_core::contract::ledger_item::LedgerState;

    let mut id: Option<String> = None;
    let mut status: Option<String> = None;
    let mut gap: Option<String> = None;
    let mut now: Option<String> = None;
    let mut file: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--status" if i + 1 < args.len() => {
                status = Some(args[i + 1].clone());
                i += 2;
            }
            "--gap" if i + 1 < args.len() => {
                gap = Some(args[i + 1].clone());
                i += 2;
            }
            "--now" if i + 1 < args.len() => {
                now = Some(args[i + 1].clone());
                i += 2;
            }
            "--file" if i + 1 < args.len() => {
                file = Some(PathBuf::from(&args[i + 1]));
                i += 2;
            }
            flag @ "--status" | flag @ "--gap" | flag @ "--now" | flag @ "--file" => {
                return Err((2, format!("`{flag}` 缺一个值")));
            }
            other if other.starts_with("--") => {
                return Err((2, format!("不认识的参数 `{other}`")));
            }
            other if id.is_none() => {
                id = Some(other.to_string());
                i += 1;
            }
            other => return Err((2, format!("多出来的一格 `{other}`"))),
        }
    }
    let id = id.ok_or((
        2,
        "要点名改哪一条：`cogneva ledger edit <ID> [--status <词>] [--gap <差距>] [--now <现在>]`"
            .to_string(),
    ))?;
    if status.is_none() && gap.is_none() && now.is_none() {
        return Err((
            2,
            "没有要改的东西：至少给 `--status`／`--gap`／`--now` 之一".to_string(),
        ));
    }
    let state = match status {
        None => None,
        Some(word) => Some(LedgerState::parse(word.trim()).ok_or((
            2,
            format!("状态词不在闭集里：`{word}`（只有 未落 / 已落 / 已豁免）"),
        ))?),
    };
    Ok(EditArgs {
        id,
        state,
        gap,
        now,
        file,
    })
}

/// 新差距与四个谓词：给定了就用给定的；没给且标已落就写 —；否则保留旧的。
fn next_gap(
    old_gap: &str,
    state: cog_core::contract::ledger_item::LedgerState,
    given: Option<&str>,
) -> Result<String, (i32, String)> {
    use cog_core::contract::ledger_item::{LedgerState, EMPTY_GAP};
    let gap = match given.map(str::trim) {
        Some(given) => given.to_string(),
        None if state == LedgerState::Reached => "—".to_string(),
        None => old_gap.to_string(),
    };
    if state == LedgerState::Reached && !EMPTY_GAP.contains(&gap.as_str()) {
        return Err((
            2,
            format!("已落要求差距为空（`—`）：现在写的是「{gap}」——没做完就先别标已落"),
        ));
    }
    if state != LedgerState::Reached && EMPTY_GAP.contains(&gap.as_str()) {
        return Err((
            2,
            format!(
                "{} 的行要写差距（还缺什么）：现在差距是空的",
                state.as_str()
            ),
        ));
    }
    Ok(gap)
}

/// 任务图里的单行编辑：读那一行、按同一套谓词判、写回定义事实、再读回来逐格比。
async fn graph_edit(
    args: &[String],
    backend: Option<&dyn cog_core::StateBackend>,
    workspace: &str,
) -> i32 {
    use cog_core::contract::ledger_item::LedgerState;

    let parsed = match parse_edit_args(args) {
        Ok(parsed) => parsed,
        Err((code, message)) => {
            eprintln!("ledger edit: {message}");
            return code;
        }
    };
    let Some(backend) = backend else {
        eprintln!("ledger edit: {}", missing_backend_message(workspace));
        return 2;
    };
    let task = match backend.dag_get_task(workspace, &parsed.id).await {
        Ok(Some(task)) => task,
        Ok(None) => {
            eprintln!("ledger edit: 任务图里没有 `{}` 这一条", parsed.id);
            return 2;
        }
        Err(error) => {
            eprintln!("ledger edit: 任务图读不到（{error}）");
            return 2;
        }
    };
    let Some(item) = task.ledger_item() else {
        eprintln!(
            "ledger edit: `{}` 不是一条五格行（没有终态／现在／差距）",
            parsed.id
        );
        return 2;
    };
    let (old_gap, old_suffix) = gap_and_touches(&item.gap);
    // 调用方给的差距若自己也带着触点尾巴，那个尾巴替换旧的，不叠加。
    let (given_gap, given_suffix) = match parsed.gap.as_deref() {
        Some(given) => {
            let (gap, suffix) = gap_and_touches(given);
            (Some(gap), suffix)
        }
        None => (None, String::new()),
    };
    let suffix = if given_suffix.is_empty() {
        old_suffix
    } else {
        given_suffix
    };
    let old_state = item.state;
    let new_state = parsed.state.unwrap_or(old_state);
    let new_gap = match next_gap(&old_gap, new_state, given_gap.as_deref()) {
        Ok(gap) => gap,
        Err((code, message)) => {
            eprintln!("ledger edit: {message}");
            return code;
        }
    };
    let new_now = parsed.now.clone().unwrap_or_else(|| task.now.clone());
    let mut updated = task.clone();
    updated.now = new_now.clone();
    updated.gap = if suffix.is_empty() {
        new_gap.clone()
    } else {
        format!("{new_gap} {suffix}")
    };
    if parsed.state.is_some() {
        updated.status = match new_state {
            LedgerState::Reached => cog_core::TaskStatus::Completed,
            LedgerState::Exempt => cog_core::TaskStatus::Cancelled,
            LedgerState::Open => cog_core::TaskStatus::Pending,
        };
    }
    if let Err(error) = backend.dag_set_task(workspace, &parsed.id, &updated).await {
        eprintln!("ledger edit: 写不进任务图（{error}）");
        return 2;
    }
    match backend.dag_get_task(workspace, &parsed.id).await {
        Ok(Some(read)) => {
            let back = read.ledger_item();
            let same = back
                .as_ref()
                .map(|item| {
                    let (gap, _) = gap_and_touches(&item.gap);
                    gap == new_gap
                        && item.state == new_state
                        && (parsed.now.is_none() || item.now == new_now)
                })
                .unwrap_or(false);
            if !same {
                eprintln!(
                    "ledger edit: 写完读回来不是同一个状态（`{}`）——这一笔没有生效",
                    parsed.id
                );
                return 5;
            }
        }
        _ => {
            eprintln!(
                "ledger edit: 写完读不回来（`{}`）——这一笔没有生效",
                parsed.id
            );
            return 5;
        }
    }
    println!(
        "{} {} -> {}（任务图，差距：{}；现在：{}）",
        parsed.id,
        old_state.as_str(),
        new_state.as_str(),
        new_gap,
        new_now
    );
    0
}

/// 单行编辑：只改被点名的那一条记录，其余字节原样。
///
/// 这是从前 `scripts/operator/operator-row-edit.sh` 那一格的能力，落进命令面：
/// 台账与宿主面共用一棵树、几个人同时在写，整份读回再整份写回会把别人几秒前的
/// 原地编辑静默抹掉（没有冲突、没有 reject，他的改动只是「从来不存在」）。所以这里
/// 只做四件事，每一件都能单独判：
///
/// 1. 按**五格行**定位：第一格等于 id、且恰好五格；零条与孪生多条都拒（一条记录
///    只有一个状态，孪生时改哪一条都是猜）。
/// 2. 写之前用 `LedgerItem` 的同一套谓词判结果：状态词闭集、已落要求差距为空
///    （`EMPTY_GAP`）、没落要求差距非空。判红就整笔放弃，盘上仍是原样。
/// 3. 落盘之前再读一次盘，与第一次读到的**字节**不同就放弃（exit 4）——不说
///    「谁的改动更新」，那需要写者的意图，盘上没有。
/// 4. 同目录临时文件 + `rename`，读者不会读到半份表；`｜ touches: …` 后缀原样保留。
///
/// 退出码：0 写入完成 / 2 用法不对、台账读不到、没有这一条或有孪生 / 4 读之后
/// 盘上变过（放弃）。
pub fn edit_args(args: Vec<String>) -> i32 {
    match edit_outcome(&args) {
        Ok(summary) => {
            println!("{summary}");
            0
        }
        Err((code, message)) => {
            eprintln!("ledger edit: {message}");
            code
        }
    }
}

fn md_cells(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// 差距那一格里的 `｜ touches: …` 后缀：它属于这一条记录，不属于差距。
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

fn edit_outcome(args: &[String]) -> Result<String, (i32, String)> {
    use cog_core::contract::ledger_item::LedgerState;

    let parsed = parse_edit_args(args)?;
    let id = parsed.id.clone();
    let path = match parsed.file.clone() {
        Some(path) => path,
        None => ledger_path().map_err(|error| (2, error))?,
    };
    let before = std::fs::read_to_string(&path)
        .map_err(|error| (2, format!("台账读不到 {}：{error}", path.display())))?;
    let hits: Vec<usize> = before
        .lines()
        .enumerate()
        .filter(|(_, line)| {
            line.trim_start().starts_with('|')
                && md_cells(line).first().map(String::as_str) == Some(id.as_str())
        })
        .map(|(number, _)| number)
        .collect();
    if hits.is_empty() {
        return Err((2, format!("台账里没有 `{id}` 这一条")));
    }
    if hits.len() > 1 {
        return Err((
            2,
            format!(
                "`{id}` 有 {} 条同名记录（行 {}）：一条记录只有一个状态，改哪一条都是猜",
                hits.len(),
                hits.iter()
                    .map(|n| (n + 1).to_string())
                    .collect::<Vec<_>>()
                    .join("、")
            ),
        ));
    }
    let number = hits[0];
    let mut lines: Vec<String> = before.lines().map(str::to_string).collect();
    let cells = md_cells(&lines[number]);
    if cells.len() != 5 {
        return Err((
            2,
            format!(
                "`{id}` 这一行有 {} 格，不是五格台账行（旧三格行先补成五格再改）",
                cells.len()
            ),
        ));
    }
    let old_state = LedgerState::parse(cells[4].trim()).ok_or((
        2,
        format!(
            "`{id}` 的状态词 `{}` 不在闭集里：这一行先修好再改",
            cells[4]
        ),
    ))?;
    let new_state = parsed.state.unwrap_or(old_state);
    let (old_gap, old_suffix) = split_gap_suffix(&cells[3]);
    let (given_gap, given_suffix) = match parsed.gap.as_deref() {
        Some(given) => {
            let (gap, suffix) = gap_and_touches(given);
            (Some(gap), suffix)
        }
        None => (None, String::new()),
    };
    let suffix = if given_suffix.is_empty() {
        old_suffix
    } else {
        given_suffix
    };
    let new_gap = next_gap(&old_gap, new_state, given_gap.as_deref())?;
    let new_now = parsed.now.clone().unwrap_or_else(|| cells[2].clone());
    let mut new_cells = cells.clone();
    new_cells[2] = new_now.clone();
    new_cells[3] = if suffix.is_empty() {
        new_gap.clone()
    } else {
        format!("{new_gap} {suffix}")
    };
    new_cells[4] = new_state.as_str().to_string();
    lines[number] = format!("| {} |", new_cells.join(" | "));
    let mut after = lines.join("\n");
    if before.ends_with('\n') {
        after.push('\n');
    }
    let items = cog_core::contract::ledger_item::parse_md(&after)
        .map_err(|error| (5, format!("改完这一行台账读不成：{error}（盘上仍是原样）")))?;
    let reads_back = items.iter().any(|item| {
        item.id == id && item.state == new_state && (parsed.now.is_none() || item.now == new_now)
    }) || (parsed.now.is_none()
        && new_state == LedgerState::Reached
        && cog_core::contract::ledger_item::reached_ids(&after).contains(&id));
    if !reads_back {
        return Err((
            5,
            format!(
                "改完之后 `{id}` 读不回 {}：这一笔没有生效，盘上仍是原样",
                new_state.as_str()
            ),
        ));
    }
    if let Ok(hook) = std::env::var("COGNEVA_LEDGER_EDIT_BEFORE_WRITE") {
        let _ = std::process::Command::new("sh")
            .arg("-c")
            .arg(&hook)
            .status();
    }
    let on_disk = std::fs::read_to_string(&path)
        .map_err(|error| (2, format!("台账读不到 {}：{error}", path.display())))?;
    if on_disk != before {
        return Err((
            4,
            format!(
                "{} 在读完之后变过（别人的原地编辑）：这一笔放弃，盘上是他写的那一份",
                path.display()
            ),
        ));
    }
    // 整份替换只走 `cog_core::atomic_write` 一条实现：临时名、权限、fsync 与 rename
    // 的次序都在它里面。台账不能重算，所以选断电也成立的那一档。
    cog_core::atomic_write::write_bytes(
        &path,
        after.as_bytes(),
        cog_core::atomic_write::Durability::SurvivesPowerLoss,
    )
    .map_err(|error| (2, format!("写不进 {}：{error}", path.display())))?;
    Ok(format!(
        "{id} {} -> {}（行 {}，差距：{}；现在：{}）",
        old_state.as_str(),
        new_state.as_str(),
        number + 1,
        new_gap,
        new_now
    ))
}

/// `cogneva ledger gate`：推之前的那一问——这一轮开门时钉下的那一批，做完了没有。
///
/// 判据与带外那道门是同一句话（属主 2026-11-21）：「做完了」只认台账上这一行自己写的
/// 状态——`已落` 且差距为空；触点动过不算（碰巧落在同一条路径上的改动与做了一半的改动
/// 在触点判据下同形）。没做完的那些要么整批做完，要么在 `Split:` 里**逐条点名**，
/// 理由必须过四条判据里能机检的三条。
///
/// 返回码分开：0 允许、1 拒、2 读不到。「读不到」不能印成「允许」，也不能印成「拒」。
pub async fn gate(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    let outcome = gate_verdict(events, backend).await;
    match outcome {
        GateOutcome::Allow(summary) => {
            println!("{summary}");
            0
        }
        GateOutcome::Refuse(message) => {
            eprintln!("{message}");
            1
        }
        GateOutcome::Unreadable(message) => {
            eprintln!("ledger: {message}");
            2
        }
    }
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
        None => ledger_repo().and_then(|repo| round_code_rev(&repo)),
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

/// 台账所在的那个 git 仓（台账不在 git 里：`None`）。
fn ledger_repo() -> Option<String> {
    let path = ledger_path().ok()?;
    let dir = path.parent()?.display().to_string();
    let (repo, ok) = git(&dir, &["rev-parse", "--show-toplevel"]);
    (ok && !repo.is_empty()).then_some(repo)
}

/// 轮书上记着的代码 rev（没有开着一轮或读不到：`None`）。
pub fn active_round_code_rev(repo: &str) -> Option<String> {
    round_code_rev(repo)
}

fn round_code_rev(repo: &str) -> Option<String> {
    let (sha, ok) = git(repo, &["rev-parse", "--verify", "--quiet", ROUND_REF]);
    if !ok || sha.is_empty() {
        return None;
    }
    let (body, ok) = git(repo, &["cat-file", "-p", &sha]);
    if !ok {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(&body)
        .ok()?
        .get("code_rev")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// 当前开着的一轮，事件流优先；没有事件流时才读旧的 git 记录（带外文件台账的
/// 兼容读面）。读不到与「没有开着的一轮」分开：前者是 `Err`，不能折成 `None`。
async fn current_round_payload(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    view: &LedgerView,
) -> Result<Option<serde_json::Value>, String> {
    if let Some(events) = events {
        return match events.current().await {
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
        };
    }
    let Some(repo) = view.round_repo.as_deref() else {
        return Ok(None);
    };
    let (sha, ok) = git(repo, &["rev-parse", "--verify", "--quiet", ROUND_REF]);
    if !ok || sha.is_empty() {
        return Ok(None);
    }
    let (body, ok) = git(repo, &["cat-file", "-p", &sha]);
    if !ok {
        return Err(format!("{ROUND_REF} 的载荷读不出来"));
    }
    serde_json::from_str(&body)
        .map(Some)
        .map_err(|e| format!("{ROUND_REF} 的载荷读不出来：{e}"))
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

/// `cogneva ledger editing`：提交之前的那一问——这一遍编辑，台账上每条待办说的触点都动到了没有。
///
/// 与 [`gate`] 问的是同一件事的两个时刻：这一问管「编辑完了没有」（提交前），那一问管
/// 「到了终态没有」（推之前）。判据都是台账自己写的：这里只看触点，因为编辑还没结束，
/// 状态还不可能改；到了推的那一步，触点不再算数。
pub async fn editing(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    match editing_verdict(events, backend).await {
        GateOutcome::Allow(summary) => {
            println!("{summary}");
            0
        }
        GateOutcome::Refuse(message) => {
            eprintln!("{message}");
            1
        }
        GateOutcome::Unreadable(message) => {
            eprintln!("ledger: {message}");
            2
        }
    }
}

/// Parse the pinned batch id set out of a round payload.
fn round_batch_in_payload(
    payload: &serde_json::Value,
) -> Option<std::collections::HashSet<String>> {
    let ids: std::collections::HashSet<String> = payload
        .get("batch")
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    (!ids.is_empty()).then_some(ids)
}

/// The batch pinned by the open round (`refs/cogneva/round`), when present.
pub fn active_round_batch(repo: &str) -> Option<std::collections::HashSet<String>> {
    let (sha, ok) = git(repo, &["rev-parse", "--verify", "--quiet", ROUND_REF]);
    if !ok || sha.is_empty() {
        return None;
    }
    let (body, ok) = git(repo, &["cat-file", "-p", &sha]);
    if !ok {
        return None;
    }
    let payload: serde_json::Value = serde_json::from_str(&body).ok()?;
    round_batch_in_payload(&payload)
}

async fn editing_verdict(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> GateOutcome {
    let view = match load_view(backend).await {
        Ok(view) => view,
        Err(e) => return GateOutcome::Unreadable(e),
    };
    let payload = match current_round_payload(events, &view).await {
        Ok(Some(payload)) => payload,
        Ok(None) => return GateOutcome::Unreadable("没有开着的一轮：这一步判不了".into()),
        Err(e) => return GateOutcome::Unreadable(e),
    };
    let code_rev = payload
        .get("code_rev")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let tree = std::env::current_dir()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let touched: Vec<String> = match git(&tree, &["diff", "--name-only", &code_rev]) {
        (out, true) => out
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
        _ => return GateOutcome::Unreadable(format!("工作树的改动读不到（对比 {code_rev}）")),
    };
    let Some(batch_ids) = round_batch_in_payload(&payload) else {
        return GateOutcome::Unreadable("轮书里没有批次".into());
    };
    let pairs: Vec<(String, Vec<String>)> = view
        .items
        .iter()
        .filter(|i| i.is_in_batch() && batch_ids.contains(&i.id))
        .map(|i| {
            (
                i.id.clone(),
                view.touches.get(&i.id).cloned().unwrap_or_default(),
            )
        })
        .collect();
    match judge_editing(&pairs, &touched) {
        Ok(()) => {
            // 逐条印「可以 id」：调用方（`cogneva batch-edit`）要知道这一批是哪几条，
            // 一个总数说不出「谁」。
            for (id, _) in &pairs {
                println!("可以 {id}");
            }
            GateOutcome::Allow(format!("ledger: 这一批 {} 条的触点都动到了。", pairs.len()))
        }
        Err(missing) => GateOutcome::Refuse(format!(
            "pre-commit（批次）：这一轮的批还没编辑完，先别提交。\n  {}",
            missing.join("\n  ")
        )),
    }
}

/// 每一条的触点都动到了没有。没有触点的条目**不在这里判**（它是台账读不出来那一类，
/// `parse_md` 之前就点了名）；这里只回答「写了触点的，动到了没有」。
pub fn judge_editing(
    items: &[(String, Vec<String>)],
    touched: &[String],
) -> Result<(), Vec<String>> {
    let hit = |path: &str| {
        let p = path.trim_end_matches('/');
        touched
            .iter()
            .any(|f| f == p || f.starts_with(&format!("{p}/")))
    };
    let mut missing = Vec::new();
    for (id, paths) in items {
        if paths.is_empty() {
            continue;
        }
        if !paths.iter().any(|p| hit(p)) {
            missing.push(format!("TODO {id}（触点 {} 一处都没动）", paths.join("、")));
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing)
    }
}

/// 这一批做完了没有。IO 与判定分开：判定是纯函数，能拿夹具逐条问。
async fn gate_verdict(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> GateOutcome {
    let view = match load_view(backend).await {
        Ok(view) => view,
        Err(e) => return GateOutcome::Unreadable(e),
    };
    let payload = match current_round_payload(events, &view).await {
        Ok(Some(payload)) => payload,
        Ok(None) => {
            return GateOutcome::Unreadable(
                "事件流里没有开着的一轮（先 `cogneva ledger open`）".into(),
            )
        }
        Err(e) => return GateOutcome::Unreadable(e),
    };
    gate_verdict_payload(&view, payload)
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

/// 台账每一行写着它要动哪些文件（`｜ touches: a, b`）。判第 3 条理由要用。
pub fn touches_by_id(text: &str) -> std::collections::HashMap<String, Vec<String>> {
    let mut out = std::collections::HashMap::new();
    for line in text.lines() {
        let row = line.trim();
        if !row.starts_with('|') {
            continue;
        }
        let cells: Vec<&str> = row.trim_matches('|').split('|').map(str::trim).collect();
        if cells.len() < 5 {
            continue;
        }
        let Some(at) = row.find("touches:") else {
            continue;
        };
        if let Some(paths) = touches_of_suffix(&row[at..]) {
            out.insert(cells[0].to_string(), paths);
        }
    }
    out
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

    /// 没有声明台账时，读的是「没有一个地址」，不是某一份共享清单。
    ///
    /// 平台侧的变更账在库里（`change_ledger`），这里解析的是**这一台机器**上某个人
    /// 那一本。两者一旦互相回落，一边没写就会被另一边读成「没有待办」——那正是一次
    /// 静默的空转：活还在，只是没人看得见。两个方向都钉：没有声明 ⇒ 报错；声明的是
    /// 空行 ⇒ 也报错（空文件不等于零条待办）。
    #[test]
    fn an_undeclared_ledger_is_an_error_not_somebody_elses_list() {
        assert!(
            resolve_ledger_path(None, None, None).is_err(),
            "没有声明台账却解析出了一个地址：读到的会是别人的清单"
        );
        let dir = std::env::temp_dir().join(format!("ledger-empty-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let declared = dir.join("todo-ledger");
        std::fs::write(&declared, "\n").unwrap();
        assert!(
            resolve_ledger_path(None, None, Some(declared.as_path())).is_err(),
            "声明文件是空的却被读成了一个地址：这一台机器没有台账，不该读成「都做完了」"
        );
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
    }

    /// 带内开轮与 CLI 开轮读的是同一段判读：批是全部未完成那些，差距随行走。
    #[test]
    fn a_round_opened_from_inside_reads_the_same_batch_the_cli_does() {
        let text = "\
| 序号 | 终态 | 现在 | 差距 | 状态 |
|---|---|---|---|---|
| A1 | 到终态 | 没到 | 缺的是：接线 | 未落 |
| A2 | 到终态 | 到了 | — | 已落 |
| A3 | 到终态 | 没到 | 缺的是：用例 | 未落 |
";
        let items = cog_core::contract::ledger_item::parse_md(text).expect("这本台账读得懂");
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

    /// 书的载荷带着这一批、这一批每条的缺口、两个坐标与第一次开工的基准。
    #[test]
    fn the_round_payload_carries_the_batch_and_every_gap() {
        let batch = vec!["N01".to_string(), "N02".to_string()];
        let mut gaps = serde_json::Map::new();
        gaps.insert(
            "N01".into(),
            serde_json::Value::String("缺的是：接线".into()),
        );
        gaps.insert("N02".into(), serde_json::Value::String("—".into()));
        let payload = round_payload(
            &batch,
            &gaps,
            "abcdef123456",
            "fedcba654321",
            "111111111111",
        );
        assert_eq!(payload["batch"].as_array().map(|a| a.len()), Some(2));
        assert_eq!(payload["gaps"]["N01"], "缺的是：接线");
        assert_eq!(payload["ledger_rev"], "abcdef123456");
        assert_eq!(
            payload["first_rev"], "111111111111",
            "重钉不该清零「自开工以来」的基准"
        );
        assert!(payload["opened_at"]
            .as_str()
            .is_some_and(|s| s.contains('T')));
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

    /// 这个 worker 读它自己那一本：两个变量先于本机声明，`md:` 只是写法不是目录。
    #[test]
    fn the_ledger_address_is_resolved_in_one_order() {
        let declared = std::path::PathBuf::from("/nowhere/todo-ledger");
        assert_eq!(
            resolve_ledger_path(Some("md:/a/one.md"), Some("/b/two.md"), Some(&declared)),
            Ok(std::path::PathBuf::from("/a/one.md")),
            "两个变量都在时，前者优先，且 md: 不是路径的一部分"
        );
        assert_eq!(
            resolve_ledger_path(None, Some("/b/two.md"), Some(&declared)),
            Ok(std::path::PathBuf::from("/b/two.md"))
        );
        // 声明文件读不到：报「读不到」，不是回落到别的台账——两个工人读同一本，
        // 其中一边的活永远没人做。
        assert!(resolve_ledger_path(None, None, Some(&declared)).is_err());
        assert!(resolve_ledger_path(None, None, None).is_err());
    }

    /// 重钉：批次按新台账重算，而「自开工以来」的两个坐标留在第一次开工那一刻。
    /// 拿真仓问，因为这条判据读的是 ref 上那一份载荷。
    #[test]
    fn re_pinning_recomputes_the_batch_but_not_the_range() {
        let dir = std::env::temp_dir().join(format!("ledger-repin-{}", std::process::id()));
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
        std::fs::create_dir_all(&dir).unwrap();
        let d = dir.display().to_string();
        git(&d, &["init", "-q"]);
        git(&d, &["config", "user.email", "t@t"]);
        git(&d, &["config", "user.name", "t"]);
        std::fs::write(dir.join("ledger.md"), "| N01 | t | n | g | 未落 |\n").unwrap();
        git(&d, &["add", "-A"]);
        git(&d, &["commit", "-qm", "base"]);

        let gaps = serde_json::Map::new();
        let first = record_git_book(&d, &ids(&["N01"]), &gaps, "rev-A", "code-A").unwrap();
        assert_eq!(first["code_rev"], "code-A");
        assert_eq!(first["first_rev"], "rev-A");

        let again = record_git_book(&d, &ids(&["N01", "N02"]), &gaps, "rev-B", "code-B").unwrap();
        assert_eq!(again["code_rev"], "code-A", "重钉把「自开工以来」清零了");
        assert_eq!(again["first_rev"], "rev-A");
        assert_eq!(again["ledger_rev"], "rev-B", "批次没有按新台账重算");
        assert_eq!(again["batch"].as_array().map(|a| a.len()), Some(2));
        cog_core::ignore_lost!(std::fs::remove_dir_all(&dir));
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

    /// 触点动过才算编辑过；目录触点读作「它下面任何一个文件动了」。
    #[test]
    fn an_edit_is_done_when_every_touch_it_names_moved() {
        let items = vec![
            ("N01".to_string(), vec!["crates/a".to_string()]),
            ("N02".to_string(), vec!["crates/b/src/x.rs".to_string()]),
        ];
        assert_eq!(
            judge_editing(
                &items,
                &["crates/a/src/lib.rs".into(), "crates/b/src/x.rs".into()]
            ),
            Ok(())
        );
        let missing = judge_editing(&items, &["crates/a/src/lib.rs".into()]).unwrap_err();
        assert_eq!(missing.len(), 1);
        assert!(missing[0].contains("N02"), "{missing:?}");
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
            let mut task = Task::new(
                id,
                TaskType::Custom("ledger_item".into()),
                serde_json::json!({}),
            );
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
    }

    /// 库连上了而一条也没有 = 0 条（`Ok` 的空视图）；读不到是 `Err`。两者不混。
    #[test]
    fn an_empty_task_graph_is_zero_rows_not_an_unreadable_ledger() {
        let view = LedgerView::from_tasks("任务图 empty".into(), &[], None);
        assert!(view.items.is_empty());
        assert!(view.reached.is_empty() && view.exempt.is_empty());
        assert_eq!(view.origin, "任务图 empty");
    }

    fn scratch_ledger(name: &str, body: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cogneva-ledger-edit-{name}-{}", std::process::id()));
        cog_core::ignore_lost!(std::fs::create_dir_all(&dir));
        let path = dir.join("ledger.md");
        std::fs::write(&path, body).expect("写不出临时台账");
        path
    }

    fn edit(path: &std::path::Path, tail: &[&str]) -> i32 {
        let mut args = vec!["--file".to_string(), path.display().to_string()];
        args.extend(tail.iter().map(|s| s.to_string()));
        edit_args(args)
    }

    /// 只改点名的那一条：前后两条逐字节不动，`｜ touches: …` 后缀跟着这一条走。
    #[test]
    fn an_edit_touches_one_record_and_leaves_the_rest_byte_identical() {
        let body = "\
| N1 | 终态一 | 现在一 | 差距一 ｜ touches: a.rs | 未落 |
| N2 | 终态二 | 现在二 | 差距二 ｜ touches: b.rs | 未落 |
| N3 | 终态三 | 现在三 | — ｜ touches: c.rs | 已落 |
";
        let path = scratch_ledger("one", body);
        let code = edit(&path, &["N2", "--status", "已落"]);
        assert_eq!(code, 0);
        let after = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = after.lines().collect();
        assert_eq!(
            lines[0],
            "| N1 | 终态一 | 现在一 | 差距一 ｜ touches: a.rs | 未落 |"
        );
        assert_eq!(
            lines[2],
            "| N3 | 终态三 | 现在三 | — ｜ touches: c.rs | 已落 |"
        );
        assert_eq!(
            lines[1],
            "| N2 | 终态二 | 现在二 | — ｜ touches: b.rs | 已落 |"
        );
        assert!(cog_core::contract::ledger_item::reached_ids(&after).contains(&"N2".to_string()));
    }

    /// 只改「现在」那一格：状态与差距原地不动。台账迁进任务图之后，这一格是
    /// 下一位读者唯一的进度来源；没有它，命令面只能改状态，进度就得靠提交历史去猜。
    #[test]
    fn an_edit_can_move_only_the_now_cell() {
        let body = "| N1 | 终态 | 旧现在 | 差距 ｜ touches: a.rs | 未落 |\n";
        let path = scratch_ledger("now", body);
        assert_eq!(edit(&path, &["N1", "--now", "新现在"]), 0);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "| N1 | 终态 | 新现在 | 差距 ｜ touches: a.rs | 未落 |\n"
        );
        // 什么也没点：不是一次空操作的成功，是没说要改什么。
        assert_eq!(edit(&path, &["N1"]), 2);
    }

    /// 调用方在 `--gap` 里自己也带触点尾巴：替换旧的，不叠加成两条。
    #[test]
    fn an_edit_gap_replaces_the_touches_suffix_it_carries() {
        let body = "| N1 | 终态 | 现在 | 差距 ｜ touches: a.rs | 未落 |\n";
        let path = scratch_ledger("suffix", body);
        assert_eq!(edit(&path, &["N1", "--gap", "新差距 ｜ touches: c.rs"]), 0);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "| N1 | 终态 | 现在 | 新差距 ｜ touches: c.rs | 未落 |\n"
        );
    }

    /// 孪生两条同 id：改哪一条都是猜，整笔拒，盘上原样。
    #[test]
    fn a_duplicate_id_is_refused_and_the_file_is_left_alone() {
        let body = "\
| N1 | 终态 | 现在 | 差距 ｜ touches: a.rs | 未落 |
| N1 | 终态 | 现在 | 差距 ｜ touches: b.rs | 未落 |
";
        let path = scratch_ledger("twin", body);
        assert_eq!(edit(&path, &["N1", "--status", "已落"]), 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
    }

    /// 谓词与 `LedgerItem` 同一套：已落要空差距，没落要有差距，状态词在闭集里，
    /// 旧的三格行不收。四种坏法各自拒，盘上原样。
    #[test]
    fn the_shape_predicates_refuse_before_anything_is_written() {
        let body = "\
| N1 | 终态 | 现在 | 差距 ｜ touches: a.rs | 未落 |
";
        let path = scratch_ledger("shape", body);
        assert_eq!(edit(&path, &["N1", "--status", "已落", "--gap", "还差"]), 2);
        assert_eq!(edit(&path, &["N1", "--status", "done"]), 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        let empty = "\
| N1 | 终态 | 现在 |  ｜ touches: a.rs | 未落 |
";
        let path = scratch_ledger("empty", empty);
        assert_eq!(edit(&path, &["N1", "--status", "已豁免"]), 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), empty);
        let old = "\
| N2 | 旧格式 | 未落 | 判据 ｜ touches: b.rs |
";
        let path = scratch_ledger("three", old);
        assert_eq!(edit(&path, &["N2", "--status", "已落"]), 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    }

    /// 读完之后盘上被别处改过：放弃这一笔，盘上留的是对方那一份。
    #[test]
    fn a_file_that_changed_after_the_read_is_not_overwritten() {
        let body = "\
| N1 | 终态 | 现在 | 差距 ｜ touches: a.rs | 未落 |
";
        let path = scratch_ledger("raced", body);
        let hook = format!(
            "printf '| N9 | 别人 | 现在 | 差距 | 未落 |\\n' >> '{}'",
            path.display()
        );
        // SAFETY: 测试进程单线程跑这一格，环境变量不跨用例共享（名字带用例自己的路径）。
        std::env::set_var("COGNEVA_LEDGER_EDIT_BEFORE_WRITE", &hook);
        let code = edit(&path, &["N1", "--status", "已落"]);
        std::env::remove_var("COGNEVA_LEDGER_EDIT_BEFORE_WRITE");
        assert_eq!(code, 4);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("| N1 | 终态 | 现在 | 差距 ｜ touches: a.rs | 未落 |"));
        assert!(after.contains("| N9 | 别人"));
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

/// 书：这一轮钉在哪一版台账上。载荷是 JSON，住在台账那个仓的 `refs/cogneva/round`。
pub const ROUND_REF: &str = "refs/cogneva/round";

/// 带内的开轮：进化循环与人对平台做的事走同一段代码、同一本书。
///
/// 与 `cogneva ledger open` 的差别只有一处：它不打印、不读命令行，把成败交回调用方。
/// 循环在开跑之前调它，于是「先开一条轮」不再是带外那一步——带内没有短路可走。
/// 台账不在 git 仓里时它明确报错（那一轮钉不到任何一版上），由调用方决定是停还是留日志。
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
    let (batch, gaps) = batch_and_gaps(&view.items, asked)?;
    if batch.is_empty() {
        return Ok(batch);
    }
    if let Some(events) = events {
        let (code_rev, _) = git(
            &std::env::current_dir()
                .map(|d| d.display().to_string())
                .unwrap_or_default(),
            &["rev-parse", "HEAD"],
        );
        let round = event_round(&batch, &code_rev);
        return match events.open(&round).await {
            Ok(()) => Ok(batch),
            Err(e) => Err(format!("这一轮没写进事件流：{e}")),
        };
    }
    let Some(repo) = view.round_repo else {
        return Err("台账地址不在一个 git 仓里：这一轮钉不到任何一版上".to_string());
    };
    let (ledger_rev, ok) = git(&repo, &["rev-parse", "HEAD"]);
    if !ok {
        return Err(format!("台账仓读不到 HEAD（{repo}）"));
    }
    let (code_rev, _) = git(
        &std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        &["rev-parse", "HEAD"],
    );
    record_git_book(&repo, &batch, &gaps, &ledger_rev, &code_rev)?;
    Ok(batch)
}

/// 台账条目 →（这一轮的批，每条的差距）。批是**全部未完成**那些，与 CLI 同一段判读。
fn batch_and_gaps(
    items: &[cog_core::contract::ledger_item::LedgerItem],
    asked: Option<&[String]>,
) -> Result<(Vec<String>, serde_json::Map<String, serde_json::Value>), String> {
    let selected = cog_core::contract::ledger_item::select_batch(items, asked)?;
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
    let repo = view.round_repo.clone().unwrap_or_default();
    let ok = !repo.is_empty();
    // 显式批次：`--batch S19,S20`。默认仍是「全部未完成」；点错一个标记就开不出轮，
    // 不静默丢掉它——那一轮会带着一个缺条目的批走完全部验证。
    let asked = match asked_batch() {
        Ok(asked) => asked,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    let selected =
        match cog_core::contract::ledger_item::select_batch(&view.items, asked.as_deref()) {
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
    let gaps: serde_json::Map<String, serde_json::Value> = selected
        .iter()
        .map(|i| (i.id.clone(), serde_json::Value::String(i.gap.clone())))
        .collect();
    // 事件流是轮次的正本：只要它有，这一轮就写在这里，不再写 git 旧记录。
    if events.is_some() || !ok || repo.is_empty() {
        let Some(events) = events else {
            eprintln!(
                "ledger: 台账地址不在一个 git 仓里，也没有事件流那本书：这一轮钉不到任何一版上"
            );
            return 2;
        };
        let (code_rev, _) = git(
            &std::env::current_dir()
                .map(|d| d.display().to_string())
                .unwrap_or_default(),
            &["rev-parse", "HEAD"],
        );
        let round = event_round(&batch, &code_rev);
        return match events.open(&round).await {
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
        };
    }
    let (ledger_rev, ok) = git(&repo, &["rev-parse", "HEAD"]);
    if !ok {
        eprintln!("ledger: 台账仓读不到 HEAD（{repo}）");
        return 2;
    }
    let (code_rev, _) = git(
        &std::env::current_dir()
            .map(|d| d.display().to_string())
            .unwrap_or_default(),
        &["rev-parse", "HEAD"],
    );
    let payload = match record_git_book(&repo, &batch, &gaps, &ledger_rev, &code_rev) {
        Ok(payload) => payload,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    println!(
        "ledger: 轮开在 {}@{}，这一批 {} 条",
        ROUND_REF,
        payload["ledger_rev"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(12)
            .collect::<String>(),
        payload["batch"].as_array().map(|a| a.len()).unwrap_or(0)
    );
    0
}

/// 把这一轮的书写进 git 那本，返回写进去的载荷。
///
/// **重钉不改量程，两个坐标都不改**：批次清单按新台账重算（这是重钉的用途），而
/// 「自开工以来改了什么」的基准必须留在第一次开工那一刻。2026-11-21 实测：只护住
/// `first_rev` 而让 `code_rev` 跟着重钉走，结果 33 条里只有 1 条读作「动过」——
/// 重钉一次，做过的活全部变回没做。
fn record_git_book(
    repo: &str,
    batch: &[String],
    gaps: &serde_json::Map<String, serde_json::Value>,
    ledger_rev: &str,
    fresh_code_rev: &str,
) -> Result<serde_json::Value, String> {
    let code_rev =
        existing_payload_field(repo, "code_rev").unwrap_or_else(|| fresh_code_rev.to_string());
    let first_rev =
        existing_payload_field(repo, "first_rev").unwrap_or_else(|| ledger_rev.to_string());
    let payload = round_payload(batch, gaps, ledger_rev, &code_rev, &first_rev);
    let sha = write_book(repo, &payload.to_string()).map_err(|e| format!("{e}（{repo}）"))?;
    let (_, ok) = git(repo, &["update-ref", "--create-reflog", ROUND_REF, &sha]);
    if !ok {
        return Err(format!("{ROUND_REF} 没写成"));
    }
    Ok(payload)
}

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
fn round_payload(
    batch: &[String],
    gaps: &serde_json::Map<String, serde_json::Value>,
    ledger_rev: &str,
    code_rev: &str,
    first_rev: &str,
) -> serde_json::Value {
    serde_json::json!({
        "event_id": format!("round-{}", ledger_rev.chars().take(12).collect::<String>()),
        "ledger_rev": ledger_rev,
        "code_rev": code_rev,
        "batch": batch,
        "gaps": gaps,
        "first_rev": first_rev,
        "opened_at": chrono::Utc::now().to_rfc3339(),
    })
}

/// 书里已经记着的那一格（没有书、读不到、或那一格是空的：`None`）。
fn existing_payload_field(repo: &str, key: &str) -> Option<String> {
    let (sha, ok) = git(repo, &["rev-parse", "--verify", "--quiet", ROUND_REF]);
    if !ok || sha.is_empty() {
        return None;
    }
    let (body, ok) = git(repo, &["cat-file", "-p", &sha]);
    if !ok {
        return None;
    }
    let value = serde_json::from_str::<serde_json::Value>(&body).ok()?;
    value
        .get(key)?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `cogneva ledger close`：把这一轮合上，并把「这一批真有这么大」记成一行读数。
///
/// 关轮不改批：书里写着开门那一刻的清单，这里只加一个 `closed_at`。读数文件记的是
/// **书里那一批**的大小——它是 `Split: 4`（一次读不完）的界，按关轮那一刻现算的批
/// （已全部到终态，故为空）记，那条读数就永远是 0。
pub async fn close(
    events: Option<&std::sync::Arc<dyn cog_core::RoundEvents>>,
    backend: Option<&dyn cog_core::StateBackend>,
) -> i32 {
    // 轮书在哪由台账地址决定；五格读不到不该挡住「把这一轮合上」——下面读不到时
    // 照关，只把那条读数留空（与文件读不到时同一条路）。
    let view = match load_view(backend).await {
        Ok(view) => Some(view),
        Err(error) => {
            eprintln!("ledger: 五格读不到（{error}）——这一轮照关，读数留空");
            None
        }
    };
    let repo = view
        .as_ref()
        .and_then(|view| view.round_repo.clone())
        .unwrap_or_default();
    // 有事件流时它永远是正本：关轮就是把当前开着的那一轮记成 closed。
    if events.is_some() || repo.is_empty() {
        let Some(events) = events else {
            eprintln!("ledger: 台账地址不在一个 git 仓里，也没有事件流那本书");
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
        return match events.close(&current.round, &actor).await {
            Ok(()) => {
                println!(
                    "ledger: 这一轮关了（事件流，{}，{} 条）",
                    current.round,
                    current.batch.len()
                );
                0
            }
            Err(e) => {
                eprintln!("ledger: 这一轮没关成：{e}");
                2
            }
        };
    }
    let (sha, ok) = git(&repo, &["rev-parse", "--verify", "--quiet", ROUND_REF]);
    if !ok || sha.is_empty() {
        eprintln!("ledger: 没有开着的一轮");
        return 1;
    }
    let (body, ok) = git(&repo, &["cat-file", "-p", &sha]);
    let mut payload: serde_json::Value = match ok.then(|| serde_json::from_str(&body)).transpose() {
        Ok(Some(v)) => v,
        _ => {
            eprintln!("ledger: {ROUND_REF} 的载荷读不出来");
            return 2;
        }
    };
    if payload.get("closed_at").and_then(|v| v.as_str()).is_some() {
        eprintln!("ledger: 这一轮已经关了");
        return 1;
    }
    let now = chrono::Utc::now().to_rfc3339();
    if let Some(obj) = payload.as_object_mut() {
        obj.insert("closed_at".into(), serde_json::Value::String(now.clone()));
    }
    let new_sha = match write_book(&repo, &payload.to_string()) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("ledger: {e}");
            return 2;
        }
    };
    if !git(
        &repo,
        &["update-ref", "--create-reflog", ROUND_REF, &new_sha],
    )
    .1
    {
        eprintln!("ledger: {ROUND_REF} 没写成");
        return 2;
    }
    let batch: Vec<String> = payload
        .get("batch")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let first_rev = payload
        .get("first_rev")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    // 读数记的是「这个宿主收过多少条一批」：只数这一批里**真的到了终态**的那几条。
    // 书里钉的是开门那一刻的批，没做完的那几条留到后面的轮，不算这一轮读到过。
    // 2026-11-24 实测：钉 81 条、到位 21 条的轮若照钉的量记 81，下一次 `Split: 4`
    // 的界就被抬到 81——此后没有一轮满足得了它，这条界等于作废。
    let reached: std::collections::HashSet<String> = match &view {
        Some(view) => view.reached.clone(),
        None => {
            eprintln!(
                "ledger: 五格读不到——这一轮关了，但那条界没有新增样本（量不到，不当成 0，也不当成 {}）",
                batch.len()
            );
            println!("ledger: 这一轮关了，本批 {} 条（读数没写）", batch.len());
            return 0;
        }
    };
    let done = reached_of(&batch, &reached);
    let line = closed_round_line(&now, &first_rev, &done);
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
        "ledger: 这一轮关了，本批 {} 条，到了 {} 条",
        batch.len(),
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

/// 把一份载荷写成 blob 并返回它的 sha。
fn write_book(repo: &str, body: &str) -> Result<String, String> {
    use std::io::Write;
    let mut child = std::process::Command::new("git")
        .args(["-C", repo, "hash-object", "-w", "--stdin"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("书写不进去：{e}"))?;
    child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(body.as_bytes())
        .map_err(|e| format!("书写不进去：{e}"))?;
    let out = child
        .wait_with_output()
        .map_err(|e| format!("书写不进去：{e}"))?;
    if !out.status.success() {
        return Err("书写不进去".to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}
