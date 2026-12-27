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
//! When the generator's final deliverable is the workspace's own `git diff`
//! rather than the text the model answered, that harvested body is recorded as
//! a `tool_call` fact for the same stage marker, with its bytes in the existing
//! body carrier. No pointer to it is kept in a side table: the event stream is
//! what a resume rebuilds from.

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

/// Tool name on the `tool_call` fact that records a PGE stage's harvested
/// workspace diff.
///
/// The fact's `session` is the stage marker; its result bytes are the diff in
/// the body carrier; its `artifact` is the body pointer. A resume finds the
/// latest harvest fact by the marker instead of trusting a side table.
pub const PGE_HARVEST_TOOL: &str = "pge.workspace_diff";
