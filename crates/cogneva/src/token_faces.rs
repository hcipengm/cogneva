//! `cogneva token-faces`：按平台面汇总 LLM token 花销（input / output / cached）。
//!
//! 一次调用记在 `cogneva_event` 的一条 `llm_call` 上，只有 `task_id`；平台面是
//! `task_defined.face_id`。这里按任务的最新定义把两者连起来：同一任务取最大 rev
//! 那一版的 face_id，最新一版没有 face 的任务就是没有归属，不回落读旧版。没有任务、
//! 没有 face_id、face_id 为空串的行全部落 `unknown` 一桶——仍被计数，既不丢也不好
//! 当 0。读不到库就报错退出，不打印一张「全是 0」的假表。

use std::collections::BTreeMap;

/// 一条调用行降到的三个数字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FaceTokens {
    pub input: i64,
    pub output: i64,
    pub cached: i64,
}

impl FaceTokens {
    fn add(&mut self, other: Self) {
        self.input += other.input;
        self.output += other.output;
        self.cached += other.cached;
    }
}

/// 把一个任务的面归属装进桶：空白一律 `unknown`。`unknown` 是读数的一格而不是 0。
pub fn bucket_face(face: Option<&str>) -> String {
    match face.map(str::trim) {
        Some(name) if !name.is_empty() => name.to_string(),
        _ => "unknown".to_string(),
    }
}

/// 从全部 `task_defined` 定义行算每个任务最新一版的 face：row=(task_id, face_id, rev)。
/// 旧版本只有在该任务没有更新版本时才算；最大 rev 的 face 为空就让这个任务没有归属。
pub fn latest_faces(
    rows: impl IntoIterator<Item = (String, Option<String>, i64)>,
) -> BTreeMap<String, String> {
    let mut latest: BTreeMap<String, (i64, Option<String>)> = BTreeMap::new();
    for (task_id, face, rev) in rows {
        let replace = latest
            .get(&task_id)
            .is_none_or(|(seen_rev, _)| rev > *seen_rev);
        if replace {
            latest.insert(task_id, (rev, face));
        }
    }
    latest
        .into_iter()
        .filter_map(|(task, (_, face))| face.map(|face| (task, face)))
        .collect()
}

/// 按面聚合：usage=(task_id, input, output, cached)，faces 是任务→face 的最新归属。
/// 无归属一律落 `unknown`，不清零、不丢行。
pub fn aggregate(
    rows: impl IntoIterator<Item = (Option<String>, i64, i64, i64)>,
    faces: &BTreeMap<String, String>,
) -> BTreeMap<String, FaceTokens> {
    let mut out: BTreeMap<String, FaceTokens> = BTreeMap::new();
    for (task, input, output, cached) in rows {
        let face = task
            .as_deref()
            .and_then(|task| faces.get(task))
            .map(|face| face.as_str());
        let name = bucket_face(face);
        let slot = out.entry(name).or_default();
        slot.add(FaceTokens {
            input,
            output,
            cached,
        });
    }
    out
}

/// 打印面：表头 + 每个面一行；`unknown` 若在 totals 里就照印，绝不隐藏或以 0 代替。
pub fn render(totals: &BTreeMap<String, FaceTokens>) -> String {
    let mut out = String::from("face\tinput\toutput\tcached\n");
    for (face, t) in totals {
        out.push_str(&format!(
            "{face}\t{}\t{}\t{}\n",
            t.input, t.output, t.cached
        ));
    }
    out
}

const TASK_DEFINITIONS_QUERY: &str =
    "SELECT task_id, face_id, rev FROM task_definition_read ORDER BY task_id, rev ASC";
const USAGE_ROWS_QUERY: &str = "SELECT task_id, input_tokens, output_tokens, cached_tokens \
     FROM cogneva_event WHERE kind = 'llm_call'";

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let url = std::env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| "set COGNEVA_DATABASE_URL to the database holding usage and tasks")?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let task_rows: Vec<(String, Option<String>, i64)> = sqlx::query_as(TASK_DEFINITIONS_QUERY)
        .fetch_all(&pool)
        .await?;
    let faces = latest_faces(task_rows);
    let usage_rows: Vec<(Option<String>, i64, i64, i64)> =
        sqlx::query_as(USAGE_ROWS_QUERY).fetch_all(&pool).await?;
    let totals = aggregate(usage_rows, &faces);
    print!("{}", render(&totals));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_definition_wins_and_each_face_is_aggregated_separately() {
        // t1: rev1 归 token 管理，rev2 改归原则管理（最新版赢，旧版不重复计）；
        // t2: 归通信；t3: 最新版没有 face，旧版的归属不许回落。
        let faces = latest_faces(vec![
            ("t1".into(), Some("token 管理".into()), 1),
            ("t1".into(), Some("原则管理".into()), 2),
            ("t2".into(), Some("通信".into()), 1),
            ("t3".into(), Some("资源管理".into()), 1),
            ("t3".into(), None, 2),
        ]);
        let totals = aggregate(
            vec![
                (Some("t1".into()), 10, 2, 3),
                (Some("t2".into()), 20, 4, 1),
                (Some("t3".into()), 6, 1, 0),
                (Some("unknown-task".into()), 7, 4, 2),
                (None, 1, 1, 1),
            ],
            &faces,
        );
        let principle = totals.get("原则管理").expect("latest face owns t1");
        assert_eq!(
            (principle.input, principle.output, principle.cached),
            (10, 2, 3)
        );
        assert!(
            !totals.contains_key("token 管理"),
            "old revision must not keep the row"
        );
        let comm = totals.get("通信").unwrap();
        assert_eq!((comm.input, comm.output, comm.cached), (20, 4, 1));
        assert!(
            !totals.contains_key("资源管理"),
            "latest face-less revision must not fall back"
        );
        let unknown = totals.get("unknown").expect("unbound rows stay in unknown");
        assert_eq!(
            (unknown.input, unknown.output, unknown.cached),
            (14, 6, 3),
            "unknown carries unbound/blank/missing-task rows; not dropped, not zeroed"
        );
        assert!(!totals.contains_key("t3"));
    }

    #[test]
    fn a_blank_face_is_unknown_not_a_separate_empty_bucket() {
        assert_eq!(bucket_face(None), "unknown");
        assert_eq!(bucket_face(Some("")), "unknown");
        assert_eq!(bucket_face(Some("  ")), "unknown");
        assert_eq!(bucket_face(Some("原则管理")), "原则管理");
    }

    #[test]
    fn unknown_is_printed_with_its_numbers_not_hidden_or_zeroed() {
        let totals = aggregate(
            vec![(None, 13, 6, 3), (Some("t".into()), 4, 2, 0)],
            &BTreeMap::from([("t".to_string(), "通信".to_string())]),
        );
        let out = render(&totals);
        assert!(out.contains("unknown\t13\t6\t3\n"), "{out}");
        assert!(out.contains("通信\t4\t2\t0\n"), "{out}");
    }

    #[test]
    fn misbinding_a_task_to_another_face_moves_its_totals_out_of_the_bucket() {
        let faces = BTreeMap::from([("t1".to_string(), "通信".to_string())]);
        let totals = aggregate(vec![(Some("t1".into()), 9, 1, 0)], &faces);
        assert_eq!(totals.get("通信").unwrap().input, 9);
        assert!(!totals.contains_key("token 管理"));
    }
}
