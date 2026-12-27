//! Where a PGE run's stage products live when the process that produced them
//! does not.
//!
//! One run of the plan-generation-evaluation pipeline is a chain of up to seven
//! inference calls, and each one produces something the next one consumes and
//! nobody else can rebuild for free: the planner's plan, the generator's diff,
//! the evaluator's verdict. Until this port existed they lived in the pipeline's
//! local variables, so a run that stopped halfway — the ordinary case is an
//! upstream quota running out between two calls — took every one of them with
//! it, and the next pass over the same task bought them again.
//!
//! The model's raw request and response for every call live once in the canonical
//! `llm_call` fact (+ its body carrier). This table is only an **index** from a
//! stage position (`task_id, generation, repair_iteration, stage`) and its request
//! digest to the `call_id` of the call that answered it. Planner/Generator/
//! Evaluator outputs are recomputed from that call's response when needed; no
//! parsed product is copied here.
//!
//! The task id is the run's own, not the id of the throwaway request each pass is
//! issued under. A change handed over by the ledger is dispatched under an id its
//! identity fixes, so the ledger row can be recomputed into this key without
//! anything having been stored to connect them; interactive tasks carry their own
//! id and no change at all.

use async_trait::async_trait;
use serde_json::Value;

use crate::SFResult;

/// Where a dispatched task carries the identity of the change it was handed over
/// for, in its input.
///
/// One word rather than two literals: the ledger writes it into the task and the
/// stage product copies it out, and a reader that spelled a different word would
/// find no identity on every row the ledger dispatched.
pub const INPUT_CHANGE_IDENTITY: &str = "change_identity";

/// Where a dispatched task carries **every** change it was handed over for, in
/// its input.
///
/// A handover that carries one change writes one identity and this list of one,
/// so a reader never has to ask which of the two shapes it is looking at: the
/// single word above is the one the stage archive copies and the one the
/// account's first row is known by, and this list is what a reader that has to
/// settle *all* of them reads. A task that carried only the first identity
/// would leave the other changes it landed looking unhanded-over, and the next
/// pass would hand them over a second time.
pub const INPUT_CHANGE_IDENTITIES: &str = "change_identities";

/// How far a generation got.
///
/// Ordered: a later stage means the generation reached further, and a reader
/// resuming a run needs the furthest one without having to know the pipeline's
/// control flow. The variants are the three products a pass can leave behind,
/// not the seven calls — a repair is the same stage at a later attempt count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PgeStage {
    /// The planner's plan. Written before any generation is asked for, so a run
    /// whose generator never reached its upstream still leaves the plan it paid
    /// for.
    Planned,
    /// The generator's output — the envelope carrying the diff.
    Generated,
    /// The evaluator's verdict on that generation.
    Evaluated,
}

impl PgeStage {
    /// The word this stage is stored and logged under.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planned => "planned",
            Self::Generated => "generated",
            Self::Evaluated => "evaluated",
        }
    }

    /// The stage's order as a number, for a store that sorts without knowing
    /// the words.
    ///
    /// Spelled here rather than in the store's query: a query ordering by a
    /// `CASE` over stage names would be a second definition of this enum, and
    /// adding a stage would move the order in one place and not the other.
    pub fn rank(self) -> i16 {
        match self {
            Self::Planned => 1,
            Self::Generated => 2,
            Self::Evaluated => 3,
        }
    }

    /// The word back to a stage; `None` for a word this enum does not spell.
    ///
    /// A row carrying an unknown stage is not read as the nearest one it
    /// resembles: a deployment writing a stage this build does not know about
    /// would otherwise have its product mis-placed by an older build, and the
    /// resume would start from something that was never the furthest point.
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "planned" => Some(Self::Planned),
            "generated" => Some(Self::Generated),
            "evaluated" => Some(Self::Evaluated),
            _ => None,
        }
    }
}

/// One stage position of one generation of one task, pointing at the canonical call.
///
/// It carries only the index: `call_id` names the single `llm_call` fact whose
/// response is the stage's output. The parsed `PlannerOutput` /
/// `GeneratorOutput` / `EvaluationResult` is recomputed from that response on
/// demand — never stored here.
#[derive(Debug, Clone, PartialEq)]
pub struct PgeStageCall {
    pub task_id: String,
    pub generation: u32,
    pub repair_iteration: u32,
    pub stage: PgeStage,
    /// Digest of the request this stage answered; resume only reuses when it matches.
    pub request_sha256: String,
    pub change_identity: Option<Value>,
    /// The canonical `llm_call` identity that answered this stage.
    pub call_id: String,
    /// 可选：Generator 从工作树 `git diff` 换入的最终交付物在既有正文载体里的
    /// 封口指针。只在这种后处理改写了模型答复时出现；其余情况为空，输出现算自
    /// `llm_call` 响应。
    pub output_oid: Option<u32>,
    pub output_sha256: Option<String>,
    pub output_bytes: Option<u64>,
}

/// Durable index for PGE stage calls.
#[async_trait]
pub trait PgeStageStore: Send + Sync {
    /// Write one stage index, replacing whatever that key held.
    async fn record(&self, call: &PgeStageCall) -> SFResult<()>;

    /// 写一条阶段索引并把后处理改写后的最终交付正文放进既有正文载体，索引上
    /// 只留 oid/封口读数指针。
    async fn record_output(&self, call: &PgeStageCall, output: &[u8]) -> SFResult<()> {
        let _ = output;
        self.record(call).await
    }

    /// 读回该阶段索引指向的最终交付正文；没有 override 返回 `None`。
    async fn output(&self, _call: &PgeStageCall) -> SFResult<Option<Vec<u8>>> {
        Ok(None)
    }

    /// Every stage index a run has for one generation, ordered by repair
    /// iteration and then by how far the stage got.
    async fn generation(&self, task_id: &str, generation: u32) -> SFResult<Vec<PgeStageCall>>;
}
