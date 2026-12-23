//! `cogneva intent say` and `cogneva intent file-task`: out-of-process entry
//! adapters over the same arrival and triage facts.
//!
//! Every external adapter — host launchers for Claude Code / Codex / Kimi Code,
//! scripts and people — calls `say` with its own source name; the command writes
//! one `intent_received` fact and nothing else. Structured producers whose
//! classification is already deterministic (document declarations, debt rows)
//! call `file-task`, which writes arrival, triage and the task definition under
//! the same external identity.

use cog_core::{EventStore, IntentRow};

fn usage() -> &'static str {
    "usage: cogneva intent say --text <words> [--source <name>] [--said-by <who>] \
     [--addressed-to <who>] [--parent <event-id>] [--session <id>] [--external-id <id>]\n\
     usage: cogneva intent say-stdin --source <name> [--said-by <who>] [--addressed-to <who>] \
     [--parent <event-id>] [--session <id>] [--external-id <id>]  (reads the words from stdin)\n\
     usage: cogneva intent file-task --source <name> --external-id <id> --text <words> \
     --task-file <path> [--workspace <id>] [--actor <who>]"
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

/// `cogneva intent <subcommand>`: `say` for a plain arrival, `file-task` for a
/// structured arrival with deterministic triage and a task row.
pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    match args.first().map(String::as_str) {
        Some("say") => run_say(&args[1..]).await,
        Some("say-stdin") => run_say_stdin(&args[1..]).await,
        Some("file-task") => run_file_task(&args[1..]).await,
        _ => Err(usage().into()),
    }
}

/// `say-stdin` is the host-launcher adapter: a session hook pipes the user's
/// raw words on stdin and names its source (`claude-code`, `codex`, `kimi-code`);
/// the command writes one `intent_received` fact and nothing else.
async fn run_say_stdin(rest: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::{IsTerminal, Read as _};
    let source = parse_flag(rest, "--source")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{} (--source is required)", usage()))?;
    if !crate::host_session_source(&source) {
        return Err(format!(
            "{source:?} is not an out-of-band session source (claude-code, codex, kimi-code)"
        )
        .into());
    }
    let mut text = String::new();
    if !std::io::stdin().is_terminal() {
        std::io::stdin().read_to_string(&mut text)?;
    }
    let text = text.trim();
    if text.is_empty() {
        return Err("an empty message is not an arrival".into());
    }
    let mut args = vec![
        "--text".to_string(),
        text.to_string(),
        "--source".to_string(),
        source,
    ];
    let rest_flags = rest
        .chunks(2)
        .filter(|pair| pair.first().map(String::as_str) != Some("--source"))
        .flat_map(|pair| pair.iter().cloned());
    args.extend(rest_flags);
    run_say(&args).await
}

async fn run_say(rest: &[String]) -> Result<(), Box<dyn std::error::Error>> {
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

async fn run_file_task(rest: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    use cog_core::EventStore as _;
    let source = parse_flag(rest, "--source")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{} (--source is required)", usage()))?;
    let external_id = parse_flag(rest, "--external-id")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{} (--external-id is required)", usage()))?;
    let text = parse_flag(rest, "--text")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("{} (--text is required)", usage()))?;
    let task_file = parse_flag(rest, "--task-file")?
        .ok_or_else(|| format!("{} (--task-file is required)", usage()))?;
    let actor = parse_flag(rest, "--actor")?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "intent-cli".to_string());
    let workspace = parse_flag(rest, "--workspace")?
        .or_else(|| std::env::var(cog_core::env::WORKSPACE_ID).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "default".to_string());
    let raw = std::fs::read_to_string(&task_file)?;
    let task: cog_core::Task = serde_json::from_str(&raw)
        .map_err(|e| format!("{task_file}: task JSON does not parse: {e}"))?;
    if task.id.trim().is_empty() {
        return Err("task-file carries a task with an empty id".into());
    }
    let url = std::env::var(cog_core::env::DATABASE_URL).map_err(|_| {
        format!(
            "{} is not set: no intent stream to write to",
            cog_core::env::DATABASE_URL
        )
    })?;
    let pool = sqlx::PgPool::connect(&url).await?;
    let store = std::sync::Arc::new(cog_storage::postgres::event_log::EventLogStore::new(
        pool.clone(),
        "intent-cli",
    ));
    if let Some(existing) = store
        .event_id_for_idempotency(&format!("{source}:{external_id}"))
        .await?
    {
        println!(
            "{}",
            serde_json::json!({"duplicate": true, "arrival_id": existing})
        );
        return Ok(());
    }
    let backend = cog_storage::PostgresStateBackend::new(pool);
    let events: std::sync::Arc<dyn cog_core::EventStore> = store;
    let outcome = crate::structured_intents::file_structured_entry_to_backend(
        &events,
        &backend,
        &workspace,
        &source,
        &actor,
        &external_id,
        &text,
        task,
        "structured entry triaged as a task",
    )
    .await?;
    println!(
        "{}",
        serde_json::json!({
            "duplicate": outcome.duplicate,
            "arrival_id": outcome.arrival_id,
            "task_ids": outcome.task_ids,
        })
    );
    Ok(())
}
