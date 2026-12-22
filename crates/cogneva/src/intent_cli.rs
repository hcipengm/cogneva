//! `cogneva intent say`: an out-of-process arrival through the same entry fact.
//!
//! Every external adapter — host launchers for Claude Code / Codex / Kimi Code,
//! scripts and people — calls this command with its own source name; the command
//! writes one `intent_received` fact and nothing else. Triage happens downstream
//! from the stream, never here.

use cog_core::{EventStore, IntentRow};

fn usage() -> &'static str {
    "usage: cogneva intent say --text <words> [--source <name>] [--said-by <who>] \
     [--addressed-to <who>] [--parent <event-id>] [--session <id>] [--external-id <id>]"
}

fn parse_flag(args: &[String], name: &str) -> Result<Option<String>, String> {
    let Some(at) = args.iter().position(|arg| arg == name) else {
        return Ok(None);
    };
    let value = args
        .get(at + 1)
        .ok_or_else(|| format!("`{name}` needs a value"))?;
    Ok(Some(value.clone()))
}

/// `cogneva intent <subcommand>`: today only `say`.
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    if args.first().map(String::as_str) != Some("say") {
        return Err(usage().into());
    }
    let rest = &args[1..];
    let text = parse_flag(rest, "--text")?
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .ok_or_else(|| format!("{} (an empty message is not an arrival)", usage()))?;
    let source = parse_flag(rest, "--source")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cli".to_string());
    let mut row = IntentRow::new(
        source.clone(),
        parse_flag(rest, "--said-by")?.unwrap_or_default(),
        parse_flag(rest, "--addressed-to")?.unwrap_or_default(),
        text,
        parse_flag(rest, "--parent")?,
    );
    row.session = parse_flag(rest, "--session")?;
    if let Some(external) = parse_flag(rest, "--external-id")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        row.idempotency_key = Some(format!("{source}:{external}"));
    }
    let url = std::env::var(cog_core::env::DATABASE_URL).map_err(|_| {
        format!(
            "{} is not set: no intent stream to write to",
            cog_core::env::DATABASE_URL
        )
    })?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let store = cog_storage::postgres::event_log::EventLogStore::new(pool, "intent-cli");
    if let Some(key) = row.idempotency_key.as_deref() {
        if let Some(existing) = store.event_id_for_idempotency(key).await? {
            println!("{existing}");
            return Ok(());
        }
    }
    let event_id = store.next_event_id();
    row.event_id = event_id.clone();
    store
        .append(cog_core::intent_received_event(&row, &event_id))
        .await?;
    println!("{event_id}");
    Ok(())
}
