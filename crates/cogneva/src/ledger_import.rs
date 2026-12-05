//! Markdown 台账退役：把五格表的一行读成一条任务，再写进任务图。
//!
//! 台账的五格是：序号、终态、现在、差距、状态。任务行的中心也是这五格（`id` 加
//! `terminal`／`now`／`gap`／`status`），所以这里只做搬运，不另造一种行。导入之后
//! 读法统一走 `cogneva` 的任务命令面，`specs/work-ledger-next.md` 可以删掉。

use cog_core::{StateBackend as _, Task, TaskStatus, TaskType};

/// 台账里的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerRow {
    pub id: String,
    pub terminal: String,
    pub now: String,
    pub gap: String,
    pub status: String,
}

/// 一行是不是五格表的数据行：以 `|` 包起来、第一格像 `N12`／`S3` 这样的编号。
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
    matches!(chars.next(), Some('N' | 'S')) && chars.next().is_some_and(|c| c.is_ascii_digit())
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
        if cells.len() != 5 {
            continue;
        }
        out.push(LedgerRow {
            id: cells[0].to_string(),
            terminal: cells[1].to_string(),
            now: cells[2].to_string(),
            gap: cells[3].to_string(),
            status: cells[4].to_string(),
        });
    }
    out
}

/// 五格 → 一条任务。状态词照台账的三种映射；不认识的状态词读成 `Pending`（未落），
/// 因为把它读成已完成会让一件没做完的活在世界里消失。
pub fn task_of(row: &LedgerRow) -> Task {
    let mut task = Task::new(
        row.id.clone(),
        TaskType::Custom(cog_core::contract::ledger_item::LEDGER_ITEM_KIND.into()),
        serde_json::json!({ "imported_from": "specs/work-ledger-next.md" }),
    );
    task = task.with_cells(row.terminal.clone(), row.now.clone(), row.gap.clone());
    task.status = match row.status.as_str() {
        "已落" => TaskStatus::Completed,
        "已豁免" => TaskStatus::Cancelled,
        _ => TaskStatus::Pending,
    };
    task
}

/// `cogneva ledger-import <file> [workspace]`：把五格表写进任务图。
///
/// 写入口是状态后端的 `dag_set_task`：同一份 `Task`、同一条定义事实，不另造一种行。
/// 台账文件不在这里删——先影子对账（文件与库逐格相同），再由退役那一步删。
pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "ledger-import")
        .skip(1)
        .collect();
    let file = args
        .first()
        .ok_or("usage: cogneva ledger-import <file> [workspace]")?;
    let workspace = args
        .get(1)
        .cloned()
        .or_else(|| std::env::var(cog_core::env::WORKSPACE_ID).ok())
        .filter(|workspace| !workspace.trim().is_empty())
        .unwrap_or_else(|| "default".to_string());
    let markdown = std::fs::read_to_string(file)?;
    let rows = parse_rows(&markdown);
    if rows.is_empty() {
        return Err("no five-cell rows found; nothing was written".into());
    }
    let database = std::env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| "set COGNEVA_DATABASE_URL to the task graph's database")?;
    let pool = sqlx::PgPool::connect(&database).await?;
    let backend = cog_storage::PostgresStateBackend::new(pool);
    let mut written = 0usize;
    let mut mismatched = 0usize;
    for row in &rows {
        let task = task_of(row);
        backend.dag_set_task(&workspace, &task.id, &task).await?;
        // 影子对账：写完立刻读回，五格逐格比。读不回来或哪一格不同都算没对上。
        match backend.dag_get_task(&workspace, &task.id).await? {
            Some(read)
                if read.terminal == task.terminal
                    && read.now == task.now
                    && read.gap == task.gap
                    && read.status == task.status => {}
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
        let open = task_of(&rows[0]);
        assert_eq!(open.id, "N1");
        assert_eq!(open.terminal, "门是绿的");
        assert_eq!(open.now, "门红在格式");
        assert_eq!(open.gap, "改格式");
        assert_eq!(open.status, TaskStatus::Pending);
        assert_eq!(task_of(&rows[1]).status, TaskStatus::Completed);
        assert_eq!(task_of(&rows[2]).status, TaskStatus::Cancelled);
    }

    #[test]
    fn a_row_with_the_wrong_cell_count_is_skipped() {
        let rows = parse_rows("| N9 | 只有四格 | 现在 | 状态 |\n");
        assert!(rows.is_empty(), "缺格的行不读成一条待办");
    }
}
