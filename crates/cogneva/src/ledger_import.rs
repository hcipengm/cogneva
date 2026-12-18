//! Markdown 台账退役：把五格表的一行读成一条任务，再写进任务图。
//!
//! 台账的五格是：序号、终态、现在、差距、状态。任务行的中心也是这五格（`id` 加
//! `terminal`／`now`／`gap`／`status`），所以这里只做搬运，不另造一种行。导入之后
//! 读法统一走 `cogneva` 的任务命令面，`specs/work-ledger-next.md` 可以删掉。

use std::path::Path;

use cog_core::{DesignDocRef, StateBackend as _, Task, TaskStatus, TaskType};

/// 状态词是否属于“还要做”的一类。`已落` 是历史，`已豁免` 是决定不做；
/// `--open-only` 只搬这两类以外的行。
pub fn should_import(status: &str, open_only: bool) -> bool {
    !open_only || matches!(status, "未落" | "待定")
}

/// 台账行在任务图里的 id。台账的序号只在各自文件内唯一（`L1`/`P2` 在几本账里重名），
/// 所以除历史入口 `work-ledger-next.md` 外，都用「文件名 + 序号」做命名空间。
pub fn task_id_for(file: &str, row_id: &str) -> String {
    let stem = Path::new(file)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("ledger");
    if stem == "work-ledger-next" {
        row_id.to_string()
    } else {
        format!("{stem}-{row_id}")
    }
}

/// 台账里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    pub id: String,
    pub terminal: String,
    pub now: String,
    pub gap: String,
    pub status: String,
    /// Optional sixth cell: `doc_path@source_rev#sha256` entries separated by `;`.
    pub design_docs: Vec<DesignDocRef>,
}

fn parse_design_doc_cell(cell: &str) -> Vec<DesignDocRef> {
    cell.split([';', '；'])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let (rest, sha256) = entry.rsplit_once('#').unwrap_or((entry, ""));
            let (doc_path, source_rev) = rest.rsplit_once('@').unwrap_or((rest, ""));
            DesignDocRef {
                doc_path: doc_path.trim().to_string(),
                source_rev: source_rev.trim().to_string(),
                sha256: sha256.trim().to_string(),
            }
        })
        .collect()
}

/// 新任务进 ready 前的终态合同：终态格必须写清判据、存量入口、touches、verifier。
/// 只检查“写没写这四个键”，不替人判断内容质量；缺键的任务不导入，免得又长出一条
/// 没有验收命令的模糊待办。全角/半角冒号都认。
pub fn contract_gaps(row: &LedgerRow) -> Vec<&'static str> {
    let has = |key: &str| {
        row.terminal.contains(&format!("{key}:")) || row.terminal.contains(&format!("{key}："))
    };
    ["判据", "存量入口", "touches", "verifier"]
        .into_iter()
        .filter(|key| !has(key))
        .collect()
}

/// 行号只许在一个来源文件里出现：台账的序号本是文件内编号，`task_id_for` 用文件名
/// 加行号做了命名空间，但两个来源文件用同一个行号（例如都叫 `D1`）仍会让任务事实
/// 上出现两个 `source_row=D1`，读的人无法从行号知道说的是哪一件活。新导入时查已有
/// 任务的 `(source_row, imported_from)`，同一个来源重导允许，另一个来源占用则拒收。
fn row_id_collisions(
    rows: &[LedgerRow],
    existing: &[(String, String)],
    source: &str,
) -> Vec<String> {
    let mut out = Vec::new();
    for row in rows {
        let mut other_sources: Vec<&str> = existing
            .iter()
            .filter(|(row_id, imported_from)| row_id == &row.id && imported_from != source)
            .map(|(_, imported_from)| imported_from.as_str())
            .collect();
        other_sources.sort_unstable();
        other_sources.dedup();
        if !other_sources.is_empty() {
            out.push(format!(
                "{} (already used by {})",
                row.id,
                other_sources.join(", ")
            ));
        }
    }
    out
}

/// 一行是不是五格表的数据行：以 `|` 包起来、第一格是「字母开头 + 至少一位数字」的编号。
/// 五本会话台账用了 `L1`/`P2`/`R20`/`CC32`/`WE00` 等前缀，不能只认 `N`/`S`——那会把整本账
/// 静默读成零行。
fn is_row(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with('|') {
        return false;
    }
    let Some(first) = trimmed.trim_matches('|').split('|').next() else {
        return false;
    };
    let first = first.trim();
    let mut chars = first.chars();
    let Some(head) = chars.next() else {
        return false;
    };
    head.is_ascii_alphabetic()
        && chars.clone().any(|c| c.is_ascii_digit())
        && chars.all(|c| c.is_ascii_alphanumeric())
}

/// 把一份五格表读成行。表头、分隔行与非数据行跳过；格数不是五行的行也跳过——
/// 读成缺格的待办比少一行更坏。
pub fn parse_rows(markdown: &str) -> Vec<LedgerRow> {
    let mut out = Vec::new();
    for line in markdown.lines() {
        if !is_row(line) {
            continue;
        }
        let cells: Vec<&str> = line
            .trim()
            .trim_matches('|')
            .split('|')
            .map(str::trim)
            .collect();
        if cells.len() != 5 && cells.len() != 6 {
            continue;
        }
        out.push(LedgerRow {
            id: cells[0].to_string(),
            terminal: cells[1].to_string(),
            now: cells[2].to_string(),
            gap: cells[3].to_string(),
            status: cells[4].to_string(),
            design_docs: cells
                .get(5)
                .map(|cell| parse_design_doc_cell(cell))
                .unwrap_or_default(),
        });
    }
    out
}

/// 五格 → 一条任务。状态词照台账的三种映射；不认识的状态词读成 `Pending`（未落），
/// 因为把它读成已完成会让一件没做完的活在世界里消失。
pub fn task_of(row: &LedgerRow, source: &str, task_id: &str) -> Task {
    let mut task = Task::new(
        task_id,
        TaskType::Custom(cog_core::contract::ledger_item::LEDGER_ITEM_KIND.into()),
        serde_json::json!({ "imported_from": source, "source_row": row.id }),
    );
    task = task.with_cells(row.terminal.clone(), row.now.clone(), row.gap.clone());
    task.design_docs = row.design_docs.clone();
    task.status = match row.status.as_str() {
        "已落" => TaskStatus::Completed,
        "已豁免" => TaskStatus::Cancelled,
        _ => TaskStatus::Pending,
    };
    task
}

/// `cogneva ledger-import <file> [workspace] [--open-only] [--require-contract] [--only L1,P2]`：把五格表写进任务图。
///
/// 写入口是状态后端的 `dag_set_task`：同一份 `Task`、同一条定义事实，不另造一种行。
/// 台账文件不在这里删——先影子对账（文件与库逐格相同），再由退役那一步删。
pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "ledger-import")
        .skip(1)
        .collect();
    let mut file: Option<String> = None;
    let mut workspace: Option<String> = None;
    let mut open_only = false;
    let mut require_contract = false;
    let mut only: Option<std::collections::HashSet<String>> = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--open-only" => open_only = true,
            "--require-contract" => require_contract = true,
            "--only" => {
                index += 1;
                let wanted = args
                    .get(index)
                    .ok_or("--only needs a comma-separated list of row ids")?;
                only = Some(
                    wanted
                        .split(',')
                        .map(str::trim)
                        .filter(|id| !id.is_empty())
                        .map(str::to_string)
                        .collect(),
                );
            }
            arg if arg.starts_with("--") => {
                return Err(format!("unknown option {arg}; usage: cogneva ledger-import <file> [workspace] [--open-only] [--require-contract] [--only L1,P2]").into())
            }
            arg if file.is_none() => file = Some(arg.to_string()),
            arg if workspace.is_none() => workspace = Some(arg.to_string()),
            arg => return Err(format!("unexpected argument {arg}").into()),
        }
        index += 1;
    }
    let file = file.ok_or(
        "usage: cogneva ledger-import <file> [workspace] [--open-only] [--require-contract] [--only L1,P2]",
    )?;
    let workspace = workspace
        .or_else(|| std::env::var(cog_core::env::WORKSPACE_ID).ok())
        .filter(|workspace| !workspace.trim().is_empty())
        .unwrap_or_else(|| "default".to_string());
    let markdown = std::fs::read_to_string(&file)?;
    let rows: Vec<LedgerRow> = parse_rows(&markdown)
        .into_iter()
        .filter(|row| should_import(&row.status, open_only))
        .filter(|row| only.as_ref().is_none_or(|wanted| wanted.contains(&row.id)))
        .collect();
    if rows.is_empty() {
        return Err("no five-cell rows found; nothing was written".into());
    }
    if require_contract {
        let missing: Vec<String> = rows
            .iter()
            .filter_map(|row| {
                let gaps = contract_gaps(row);
                (!gaps.is_empty()).then(|| format!("{} ({})", row.id, gaps.join(", ")))
            })
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "--require-contract: these rows lack 判据/存量入口/touches/verifier: {}",
                missing.join(", ")
            )
            .into());
        }
    }
    let database = std::env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| "set COGNEVA_DATABASE_URL to the task graph's database")?;
    let pool = sqlx::PgPool::connect(&database).await?;
    let existing_claims: Vec<(String, String)> = sqlx::query_as(
        "SELECT DISTINCT input::jsonb->>'source_row', input::jsonb->>'imported_from' \
           FROM task_definition_read \
          WHERE input LIKE '%\"source_row\"%' \
            AND input::jsonb->>'source_row' IS NOT NULL \
            AND input::jsonb->>'imported_from' IS NOT NULL",
    )
    .fetch_all(&pool)
    .await?;
    let collisions = row_id_collisions(&rows, &existing_claims, &file);
    if !collisions.is_empty() {
        return Err(format!(
            "ledger row ids are already used by another source; nothing was written: {}; \
             choose a row id that is globally unique across source files",
            collisions.join("; ")
        )
        .into());
    }
    let sync_state = cog_storage::doc_sync_state(&pool).await?;
    let mut design_problems = Vec::new();
    for row in &rows {
        let task_id = task_id_for(&file, &row.id);
        let task = task_of(row, &file, &task_id);
        if task.requires_design_docs() && task.design_docs.is_empty() {
            design_problems.push(format!("{}: design_doc_missing", row.id));
            continue;
        }
        for doc in &task.design_docs {
            if let Some(problem) = sync_state.ref_problem(doc) {
                design_problems.push(format!("{}: {problem}", row.id));
            }
        }
    }
    if !design_problems.is_empty() {
        return Err(format!(
            "design-document references are not verified; nothing was written: {}",
            design_problems.join("; ")
        )
        .into());
    }
    let backend = cog_storage::PostgresStateBackend::new(pool);
    let mut written = 0usize;
    let mut mismatched = 0usize;
    for row in &rows {
        let task_id = task_id_for(&file, &row.id);
        let task = task_of(row, &file, &task_id);
        backend.dag_set_task(&workspace, &task.id, &task).await?;
        // 影子对账：写完立刻读回，五格逐格比。读不回来或哪一格不同都算没对上。
        match backend.dag_get_task(&workspace, &task.id).await? {
            Some(read)
                if read.terminal == task.terminal
                    && read.now == task.now
                    && read.gap == task.gap
                    && read.status == task.status
                    && read.design_docs == task.design_docs => {}
            Some(read) => {
                mismatched += 1;
                eprintln!(
                    "ledger-import: {} did not read back as written (terminal {:?}/{:?}, now {:?}/{:?}, gap {:?}/{:?}, status {:?}/{:?})",
                    task.id,
                    read.terminal,
                    task.terminal,
                    read.now,
                    task.now,
                    read.gap,
                    task.gap,
                    read.status,
                    task.status
                );
            }
            None => {
                mismatched += 1;
                eprintln!(
                    "ledger-import: {} was written but cannot be read back",
                    task.id
                );
            }
        }
        written += 1;
    }
    if mismatched > 0 {
        return Err(format!(
            "{mismatched} of {written} row(s) did not read back as written; the ledger is not retired"
        )
        .into());
    }
    println!("ledger-import: {written} row(s) written and read back into workspace {workspace}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
| 序号 | 终态 | 现在 | 差距 | 状态 |
|---|---|---|---|---|
| N1 | 门是绿的 | 门红在格式 | 改格式 | 未落 |
| N2 | 账只剩一处 | 两处各写一份 | 删一份 | 已落 |
| N3 | 媒体上游入池 | 池里没有 | 等额度 | 已豁免 |
";

    #[test]
    fn a_five_cell_table_reads_into_rows() {
        let rows = parse_rows(TABLE);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].id, "N1");
        assert_eq!(rows[0].terminal, "门是绿的");
        assert_eq!(rows[0].now, "门红在格式");
        assert_eq!(rows[0].gap, "改格式");
        assert_eq!(rows[0].status, "未落");
    }

    #[test]
    fn the_five_cells_land_on_the_task_and_the_status_word_maps() {
        let rows = parse_rows(TABLE);
        let open = task_of(&rows[0], "specs/work-ledger-next.md", "N1");
        assert_eq!(open.id, "N1");
        assert_eq!(open.terminal, "门是绿的");
        assert_eq!(open.now, "门红在格式");
        assert_eq!(open.gap, "改格式");
        assert_eq!(open.status, TaskStatus::Pending);
        assert_eq!(
            task_of(&rows[1], "specs/work-ledger-next.md", "N2").status,
            TaskStatus::Completed
        );
        assert_eq!(
            task_of(&rows[2], "specs/work-ledger-next.md", "N3").status,
            TaskStatus::Cancelled
        );
    }

    #[test]
    fn a_sixth_cell_carries_structured_design_document_references() {
        let sha = "a".repeat(64);
        let table = format!(
            "| N4 | 终态 | 现在 | 差距 | 未落 | internal-docs/design.md@abc123#{sha}; internal-docs/spec.md@def456#{sha} |\n"
        );
        let rows = parse_rows(&table);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].design_docs.len(), 2);
        assert_eq!(rows[0].design_docs[0].doc_path, "internal-docs/design.md");
        assert_eq!(rows[0].design_docs[0].source_rev, "abc123");
        assert_eq!(rows[0].design_docs[0].sha256, sha);
        let task = task_of(&rows[0], "specs/work-ledger.x.md", "work-ledger.x-N4");
        assert_eq!(task.design_docs, rows[0].design_docs);
    }

    #[test]
    fn a_row_with_the_wrong_cell_count_is_skipped() {
        let rows = parse_rows("| N9 | 只有四格 | 现在 | 状态 |\n");
        assert!(rows.is_empty(), "缺格的行不读成一条待办");
    }

    #[test]
    fn the_session_ledgers_with_other_prefixes_are_read_not_silently_skipped() {
        let table = "\
| 序号 | 终态 | 现在 | 差距 | 状态 |
|---|---|---|---|---|
| L1 | 甲 | 乙 | 丙 | 未落 |
| P2 | 甲 | 乙 | 丙 | 已落 |
| R20 | 甲 | 乙 | 丙 | 未落 |
| CC32 | 甲 | 乙 | 丙 | 未落 |
| WE00 | 甲 | 乙 | 丙 | 已落 |
";
        let rows = parse_rows(table);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["L1", "P2", "R20", "CC32", "WE00"]);
    }

    #[test]
    fn the_task_id_carries_the_ledger_name_and_the_source_path() {
        assert_eq!(
            task_id_for("specs/work-ledger-b6f42e.md", "P7"),
            "work-ledger-b6f42e-P7"
        );
        assert_eq!(
            task_id_for("specs/work-ledger-f5fecd9a.md", "P2"),
            "work-ledger-f5fecd9a-P2"
        );
        // 历史入口保持裸 id，已导入的行不会换名字。
        assert_eq!(task_id_for("specs/work-ledger-next.md", "N1"), "N1");
    }

    #[test]
    fn two_ledgers_with_the_same_row_id_get_different_task_ids() {
        let b6 = task_id_for("specs/work-ledger-b6f42e.md", "P5");
        let f5 = task_id_for("specs/work-ledger-f5fecd9a.md", "P5");
        assert_ne!(b6, f5, "P5 在两本账里是两件不同的活");
    }

    #[test]
    fn the_task_records_where_it_came_from() {
        let rows = parse_rows(TABLE);
        let task = task_of(
            &rows[0],
            "specs/work-ledger-26aa989.md",
            "work-ledger-26aa989-L1",
        );
        assert_eq!(
            task.input
                .get("imported_from")
                .and_then(|value| value.as_str()),
            Some("specs/work-ledger-26aa989.md")
        );
        assert_eq!(
            task.input
                .get("source_row")
                .and_then(|value| value.as_str()),
            Some("N1")
        );
    }

    #[test]
    fn open_only_keeps_the_rows_that_still_need_work() {
        assert!(should_import("未落", true));
        assert!(should_import("待定", true));
        assert!(!should_import("已落", true));
        assert!(!should_import("已豁免", true));
        assert!(
            should_import("已落", false),
            "不带 --open-only 时历史行也搬"
        );
    }

    #[test]
    fn a_row_id_claimed_by_another_source_is_refused() {
        let rows = parse_rows(TABLE);
        let claims = vec![
            ("D1".to_string(), "/tmp/design-doc-refs-wiki.md".to_string()),
            (
                "N1".to_string(),
                "specs/deploy-autonomous-derivation.md".to_string(),
            ),
        ];
        let collisions = row_id_collisions(&rows, &claims, "specs/deploy-autonomous-derivation.md");
        let n1: Vec<&str> = rows
            .iter()
            .filter(|r| r.id == "N1")
            .map(|r| r.id.as_str())
            .collect();
        assert_eq!(n1, vec!["N1"]);
        assert!(
            collisions.is_empty(),
            "same source keeps its rows; another source's D1 only blocks a D1 row: {collisions:?}"
        );
        let d1_rows = vec![LedgerRow {
            id: "D1".into(),
            terminal: "终态".into(),
            now: "现在".into(),
            gap: "差距".into(),
            status: "未落".into(),
            design_docs: Vec::new(),
        }];
        let collisions =
            row_id_collisions(&d1_rows, &claims, "specs/deploy-autonomous-derivation.md");
        assert_eq!(
            collisions,
            vec!["D1 (already used by /tmp/design-doc-refs-wiki.md)".to_string()]
        );
    }

    #[test]
    fn the_contract_names_the_four_keys_a_new_task_must_carry() {
        let mut row = LedgerRow {
            id: "P7".into(),
            terminal: "做一个脚本".into(),
            now: "没有".into(),
            gap: "缺脚本".into(),
            status: "未落".into(),
            design_docs: Vec::new(),
        };
        assert_eq!(
            contract_gaps(&row),
            vec!["判据", "存量入口", "touches", "verifier"]
        );
        row.terminal =
            "判据：脚本退 0；存量入口：check-before-push.sh；touches：deploy/scripts/x.sh；verifier：verifier-a"
                .into();
        assert!(contract_gaps(&row).is_empty());
    }
}
