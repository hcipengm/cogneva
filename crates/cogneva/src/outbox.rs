//! `cogneva outbox` — the node-local side of the task graph's write path.
//!
//! `work` is still the online task surface: it opens the shared database for
//! every subcommand. That is the right shape while the database is reachable,
//! but it is exactly the wrong requirement for a node that has no credential.
//! This command writes the same `EnvelopeFields` to a local JSONL file and only
//! the relay opens a database connection. Replay is not a second ledger: it
//! uses the existing `task_defined` projection and `append_on` identity slot.

use std::error::Error;
use std::path::PathBuf;

use chrono::Utc;
use cog_core::{EventIdFactory, EventPayload, Task, TaskType};
use cog_storage::LocalOutbox;

pub const USAGE: &str = "\
cogneva outbox <SUBCOMMAND> --outbox <dir> [OPTIONS]

The node-local transfer buffer. `append-task` needs no database; `relay` is the
only subcommand that opens one.

SUBCOMMANDS:
    append-task --task <id> --goal <text>
                           Write one task-defined envelope to the local outbox.
                           The record carries the event id, idempotency key and
                           full payload that the relay will replay.
    relay   --database-url <url> [--relay-id <id>]
                           Replay unacknowledged records. The relay takes one
                           station advisory lock; replaying the same record is
                           a no-op through the existing event identity.
    status                 Print the local snapshot state, depth, cursor and lag.

OPTIONS:
    --outbox <dir>         Directory holding outbox.jsonl and cursor (required).
    --task <id>            Task id for append-task (required).
    --goal <text>          What the task is (append-task, required).
    --unit <unit>          Owner unit (append-task; defaults to the writer).
    --workspace <id>       Workspace id (append-task; default: default).
    --writer <name>        Writer identity (append-task; defaults to HOSTNAME).
    --terminal <text>      Done criterion (append-task; defaults to a replay
                           statement suitable for the transfer test).
    --database-url <url>   PostgreSQL URL for relay (defaults to
                           COGNEVA_DATABASE_URL).
    --relay-id <id>        Station name for the relay advisory lock
                           (default: relay).";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    AppendTask {
        task: String,
        goal: String,
        unit: String,
        workspace: String,
        writer: String,
        terminal: String,
    },
    Relay {
        database_url: Option<String>,
        relay_id: String,
    },
    Status,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub outbox: PathBuf,
    pub action: Action,
}

pub fn parse_args(args: &[String]) -> Result<Request, String> {
    let sub = args
        .first()
        .ok_or_else(|| "outbox needs a subcommand".to_string())?;
    let mut outbox = None;
    let mut task = None;
    let mut goal = None;
    let mut unit = None;
    let mut workspace = None;
    let mut writer = None;
    let mut terminal = None;
    let mut database_url = None;
    let mut relay_id = None;

    let mut index = 1;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = |index: usize| -> Result<String, String> {
            args.get(index + 1)
                .cloned()
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--outbox" => outbox = Some(value(index)?),
            "--task" => task = Some(value(index)?),
            "--goal" => goal = Some(value(index)?),
            "--unit" => unit = Some(value(index)?),
            "--workspace" => workspace = Some(value(index)?),
            "--writer" => writer = Some(value(index)?),
            "--terminal" => terminal = Some(value(index)?),
            "--database-url" => database_url = Some(value(index)?),
            "--relay-id" => relay_id = Some(value(index)?),
            other => return Err(format!("unknown outbox option {other}")),
        }
        index += 2;
    }

    let outbox = PathBuf::from(outbox.ok_or_else(|| "outbox needs --outbox <dir>".to_string())?);
    let action = match sub.as_str() {
        "append-task" => {
            let writer = writer
                .or_else(|| std::env::var("COGNEVA_NODE_ID").ok())
                .or_else(|| std::env::var("HOSTNAME").ok())
                .unwrap_or_else(|| "node".into());
            Action::AppendTask {
                task: task.ok_or_else(|| "append-task needs --task <id>".to_string())?,
                goal: goal.ok_or_else(|| "append-task needs --goal <text>".to_string())?,
                unit: unit.clone().unwrap_or_else(|| writer.clone()),
                workspace: workspace.unwrap_or_else(|| "default".into()),
                writer,
                terminal: terminal
                    .unwrap_or_else(|| "the queued fact is in the canonical event stream".into()),
            }
        }
        "relay" => Action::Relay {
            database_url,
            relay_id: relay_id.unwrap_or_else(|| "relay".into()),
        },
        "status" => Action::Status,
        other => return Err(format!("unknown outbox subcommand {other}")),
    };
    Ok(Request { outbox, action })
}

pub async fn run_from_args() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let request = match parse_args(&args) {
        Ok(request) => request,
        Err(error) => {
            eprintln!("cogneva outbox: {error}");
            eprintln!("{USAGE}");
            return Err(error.into());
        }
    };
    run(request).await
}

async fn run(request: Request) -> Result<(), Box<dyn Error>> {
    let outbox = LocalOutbox::new(&request.outbox);
    match request.action {
        Action::AppendTask {
            task,
            goal,
            unit,
            workspace,
            writer,
            terminal,
        } => {
            let at = Utc::now();
            let mut body = Task::new(
                &task,
                TaskType::DagNode,
                serde_json::json!({ "goal": goal, "unit": unit }),
            );
            body.owner_unit = Some(unit.clone());
            body.submitted_by = Some(unit);
            body.workspace_id = Some(workspace.clone());
            body.terminal = terminal;
            let fact = cog_core::types::task::TaskDefinedFact {
                task: Box::new(body),
                rev: 1,
                workspace_id: workspace,
            };
            let mut seed = [0u8; 10];
            seed.copy_from_slice(&uuid::Uuid::new_v4().into_bytes()[..10]);
            let now_ms = at.timestamp_millis().max(0) as u64;
            let event_id = EventIdFactory::seeded(now_ms, seed).next(now_ms);
            let envelope = EventPayload::TaskDefined(fact).envelope(&event_id, &writer, at);
            let record = outbox.append(&envelope)?;
            println!(
                "outbox: appended task={} seq={} event_id={} state=unread",
                envelope.task_id.as_deref().unwrap_or("-"),
                record.seq,
                record.envelope.event_id
            );
        }
        Action::Relay {
            database_url,
            relay_id,
        } => {
            let database_url = database_url
                .or_else(|| std::env::var(cog_core::env::DATABASE_URL).ok())
                .ok_or("relay needs a database: pass --database-url or set COGNEVA_DATABASE_URL")?;
            let pool = sqlx::PgPool::connect(&database_url).await?;
            let reading = cog_storage::relay_outbox(&pool, &outbox, &relay_id).await?;
            println!(
                "outbox: relayed replayed={} depth={} lag={} cursor={} as_of_seq={}",
                reading.replayed,
                reading.depth,
                reading.lag,
                reading
                    .last_replayed_seq
                    .map(|seq| seq.to_string())
                    .unwrap_or_else(|| "unread".into()),
                reading.as_of_seq
            );
        }
        Action::Status => {
            let status = outbox.status()?;
            println!(
                "outbox: state={} depth={} as_of_seq={} last_replayed_seq={} lag={}",
                status.state,
                status.depth,
                status
                    .as_of_seq
                    .map(|seq| seq.to_string())
                    .unwrap_or_else(|| "unread".into()),
                status
                    .last_replayed_seq
                    .map(|seq| seq.to_string())
                    .unwrap_or_else(|| "unread".into()),
                status.lag
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn append_task_needs_no_database_flag() {
        let request = parse_args(&args(&[
            "append-task",
            "--outbox",
            "/tmp/probe",
            "--task",
            "p2-test",
            "--goal",
            "probe the relay",
            "--unit",
            "agent-a",
            "--writer",
            "agent-a",
        ]))
        .unwrap();
        assert_eq!(request.outbox, PathBuf::from("/tmp/probe"));
        match request.action {
            Action::AppendTask {
                task,
                goal,
                unit,
                writer,
                ..
            } => {
                assert_eq!(task, "p2-test");
                assert_eq!(goal, "probe the relay");
                assert_eq!(unit, "agent-a");
                assert_eq!(writer, "agent-a");
            }
            other => panic!("expected append-task, got {other:?}"),
        }
    }

    #[test]
    fn relay_defaults_to_the_environment_database() {
        let request = parse_args(&args(&[
            "relay",
            "--outbox",
            "/tmp/probe",
            "--relay-id",
            "site-a",
        ]))
        .unwrap();
        assert_eq!(
            request.action,
            Action::Relay {
                database_url: None,
                relay_id: "site-a".into()
            }
        );
    }

    #[test]
    fn an_unknown_option_is_refused() {
        assert!(parse_args(&args(&["status", "--outbox", "/tmp/probe", "--nope", "x"])).is_err());
    }
}
