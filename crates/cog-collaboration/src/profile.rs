//! Single execution graph labels and routing decision vocabulary.

/// Mode the PGE selector dispatches to
///
/// One name per mode, in [`Self::as_str`]. The serde impls below go through it
/// rather than through the variant names, which spelled something else again
/// (`Pipeline` beside `pipeline`, `PlanOnly` beside `plan_only`): a record
/// written by one and counted by the other is a mode nobody selected, and a
/// topology whose cell is always zero reads the same as one that never ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgeMode {
    /// Linear Planner → Generator → Evaluator with no feedback loop.
    Pipeline,
    /// 只跑 Planner：交付物是它产出的原子任务列表，所以这条路径没有生成器也
    /// 没有评估器，没有 PGE 拓扑可言。
    ///
    /// 只有分解任务走这条路径，而它的判据是结构性的（有没有拿到任务列表），
    /// 不是"某份产物好不好"——这正是不能借用另外两种模式的原因：它们最后都
    /// 拿一份产物的分数决定成败，而分解的产物是任务列表之外的东西（曾经是
    /// 生成器写的一份没人读的产物）。选择器不会返回这个值：它不参与"哪种
    /// 拓扑更适合"的取舍，也就不该出现在那张候选表里。
    PlanOnly,
}

impl PgeMode {
    /// Every mode this build can name, so a reader that counts decisions can
    /// publish a cell per mode rather than only the ones it happened to see.
    ///
    /// `PlanOnly` is in here although the selector never returns it: the
    /// decomposition path sets it directly, and a surface that omitted it could
    /// not tell "topology selection never chose it, correctly" from "the
    /// decomposition path stopped running".
    pub const ALL: [PgeMode; 2] = [PgeMode::Pipeline, PgeMode::PlanOnly];

    /// 这个模式的名字，用于记录与日志。所有模式都有名字，`None` 只影响学习面。
    ///
    /// 这是这个枚举唯一一套拼写：字段、学习台账与序列化都从它取。
    pub fn as_str(&self) -> &'static str {
        match self {
            PgeMode::Pipeline => "pipeline",
            PgeMode::PlanOnly => "plan_only",
        }
    }

    /// `name` 指的那个模式，或 `None`：不在 [`Self::ALL`] 上的名字不猜成某个模式。
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == name)
    }
}

impl serde::Serialize for PgeMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// 认不出的名字是错误，不是某个默认模式：一个没见过的拓扑名，与"选了 Pipeline"
/// 是两件事，折成后者就让词典不一致这条事实消失在一次成功的解析里。
impl<'de> serde::Deserialize<'de> for PgeMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = <String as serde::Deserialize>::deserialize(deserializer)?;
        Self::parse(&name).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown pge mode {name:?}; declared modes are {:?}",
                PgeMode::ALL.map(|mode| mode.as_str())
            ))
        })
    }
}

/// Which rule decided a task's topology.
///
/// A type rather than a phrase inside the reason, because the two answer
/// different questions and only one of them may move. The reason is written for
/// a person and can be reworded any time; the stage is what the routing
/// observation surface counts by. Recovering it by parsing the reason would make
/// every rewording a silent change in what the metrics mean, and a stage whose
/// wording drifted would read exactly like a stage that never decided anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteStage {
    /// 唯一执行图：所有原子任务都走同一条 PGE 环，没有拓扑可选。
    SingleGraph,
}

impl RouteStage {
    /// Every stage this build can return.
    pub const ALL: [RouteStage; 1] = [RouteStage::SingleGraph];

    pub fn as_str(&self) -> &'static str {
        match self {
            RouteStage::SingleGraph => "single_graph",
        }
    }
}

/// A routing decision together with the stage that made it.
#[derive(Debug, Clone)]
pub struct RouteDecision {
    pub mode: PgeMode,
    pub stage: RouteStage,
    /// For a person reading a log line. Never parsed back into a stage.
    pub reason: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mode_has_one_name_and_it_survives_the_wire() {
        let mut names = std::collections::BTreeSet::new();
        for mode in [PgeMode::Pipeline, PgeMode::PlanOnly] {
            assert!(PgeMode::ALL.contains(&mode));
            assert!(names.insert(mode.as_str()));
            let json = serde_json::to_string(&mode).expect("mode serializes");
            assert_eq!(json, format!("\"{}\"", mode.as_str()));
            assert_eq!(serde_json::from_str::<PgeMode>(&json).ok(), Some(mode));
        }
        assert!(serde_json::from_str::<PgeMode>("\"Pipeline\"").is_err());
    }

    #[test]
    fn the_single_route_stage_has_one_name() {
        assert_eq!(RouteStage::ALL.len(), 1);
        assert_eq!(RouteStage::SingleGraph.as_str(), "single_graph");
    }
}
