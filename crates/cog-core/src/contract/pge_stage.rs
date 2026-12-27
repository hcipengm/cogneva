//! PGE stage facts live on the event stream, not in a separate index table.
//!
//! One run of the plan-generation-evaluation pipeline is a chain of inference
//! calls, and each one produces something the next one consumes and nobody else
//! can rebuild for free: the planner's plan, the generator's diff, the
//! evaluator's verdict. The model's raw request and response for every call live
//! once in the canonical `llm_call` fact (+ its body carrier). The stage
//! position (`task`, generation, repair iteration, stage word, request digest)
//! is stamped on that same fact as its `stage` marker; resume finds a stage by
//! reading the marker back from `llm_call`, with no second table that could be
//! written, lost or disagree with the call.
//!
//! A stage may issue more than one model call (self-review rewrites, a second
//! generation after an untouched checkout), so the marker alone cannot say
//! which call was adopted. When the adopted call is not the newest call
//! carrying the marker — or when the generator's final deliverable is the
//! workspace's own `git diff` rather than the text the model answered — a
//! `pge_stage` fact on the same stream records the adopted `call_id` and, for
//! a harvested diff, the pointer to its bytes in the existing body carrier.
//! The normal single-call path needs no extra fact: the marker on the call is
//! already unambiguous.

/// Where a dispatched task carries the identity of the change it was handed over
/// for, in its input.
///
/// One word rather than two literals: the ledger writes it into the task and the
/// stage marker carries the task it belongs to, and a reader that spelled a
/// different word would find no identity on every task the ledger dispatched.
pub const INPUT_CHANGE_IDENTITY: &str = "change_identity";

/// Where a dispatched task carries **every** change it was handed over for, in
/// its input.
///
/// A handover that carries one change writes one identity and this list of one,
/// so a reader never has to ask which of the two shapes it is looking at: the
/// single word above is the one the account's first row is known by, and this list is what a reader that has to
/// settle *all* of them reads. A task that carried only the first identity
/// would leave the other changes it landed looking unhanded-over, and the next
/// pass would hand them over a second time.
pub const INPUT_CHANGE_IDENTITIES: &str = "change_identities";

/// One stage adoption fact on the event stream.
///
/// Written only when the marker on `llm_call` cannot answer alone: another
/// call in the same stage exists, or a harvested workspace diff replaced the
/// model's answer. `stage` is the stage marker; `call_id` is the adopted
/// canonical call; the optional body pointer names the harvested diff in the
/// existing large-object carrier (never the body itself).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PgeStageFact {
    /// Stage marker (`task=...;gen=...;repair=...;stage=...;req=...`).
    pub stage: String,
    /// The canonical `llm_call` identity adopted for this stage.
    pub call_id: String,
    /// Harvested final output body pointer, when the tree diff replaced the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_oid: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_bytes: Option<u64>,
}

impl PgeStageFact {
    /// Idempotency key: the adopted call for this stage marker.
    pub fn idempotency_key(&self) -> String {
        format!("pge_stage:{}:{}", self.stage, self.call_id)
    }

    /// Payload attributes, the same shape the reader parses back.
    pub fn attributes(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("PgeStageFact is serializable")
    }

    /// Parse the payload written by [`Self::attributes`].
    pub fn from_attributes(value: &serde_json::Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }
}
