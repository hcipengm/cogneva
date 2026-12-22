//! Loop 2 — PGE (Pipeline / Roundtable): Planner → Generator → Evaluator.

pub mod context_board;
pub mod parse;
pub mod pipeline;
pub mod stall;
#[cfg(test)]
pub(crate) mod test_support;
pub mod types;

pub use context_board::{ContextBoard, InMemoryContextBoard, KeyValueContextBoard};
pub use parse::{parse_evaluation_result, parse_generator_output, parse_planner_output};
pub use pipeline::{PgePipeline, PgePipelineAttempt, PgePipelineConfig, PgePipelineResult};
pub use stall::{made_progress, ProgressSignals, StallDetector, StallVerdict};
pub use types::{
    Artifact, Criterion, EvaluationResult, GeneratorOutput, PgeRoundtableIteration, PlannerOutput,
    TaskSpec, Verdict,
};
