//! The two reads whose row shapes two stores share.
//!
//! `PostgresStateBackend` is the state backend; `PostgresObservabilityGateway`
//! reads the same two tables, because what observability shows is what the state
//! backend wrote. Each spelled the statement and the row-to-struct mapping
//! itself, so "which table answers this" and "which column is which field" were
//! copies -- and neither copy could notice the other drifting.
//!
//! That drift is quiet by construction: `sqlx::query_as` maps a row to a tuple
//! *positionally*, so reordering two columns of the same type still compiles,
//! still answers, and answers the wrong thing.
//!
//! `gate`: `crates/cogneva/tests/a_shared_query_is_spelt_once_test.rs`
//! counts how many production lines in this crate spell each statement, each
//! mapping and the state decode, and fails on any second one.

use cog_core::{AgentState, SFError, SFResult};

/// One agent's state, as the state backend keeps it: a JSON document in a text
/// column, keyed by the agent.
pub(crate) const AGENT_STATE_SQL: &str = "SELECT state FROM cog_agent_states WHERE agent_id = $1";

/// The row [`AGENT_STATE_SQL`] answers with.
pub(crate) type AgentStateRow = (String,);

/// The state a stored document decodes to.
///
/// Three stores keep agent state as JSON -- the postgres state backend, the
/// observability gateway that reads the same table, and the redis backend --
/// and all three have to answer an unreadable document the same way: report it,
/// never fall back to a default. An agent started over from an empty state looks
/// exactly like an agent that had never run, which is the one reading a decoder
/// must not manufacture.
pub(crate) fn agent_state_from_json(document: &str) -> SFResult<AgentState> {
    let state: AgentState = serde_json::from_str(document).map_err(SFError::Serialization)?;
    Ok(state)
}
