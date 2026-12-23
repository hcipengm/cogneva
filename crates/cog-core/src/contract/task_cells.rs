//! 一条任务待办的五格：序号、终态、现在、差距、状态。
//!
//! 五格的正本是任务本身的一等字段；这里只提供同一形状的投影供计划、判词与
//! 批选择使用。判据只读 `terminal`：它是讨论写下的那段终态描述，允许散文。
//! `gap` 是终态减现在的差，写成缺什么；空着表示这一条已经到终态。

/// 一条待办的状态。闭集只有三个词。
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
pub enum LedgerState {
    /// 还差着什么。默认态。
    #[serde(rename = "未落")]
    #[default]
    Open,
    /// 终态到了：差距那一格空着才成立。
    #[serde(rename = "已落")]
    Reached,
    /// 属主免除了这一条：它不在本账的收口范围内。
    #[serde(rename = "已豁免")]
    Exempt,
}

impl LedgerState {
    /// 状态上的那个词。
    pub fn as_str(self) -> &'static str {
        match self {
            LedgerState::Open => "未落",
            LedgerState::Reached => "已落",
            LedgerState::Exempt => "已豁免",
        }
    }

    /// 从状态词读回来；不在闭集里就没有状态。
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "未落" => Some(LedgerState::Open),
            "已落" => Some(LedgerState::Reached),
            "已豁免" => Some(LedgerState::Exempt),
            _ => None,
        }
    }

    /// 结局与差距合起来说的那一问：任务完成、且差距写的是空或破折号，才是终态。
    ///
    /// 规则只有这一处：`TaskCells::at_outcome`、`Task::ledger_state` 与流上的
    /// `state_from_transition` 都调它。
    pub fn from_outcome(completed: bool, gap: &str) -> Self {
        if completed && EMPTY_GAP.contains(&gap_before_touches(gap).trim()) {
            LedgerState::Reached
        } else {
            LedgerState::Open
        }
    }

    /// 反过来读：这个状态词是不是「成立」。
    pub fn is_reached(self) -> bool {
        self == LedgerState::Reached
    }
}

/// 差距里「这一条属于谁」的尾巴（`｜ touches: a.rs, b.rs`）不属于差距本身。
pub fn gap_before_touches(gap: &str) -> &str {
    let Some(at) = gap.find("touches:") else {
        return gap.trim_end();
    };
    let head = gap[..at].trim_end();
    match head.strip_suffix('｜').or_else(|| head.strip_suffix('|')) {
        Some(rest) => rest.trim_end(),
        None => gap.trim_end(),
    }
}

/// 差距那一格里表示「没有差距」的那几个写法。破折号是排版，不是缺什么。
pub const EMPTY_GAP: [&str; 4] = ["", "—", "-", "–"];

/// 一条任务待办的五格投影。
#[derive(
    Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaskCells {
    /// 序号：稳定、永不复用。
    pub id: String,
    /// 终态：判定只读这一格。
    pub terminal: String,
    /// 现在：此刻的样子，写明来源。
    pub now: String,
    /// 差距：终态减现在，写成缺什么。空着 = 到终态了。
    pub gap: String,
    /// 状态。没写就是 `未落`。
    #[serde(default)]
    pub state: LedgerState,
}

impl TaskCells {
    /// 把一次运行的结局折进状态这一格：任务报告完成、且差距那一格已经空着，
    /// 这一条才读作 `已落`。
    pub fn at_outcome(mut self, status: crate::TaskStatus) -> Self {
        self.state = LedgerState::from_outcome(status == crate::TaskStatus::Completed, &self.gap);
        self
    }

    /// 差距是不是空着。空 = 这一条已经到终态（不再进批次）。
    pub fn gap_is_empty(&self) -> bool {
        EMPTY_GAP.contains(&self.gap.trim())
    }

    /// 这一条该不该进这一批：只收差距非空、未豁免的条目。
    ///
    /// 差距为空表示终态已经成立，不再有要做的活；豁免是属主明确划出本账的
    /// 条目。两种都不进批，与状态词无关——`Open` 只是默认状态，不是「有差距」的
    /// 同义词，差距那一格由世界读数与判词负责写。
    pub fn is_in_batch(&self) -> bool {
        self.state != LedgerState::Exempt && !self.gap_is_empty()
    }
}

/// 这一轮要做的那些条目：显式点名的那一批，或（没有点名时）全部未完成的。
///
/// 显式批次只做两件事：筛（顺序仍按原次序）与查（点了一个不存在的标记不是
/// 一个更小的批，是点错了）。
pub fn select_batch<'a>(
    items: &'a [TaskCells],
    asked: Option<&[String]>,
) -> Result<Vec<&'a TaskCells>, String> {
    let eligible: Vec<&TaskCells> = items.iter().filter(|item| item.is_in_batch()).collect();
    let Some(asked) = asked else {
        return Ok(eligible);
    };
    if asked.is_empty() {
        return Err("显式批次里一条都没点：至少要有一条，或者不要传这一项".into());
    }
    let mut unknown: Vec<&str> = asked
        .iter()
        .filter(|id| !eligible.iter().any(|item| &item.id == *id))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        unknown.dedup();
        return Err(format!("这一批里点了没有的标记：{}", unknown.join(", ")));
    }
    Ok(eligible
        .into_iter()
        .filter(|item| asked.iter().any(|id| id == &item.id))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_touches_suffix_is_not_a_gap() {
        assert_eq!(gap_before_touches("— ｜ touches: a.rs"), "—");
        assert_eq!(
            gap_before_touches("缺的是接线 ｜ touches: a.rs"),
            "缺的是接线"
        );
        assert_eq!(gap_before_touches("— | touches: a.rs"), "—");
        assert_eq!(
            gap_before_touches("正文里说到 touches: 这个词"),
            "正文里说到 touches: 这个词",
            "没有分隔符的词不是尾巴"
        );
        assert_eq!(
            LedgerState::from_outcome(true, "— ｜ touches: a.rs"),
            LedgerState::Reached
        );
        assert_eq!(
            LedgerState::from_outcome(true, "缺的是接线 ｜ touches: a.rs"),
            LedgerState::Open
        );
    }

    fn item(id: &str, terminal: &str, gap: &str, state: LedgerState) -> TaskCells {
        TaskCells {
            id: id.into(),
            terminal: terminal.into(),
            now: String::new(),
            gap: gap.into(),
            state,
        }
    }

    #[test]
    fn an_explicit_batch_filters_without_reordering_and_refuses_unknown_marks() {
        let items = vec![
            item("S1", "a", "b", LedgerState::Open),
            item("S2", "a", "b", LedgerState::Open),
            item("S3", "a", "b", LedgerState::Open),
        ];
        let ids = |selected: &[&TaskCells]| -> Vec<String> {
            selected.iter().map(|item| item.id.clone()).collect()
        };

        let all = select_batch(&items, None).expect("no selection is the whole batch");
        assert_eq!(ids(&all), vec!["S1", "S2", "S3"]);

        let asked = vec!["S3".to_string(), "S1".to_string()];
        let some = select_batch(&items, Some(&asked)).expect("both marks exist");
        assert_eq!(ids(&some), vec!["S1", "S3"]);

        let twice = vec!["S2".to_string(), "S2".to_string()];
        assert_eq!(
            ids(&select_batch(&items, Some(&twice)).unwrap()),
            vec!["S2"]
        );

        let typo = vec!["S2".to_string(), "S29".to_string()];
        let err = select_batch(&items, Some(&typo)).expect_err("a typo is not a smaller batch");
        assert!(err.contains("S29"), "{err}");

        assert!(select_batch(&items, Some(&[])).is_err());
    }

    #[test]
    fn a_prose_terminal_with_no_reading_still_has_an_open_gap() {
        let it = item(
            "三本账都只从事件流重建，删掉表能重建",
            "任务账本自建表，重建不读流；变更账本自带第二条流；原则账本零接触",
            "三本都要改成投影",
            LedgerState::Open,
        );
        assert!(it.is_in_batch(), "散文终态的一条被读成了不在批次里");
        assert!(!it.gap_is_empty());
    }

    #[test]
    fn an_open_item_with_an_empty_gap_is_not_offered_to_a_batch() {
        assert!(!item("到", "已到", "", LedgerState::Open).is_in_batch());
        assert!(!item("到", "已到", "—", LedgerState::Open).is_in_batch());
        assert!(item("到", "还没到", "缺一处", LedgerState::Open).is_in_batch());
    }

    #[test]
    fn an_item_without_a_state_reads_as_open() {
        let item: TaskCells = serde_json::from_value(serde_json::json!({
            "id": "t1",
            "terminal": "树上是这个样子",
            "now": "现在还不是",
            "gap": "还差那一处",
        }))
        .expect("三格齐的待办该读得回来");
        assert_eq!(item.state, LedgerState::Open);
        assert!(item.is_in_batch());
    }

    #[test]
    fn an_outcome_moves_the_state_only_when_the_gap_is_already_empty() {
        let open = item("到", "还没到", "还差那一处", LedgerState::Open);
        let done = open.clone().at_outcome(crate::TaskStatus::Completed);
        assert_eq!(done.state, LedgerState::Open);
        assert_eq!(done.gap, "还差那一处");
        assert!(done.is_in_batch());

        for status in [
            crate::TaskStatus::Pending,
            crate::TaskStatus::Scheduled,
            crate::TaskStatus::Running,
            crate::TaskStatus::Failed,
            crate::TaskStatus::Cancelled,
        ] {
            assert_eq!(open.clone().at_outcome(status).state, LedgerState::Open);
        }

        let verified =
            item("到", "已经到了", "—", LedgerState::Open).at_outcome(crate::TaskStatus::Completed);
        assert_eq!(verified.state, LedgerState::Reached);
        assert!(!verified.is_in_batch());
    }

    #[test]
    fn an_exempted_row_leaves_the_batch_but_is_not_a_landing() {
        let exempt = item(
            "N25",
            "长篇写作里的平台能力",
            "属主 2026-11-26 豁免：本账不跟踪",
            LedgerState::Exempt,
        );
        assert!(!exempt.is_in_batch());
        assert_ne!(exempt.state, LedgerState::Reached);
    }

    #[test]
    fn a_reached_row_with_a_gap_left_is_still_open() {
        assert!(!item("到", "到", "", LedgerState::Reached).is_in_batch());
        assert!(item("到", "还差一步", "还差一步", LedgerState::Reached).is_in_batch());
        for dash in ["—", "-", "–", "  "] {
            assert!(item("到", "到", dash, LedgerState::Reached).gap_is_empty());
        }
    }

    #[test]
    fn the_state_words_are_a_closed_set() {
        assert_eq!(LedgerState::parse("未落"), Some(LedgerState::Open));
        assert_eq!(LedgerState::parse("已豁免"), Some(LedgerState::Exempt));
        assert_eq!(LedgerState::parse("已落"), Some(LedgerState::Reached));
        assert_eq!(LedgerState::parse("进行中"), None);
        assert_eq!(LedgerState::Open.as_str(), "未落");
    }

    #[test]
    fn a_cell_projection_on_the_wire_speaks_the_state_words() {
        let item = TaskCells {
            id: "N01".into(),
            terminal: "到终态的样子".into(),
            now: "此刻的样子".into(),
            gap: "缺的那一件".into(),
            state: LedgerState::Open,
        };
        let wire = serde_json::to_string(&item).expect("序列化不了");
        assert!(wire.contains("未落"));
        assert!(!wire.contains("Open"));
        let back: TaskCells = serde_json::from_str(&wire).expect("读不回来");
        assert_eq!(back, item);
    }

    #[test]
    fn the_outcome_and_the_gap_are_one_table() {
        assert_eq!(LedgerState::from_outcome(true, ""), LedgerState::Reached);
        assert_eq!(LedgerState::from_outcome(true, "—"), LedgerState::Reached);
        assert_eq!(
            LedgerState::from_outcome(true, "缺的是 X"),
            LedgerState::Open
        );
        assert_eq!(LedgerState::from_outcome(false, ""), LedgerState::Open);
        assert!(LedgerState::Reached.is_reached());
        assert!(!LedgerState::Open.is_reached());
        assert!(EMPTY_GAP.contains(&"–"));
    }
}
