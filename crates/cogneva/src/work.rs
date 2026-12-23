//! principle: feedback_an_observation_store_must_outlive_the_window_its_readers_compare_against
//! `cogneva work` — the out-of-band worker's side of the task graph.
//!
//! A worker that runs outside the platform process (a shell in a session, a
//! person at a terminal) is a first-class executor of the tasks the graph
//! assigns to its unit. It reads the rows the graph already holds and writes
//! only the fields a transition is allowed to write; the result is published on
//! the same results stream every in-process executor uses, so completion,
//! retries, dependents and the goal row all run through the one implementation
//! that owns them.
//!
//! Nothing here keeps a second copy of task state. The queue is a read of the
//! graph, every transition is a compare-and-swap guarded by the unit named on
//! the row, and a result is a message -- never a row written behind the
//! orchestrator's back. That last rule is what keeps the out-of-band path from
//! becoming a parallel state machine: if this command completed a task by
//! writing the row, dependents would not be scheduled and the goal row would
//! never learn it finished.
//!
//! The unit a caller acts for is asserted, not proved: the caller already has
//! direct access to the shared database, so a token would guard nothing it
//! could not already reach. What the guard buys is the accident it prevents --
//! a worker picking up or finishing work that belongs to another unit -- not
//! protection from a peer who deliberately names someone else's unit.
//!
//! The one subcommand that authors rather than transitions is `file`, and it
//! authors nothing itself: it hands the submission to the platform's
//! zero-credential submission face, which judges it with the same code that
//! judges the owner's own input. Having the database connection is not a
//! reason to write a row the door would have refused.

use std::collections::HashMap;
use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;

use cog_core::{DagMessage, MessageBackend, StateBackend, Task, TaskStatus};

pub const USAGE: &str = "\
cogneva work <SUBCOMMAND> --unit <unit> [OPTIONS]

Acts on the tasks the graph assigns to one unit. Every subcommand reads the
owner named on the task row; a task owned by another unit is refused.

SUBCOMMANDS:
    file    --task <id> --goal <text> [--face <face>] --acceptance <text>...
                           File this unit's own work through the platform's
                           submission door: the same handler the owner's input
                           goes through, so a row naming a face is bound to the
                           unit the roster names for it, refused if it states no
                           acceptance, and injected by the orchestrator like any
                           other. The publisher then holds it for this unit
                           rather than offering it to whoever polls first.
                           Without --face the row serves no face and is simply
                           this unit's own: a unit that owns no face has none to
                           name, and its work still has to exist in the graph.
    queue                  List this unit's Pending, Scheduled and Running tasks.
    next                   Print the one task this unit can start right now.
    claim   --task <id>    Reserve a ready task (Pending -> Scheduled).
    start   --task <id>    Begin a task and take its lease (Running).
    heartbeat              Push the leases of this unit's Running tasks forward and
                           record the unit as alive where the face readings look.
    complete --task <id> [--result <json>]
                           Publish the task's result; the DAG completes it,
                           schedules dependents and settles the goal row.
    fail    --task <id> --error <text>
                           Publish the task's failure; the DAG decides whether
                           it retries, is cancelled or goes to the dead letter.
    release --task <id>    Put a claimed or started task back in line without
                           charging an attempt.
    inbox                  Print what other agents sent this unit, one message per
                           line as JSON, and acknowledge each after printing it.
                           Runs until interrupted; the unit stays registered as
                           alive for as long as it listens.

OPTIONS:
    --unit <unit>          The unit this caller acts for (required).
    --task <id>            The task to act on (claim, start, complete, fail, release),
                           or the id to file under (file).
    --goal <text>          What the work is, in one statement (file).
    --face <face>          The face the work serves (file); it must be staffed, and
                           by this unit. Omit it for work that serves no face.
    --acceptance <text>    What done means (file); repeat for several criteria.
    --priority <n>         Higher runs first (file; default 1).
    --blocked-by <id>      A task that must finish first (file); repeatable.
    --declared-secs <n>    How long the row declares it will take (file; default
                           a week). Nothing ends the row at this number: the lease
                           says the holder is still there, and the measured
                           inter-step window says it is still moving.
    --result <json|@file>  The result payload for complete; @file reads a file.
    --error <text>         The failure text for fail.
    --door-url <url>       The zero-credential submission face to file through
                           (file). Defaults to COGNEVA_MEMORY_API_BASE, then to
                           http://cogneva:<gateway.internal_port>.
    --json                 Print raw task rows instead of a table (queue).
    --workspace <id>       Override dag_executor.workspace_id.
    --database-url <url>   Override the graph's database URL.
    --redis-url <url>      Override the message transport's Redis URL.";

/// What the caller asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    File {
        task: String,
        goal: String,
        face: Option<String>,
        acceptance: Vec<String>,
        priority: i32,
        blocked_by: Vec<String>,
        declared_secs: u64,
    },
    Queue {
        json: bool,
    },
    Next {
        json: bool,
    },
    Claim {
        task: String,
        /// 接活的人为这件活选的拓扑；`None` 是「没表态」，执行时按量到的路走。
        team: Option<String>,
    },
    Start {
        task: String,
    },
    Heartbeat,
    Complete {
        task: String,
        result: serde_json::Value,
    },
    Fail {
        task: String,
        error: String,
    },
    Release {
        task: String,
    },
    Inbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub action: Action,
    pub unit: String,
    pub workspace: Option<String>,
    pub database_url: Option<String>,
    pub redis_url: Option<String>,
    /// Where the submission door is, when the caller names it rather than
    /// letting the environment or the configured port decide.
    pub door_url: Option<String>,
}

/// Parse the arguments after `work`.
///
/// Lowered to a request without touching the environment so the accepted
/// shapes are testable: the surfaces below are the whole vocabulary an
/// out-of-band worker has, and a subcommand that quietly accepts a missing
/// operand would fail much later, as a transition that names no task.
pub fn parse_args(args: &[String]) -> Result<Request, String> {
    let mut sub: Option<&str> = None;
    let mut unit: Option<String> = None;
    let mut task: Option<String> = None;
    let mut result: Option<serde_json::Value> = None;
    let mut error: Option<String> = None;
    let mut team: Option<String> = None;
    let mut goal: Option<String> = None;
    let mut face: Option<String> = None;
    let mut acceptance: Vec<String> = Vec::new();
    let mut priority: Option<i32> = None;
    let mut blocked_by: Vec<String> = Vec::new();
    let mut declared_secs: Option<u64> = None;
    let mut json = false;
    let mut workspace = None;
    let mut database_url = None;
    let mut redis_url = None;
    let mut door_url = None;

    let mut index = 0;
    while index < args.len() {
        let arg = args[index].as_str();
        let mut value = |name: &str| -> Result<String, String> {
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("{name} needs a value"))
        };
        match arg {
            "--unit" => unit = Some(value("--unit")?),
            "--task" => task = Some(value("--task")?),
            "--result" => {
                let raw = value("--result")?;
                let text = match raw.strip_prefix('@') {
                    Some(path) => std::fs::read_to_string(path)
                        .map_err(|e| format!("cannot read {path}: {e}"))?,
                    None => raw,
                };
                result = Some(
                    serde_json::from_str(&text)
                        .map_err(|e| format!("--result is not JSON: {e}"))?,
                );
            }
            "--error" => error = Some(value("--error")?),
            "--team" => team = Some(value("--team")?),
            "--goal" => goal = Some(value("--goal")?),
            "--face" => face = Some(value("--face")?),
            "--acceptance" => acceptance.push(value("--acceptance")?),
            "--blocked-by" => blocked_by.push(value("--blocked-by")?),
            "--priority" => {
                let raw = value("--priority")?;
                priority = Some(
                    raw.parse()
                        .map_err(|_| format!("--priority is not a number: {raw}"))?,
                );
            }
            "--declared-secs" => {
                let raw = value("--declared-secs")?;
                declared_secs = Some(
                    raw.parse()
                        .map_err(|_| format!("--declared-secs is not a number: {raw}"))?,
                );
            }
            "--workspace" => workspace = Some(value("--workspace")?),
            "--database-url" => database_url = Some(value("--database-url")?),
            "--redis-url" => redis_url = Some(value("--redis-url")?),
            "--door-url" => door_url = Some(value("--door-url")?),
            "--json" => json = true,
            other if other.starts_with('-') => return Err(format!("unknown flag {other}")),
            other => {
                if sub.replace(other).is_some() {
                    return Err(format!("unexpected argument {other}"));
                }
            }
        }
        index += 1;
    }

    let unit = unit.ok_or("--unit is required")?;
    if unit.trim().is_empty() {
        return Err("--unit is empty".into());
    }
    let task = || task.clone().ok_or_else(|| "--task is required".to_string());
    let action = match sub {
        Some("file") => {
            // Missing is a parse error; present but made of blanks is a row
            // error, decided where the rest of the row is built.
            if acceptance.is_empty() {
                return Err("--acceptance is required for file".into());
            }
            Action::File {
                task: task()?,
                goal: goal.ok_or("--goal is required for file")?,
                face,
                acceptance,
                priority: priority.unwrap_or(1),
                blocked_by,
                declared_secs: declared_secs.unwrap_or(UNIT_WORK_DECLARED_SECS),
            }
        }
        Some("queue") => Action::Queue { json },
        Some("next") => Action::Next { json },
        Some("claim") => Action::Claim {
            task: task()?,
            team,
        },
        Some("start") => Action::Start { task: task()? },
        Some("heartbeat") => Action::Heartbeat,
        Some("complete") => Action::Complete {
            task: task()?,
            // A completed task with no payload is legitimate work; the DAG
            // stores what it is given rather than inventing a result.
            result: result.unwrap_or(serde_json::Value::Null),
        },
        Some("fail") => Action::Fail {
            task: task()?,
            error: error.ok_or("--error is required for fail")?,
        },
        Some("release") => Action::Release { task: task()? },
        Some("inbox") => Action::Inbox,
        Some(other) => return Err(format!("unknown work subcommand {other}")),
        None => return Err("work needs a subcommand".into()),
    };
    Ok(Request {
        action,
        unit,
        workspace,
        database_url,
        redis_url,
        door_url,
    })
}

/// Run one work command.
pub async fn run_from_args() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let request = match parse_args(&args) {
        Ok(request) => request,
        Err(e) => {
            eprintln!("cogneva work: {e}");
            eprintln!("{USAGE}");
            return Err(e.into());
        }
    };
    run(request).await
}

/// Where the graph and the transport are, resolved once for every subcommand.
struct Endpoints {
    workspace: String,
    lease_secs: u64,
    database_url: String,
    redis_url: String,
    nats_urls: Vec<String>,
    /// The port the zero-credential face listens on, as this deployment is
    /// configured. 0 means it is not open.
    internal_port: u16,
}

fn endpoints(request: &Request) -> Result<Endpoints, Box<dyn Error>> {
    let config = crate::config_loader::load();
    let database_url = request
        .database_url
        .clone()
        .or_else(|| std::env::var(cog_core::env::DATABASE_URL).ok())
        .or_else(|| {
            config
                .providers
                .db
                .options
                .get("connection")
                .and_then(|v| v.as_str())
                .map(String::from)
        })
        .or_else(|| {
            config
                .providers
                .pg
                .options
                .get("connection")
                .and_then(|v| v.as_str())
                .map(String::from)
        })
        .ok_or(
            "the task graph's database is not configured: set COGNEVA_DATABASE_URL, \
             pass --database-url, or point providers.db.options.connection at it",
        )?;
    let workspace = request
        .workspace
        .clone()
        .unwrap_or_else(|| config.dag_executor.workspace_id.clone());
    if workspace.trim().is_empty() {
        return Err("no workspace is configured: pass --workspace or set \
                    dag_executor.workspace_id"
            .into());
    }
    Ok(Endpoints {
        workspace,
        lease_secs: config.dag_executor.task_lease_secs,
        database_url,
        redis_url: request
            .redis_url
            .clone()
            .unwrap_or_else(|| config.dag_executor.redis_url.clone()),
        nats_urls: config.dag_executor.nats.urls.clone(),
        internal_port: config.gateway.internal_port,
    })
}

async fn run(request: Request) -> Result<(), Box<dyn Error>> {
    let endpoints = endpoints(&request)?;
    let pool = sqlx::PgPool::connect(&endpoints.database_url).await?;
    let backend: Arc<dyn StateBackend> =
        Arc::new(cog_storage::PostgresStateBackend::new(pool.clone()));
    let unit = request.unit.as_str();
    let workspace = endpoints.workspace.as_str();

    match request.action {
        Action::File {
            task,
            goal,
            face,
            acceptance,
            priority,
            blocked_by,
            declared_secs,
        } => {
            let filing = Filing {
                id: &task,
                goal: &goal,
                face: face.as_deref(),
                acceptance: &acceptance,
                priority,
                blocked_by: &blocked_by,
                declared_secs,
            };
            let body = filing_body(&filing, unit, workspace)?;
            preflight(&*backend, workspace, &task, &blocked_by).await?;
            let door = door_base(
                request.door_url.as_deref(),
                std::env::var(cog_core::MEMORY_API_BASE_ENV).ok().as_deref(),
                endpoints.internal_port,
            )?;
            let accepted = submit(&door, &body).await?;
            let goal_id = accepted
                .get("goal_id")
                .and_then(|v| v.as_str())
                .unwrap_or("-");
            match await_row(&*backend, workspace, &task).await? {
                Some(row) => println!(
                    "{} filed (face={}, owner={}, status={:?}, goal_id={})",
                    row.id,
                    face.as_deref().unwrap_or("-"),
                    unit,
                    row.status,
                    goal_id
                ),
                None => println!(
                    "{} accepted by the submission door (goal_id={}) but not in the graph yet; \
                     it appears once the orchestrator injects it -- check with `cogneva work \
                     queue --unit {unit}`",
                    task, goal_id
                ),
            }
        }
        Action::Queue { json } => queue(&*backend, workspace, unit, json).await?,
        Action::Next { json } => next(&*backend, workspace, unit, json).await?,
        Action::Claim { task, team } => {
            // 接活判定在 `ready_queue::approve_claim`，与派工侧同一个函数：谁能
            // 接哪件活只有一份答案，两边各判一次，最先漂的总是「已经有人接了」。
            //
            // 这里不再要求「这条行属于你」：任务板上待接的活谁都能接，接了的人
            // 就是责任人——那是这一列的全部意义。只有被人指定给别人的行（面值班
            // 那种）会拒绝。
            let mut row = backend
                .dag_get_task(workspace, &task)
                .await?
                .ok_or_else(|| format!("task {task} does not exist"))?;
            // 拓扑由接活的人定，所以它写在**认领这一次写**里：接走的那一刻
            // 行上就带着这个决定，此后任何一次运行读到的都是同一条。
            declare_team(&mut row, team)?;
            let deps = dependency_state_of(&*backend, workspace, &row).await?;
            if !row.is_ready(&deps) {
                return Err(format!(
                    "task {} is waiting on dependencies that are not completed",
                    row.id
                )
                .into());
            }
            let lease = chrono::Duration::seconds(endpoints.lease_secs as i64);
            let claimed =
                cog_orchestrator::ready_queue::approve_claim(&row, unit, lease, Utc::now())
                    .map_err(|refusal| claim_refused_reason(&row.id, unit, refusal))?;
            backend
                .dag_claim_task(
                    workspace,
                    &row.id,
                    &[TaskStatus::Pending, TaskStatus::Scheduled],
                    &claimed,
                )
                .await?;
            println!("{} claimed by {unit}", row.id);
        }
        Action::Start { task } => {
            let task = owned_task(&*backend, workspace, &task, unit).await?;
            if task.status == TaskStatus::Pending {
                let deps = dependency_state_of(&*backend, workspace, &task).await?;
                if !task.is_ready(&deps) {
                    return Err(format!(
                        "task {} is waiting on dependencies that are not completed",
                        task.id
                    )
                    .into());
                }
            }
            let lease = chrono::Duration::seconds(endpoints.lease_secs as i64);
            transition(
                &*backend,
                workspace,
                &task.id,
                &[TaskStatus::Pending, TaskStatus::Scheduled],
                unit,
                move |t| t.begin_run(unit, lease, Utc::now()),
            )
            .await?;
            println!("{} running", task.id);
        }
        Action::Heartbeat => {
            let renewed = heartbeat(&*backend, workspace, unit, endpoints.lease_secs).await?;
            // The leases say "this unit still holds these tasks". The registry
            // says "this unit is alive at all", which is the question the face
            // readings ask when a face's owner has no work in flight -- without
            // it a live worker with an empty queue is indistinguishable from a
            // worker that has died.
            presence(unit, workspace, &endpoints.redis_url).await?;
            println!("{renewed} leases renewed");
        }
        Action::Complete { task, result } => {
            let task = owned_task(&*backend, workspace, &task, unit).await?;
            require_running(&task)?;
            publish(
                &endpoints,
                DagMessage::TaskComplete {
                    message_id: message_id("res", &task.id),
                    timestamp: Utc::now(),
                    task_id: task.id.clone(),
                    result,
                    sender: unit.to_string(),
                    recipient: "dag-executor".into(),
                },
            )
            .await?;
            println!("{} result published", task.id);
        }
        Action::Fail { task, error } => {
            let task = owned_task(&*backend, workspace, &task, unit).await?;
            require_running(&task)?;
            publish(
                &endpoints,
                DagMessage::TaskFailed {
                    message_id: message_id("res", &task.id),
                    timestamp: Utc::now(),
                    task_id: task.id.clone(),
                    error,
                    error_cause: None,
                    failure_payer: None,
                    retry_after_secs: None,
                    sender: unit.to_string(),
                    recipient: "dag-executor".into(),
                },
            )
            .await?;
            println!("{} failure published", task.id);
        }
        Action::Inbox => inbox(unit, &endpoints).await?,
        Action::Release { task } => {
            let task = owned_task(&*backend, workspace, &task, unit).await?;
            transition(
                &*backend,
                workspace,
                &task.id,
                &[TaskStatus::Scheduled, TaskStatus::Running],
                unit,
                |t| {
                    t.status = TaskStatus::Pending;
                    t.clear_run();
                },
            )
            .await?;
            println!("{} back in line", task.id);
        }
    }
    Ok(())
}

/// The kind a unit's own work is filed under.
///
/// Not a self-evolution kind. Those name the producers that detect work about
/// the platform -- a red CI run, a tracked issue, a gate's refusal -- and a
/// unit that decided what to do is not one of them: reading it as one would put
/// work the platform chose into the funnel that measures work the platform was
/// told about. The kind is what the census groups these rows by.
const UNIT_WORK_KIND: &str = "unit_work";

/// What the caller said about the work, as one value, so the builder cannot be
/// called with two operands swapped. The unit and the workspace are not part of
/// it: they come from the command, and a row that named a unit other than the
/// one filing it would be work addressed to somebody who never asked for it.
struct Filing<'a> {
    id: &'a str,
    goal: &'a str,
    face: Option<&'a str>,
    acceptance: &'a [String],
    priority: i32,
    blocked_by: &'a [String],
    declared_secs: u64,
}

/// What a filed row declares it will take, unless the caller says otherwise.
///
/// Nothing enforces this: the graph no longer fails a row because it has been
/// open too long, and the executor no longer cancels a run at a budget. What
/// decides that a held row has stopped is whether its holder is still stepping,
/// read from the measured inter-step window, and what decides that it has been
/// abandoned is the lease. So this number is a declaration carried on the row
/// for readers, not a deadline — which is why it can be generous without
/// costing anything, and why a stricter value would not make a stuck row end
/// any sooner.
// cap: fixed — a week is the outer edge of "a unit of work", and the number is
// keep: 删掉后一件活的工期声明没有外缘，读的人分不出慢与卡；由「一周是单位工作的外缘」兜住
// read by people and dashboards rather than enforced; how long real rows stay
// open is the lease's reading, not this number's.
const UNIT_WORK_DECLARED_SECS: u64 = 7 * 24 * 60 * 60;

/// How long one filing request may take. The door answers as soon as it has
/// judged the submission; the decomposition it starts runs behind the answer.
// cap: fixed — the answer is a judgement over one submission, not a run: thirty
// keep: 删掉后一次提交的判词没有上限，注入器不回就把一轮挂住；由「判词是一次提交的判断，不是一次运行」兜住
// wall: 等=一次提交的答复 / 等不到=这次提交读作「不知道有没有收到」，**对端可能已经收了**：所以判词是一次判断，不是一次重发 / 续跑=能，但重来是先查后发，否则同一次提交会被记两次
// seconds is the wait past which a door that has not answered is not slow but
// stuck, and no decomposition timing should move it.
const SUBMIT_TIMEOUT_SECS: u64 = 30;

/// How long to wait for the accepted row to show up in the graph, and how often
/// to look. Bounded on purpose: the row is usually there within a second, and a
/// caller that waits forever has no way to tell a slow injector from a
/// submission that was dropped.
// cap: fixed — ten seconds is the ceiling for "the injector took it", picked so
// keep: 删掉后轮询次数无界，注入器没接住也一直等；由「十秒是注入器接过它的上限」兜住
// a dropped submission is reported rather than waited on forever. A slower
// injector is a case for the caller to retry, not for the wait to grow.
const SUBMIT_POLL_ATTEMPTS: u32 = 20;
// cap: fixed — the two read as one wait: 20 x 500 ms is the ten seconds above,
// keep: 删掉后两次读的间隔与次数脱钩，所谓十秒不再成立；由「20 × 500ms 就是那十秒」兜住
// and the split only decides how often the graph is asked, not how long.
const SUBMIT_POLL_INTERVAL_MS: u64 = 500;

/// The submission this unit's own work is filed as.
///
/// The body is the one the platform's submission door already reads: a task
/// submission carrying a single verified row. Everything the row needs is a
/// field that door reads today -- the face and the unit it is bound to (checked
/// against the roster at the door), the criteria that say what done means
/// (carried onto the row by the door, and kept in `input` where the submitter
/// wrote them), the declared budget, and the blockers.
///
/// This command could have written the row straight into the graph -- it holds
/// the database connection either way. It does not, because a second writer
/// would have to re-implement every judgement the door makes (the roster
/// binding, the refusal of credential-shaped input, the acceptance requirement,
/// the quota check) and any one of those re-implementations silently drifting
/// would leave two kinds of task row in the same graph, judged differently.
fn filing_body(filing: &Filing, unit: &str, workspace: &str) -> Result<serde_json::Value, String> {
    let Filing {
        id,
        goal,
        face,
        acceptance,
        priority,
        blocked_by,
        declared_secs,
    } = *filing;
    if id.trim().is_empty() {
        return Err("--task is empty".into());
    }
    if goal.trim().is_empty() {
        return Err("--goal is empty: a row nobody can read is a row nobody can pick up".into());
    }
    if face.is_some_and(|face| face.trim().is_empty()) {
        return Err(
            "--face is empty: name the face this work serves, or leave the flag off for work \
             that serves none"
                .into(),
        );
    }
    // Blank entries are dropped the same way the door drops them: a list of
    // empty strings is a list that says nothing, and a dispatcher that only
    // asks whether the list is empty would take it as an answer.
    let stated: Vec<String> = acceptance
        .iter()
        .map(|criterion| criterion.trim())
        .filter(|criterion| !criterion.is_empty())
        .map(str::to_string)
        .collect();
    if stated.is_empty() {
        return Err(format!(
            "task {id} states no acceptance criterion; nothing downstream will invent one, \
             and a row filed without one sits on the board reading like work in progress. \
             Say what done means with --acceptance"
        ));
    }
    // 交上去的就是 `Task`：验收条目合起来说的就是「做完是什么」，落成终态那一格；
    // 不再有另一套行形状。
    let mut task = cog_core::Task::new(
        id,
        cog_core::TaskType::Custom(UNIT_WORK_KIND.into()),
        serde_json::json!({ "goal": goal.trim() }),
    );
    task.terminal = stated.join("；");
    task.blocked_by = blocked_by.to_vec();
    task.priority = priority;
    task.owner_unit = Some(unit.to_string());
    task.declared_duration_seconds = declared_secs;
    // The role name is read from its one declaration: a second spelling here keeps
    // working after a rename while every reader that picks a schema or a checkpoint
    // by role answers `None` and proceeds without one.
    task.action_planner_meta = Some(cog_core::ActionPlannerMeta {
        verified: true,
        version: None,
        note: None,
        source: Some(cog_core::ActionPlannerSource::UserProvided),
        confidence: None,
        timestamp: Some(chrono::Utc::now()),
    });
    // Absent rather than empty: a `face_id` of `""` names a face that is not on
    // the roster, and the door would refuse the row for a face nobody meant.
    task.face_id = face.map(|face| face.trim().to_string());
    Ok(cog_core::contract::task_door::task_door_body(
        workspace,
        vec![task],
    ))
}

/// Where the submission door is.
///
/// The door is the zero-credential face the platform already runs for callers
/// that hold no token, and it is addressed the way every other caller of that
/// face addresses it: `COGNEVA_MEMORY_API_BASE` if the deployment named one,
/// otherwise the service name and the configured internal port. A deployment
/// that opens no internal face (port 0) has no door to file through, and says
/// so instead of failing at connect time with an address nobody meant.
fn door_base(
    override_url: Option<&str>,
    named_by_deployment: Option<&str>,
    internal_port: u16,
) -> Result<String, String> {
    let base = override_url
        .or(named_by_deployment)
        .map(str::to_string)
        .filter(|base| !base.trim().is_empty());
    if let Some(base) = base {
        return Ok(base.trim().trim_end_matches('/').to_string());
    }
    if internal_port == 0 {
        return Err(format!(
            "this deployment opens no zero-credential submission face (gateway.internal_port \
             is 0), so there is nowhere to file. Point {} at the face this deployment does \
             run, e.g. http://<service>:<port>",
            cog_core::MEMORY_API_BASE_ENV
        ));
    }
    Ok(format!("http://cogneva:{internal_port}"))
}

/// Put one filed row into the graph, through the platform's own submission door.
///
/// The door judges the submission with the same code that judges the owner's
/// own input: the row's face and unit are resolved against the roster, input
/// carrying a credential-shaped key is refused, a verified row without an
/// acceptance criterion is refused, quota is evaluated, and the accepted rows
/// go to the orchestrator's injection path. Nothing about that is re-decided
/// here -- this side only turns the arguments into the request the door reads
/// and reports what the door said.
async fn submit(door: &str, body: &serde_json::Value) -> Result<serde_json::Value, Box<dyn Error>> {
    let url = format!("{door}/api/v1/tasks");
    // The client comes from the shared factory: timeouts and the connection
    // pool have one definition in this repo, and a hand-built one here would be
    // the second set of numbers -- discovered only when a change to the first
    // fails to reach this path. No proxy: this traffic goes to the platform's
    // own face inside the cluster.
    let client = cog_net::build_client(&cog_net::HttpClientConfig {
        timeout_secs: SUBMIT_TIMEOUT_SECS,
        proxy_url: None,
        ..Default::default()
    })?;
    let response = client.post(&url).json(body).send().await.map_err(|e| {
        format!(
            "could not reach the submission door at {url}: {e}. A call from outside the \
                 cluster has to be pointed at the service's cluster IP: set {} to \
                 http://<cluster-ip>:<internal-port>",
            cog_core::MEMORY_API_BASE_ENV
        )
    })?;
    let status = response.status();
    let text = cog_core::logged_default!(response.text().await);
    if !status.is_success() {
        // The door's own words, not a paraphrase: a refusal names the operand
        // that was wrong, and restating it here would be a second copy of the
        // rule that could drift from the one that actually refused.
        return Err(format!("the submission door refused it with {status}: {text}").into());
    }
    serde_json::from_str(&text).map_err(|e| {
        format!("the submission door answered {status} with something unreadable: {e}: {text}")
            .into()
    })
}

/// Wait, for a bounded time, for the accepted row to appear in the graph.
///
/// The door answers 202 before the orchestrator has injected anything, so a
/// successful answer alone does not mean a row exists -- it means the request
/// passed every judgement. The difference matters to the caller: a row that
/// never appears is work that will never be offered, and printing "filed" on
/// the strength of the 202 would be exactly the reading this command exists to
/// avoid.
async fn await_row(
    backend: &dyn StateBackend,
    workspace: &str,
    id: &str,
) -> Result<Option<Task>, Box<dyn Error>> {
    for _ in 0..SUBMIT_POLL_ATTEMPTS {
        if let Some(row) = backend.dag_get_task(workspace, id).await? {
            return Ok(Some(row));
        }
        tokio::time::sleep(Duration::from_millis(SUBMIT_POLL_INTERVAL_MS)).await;
    }
    Ok(None)
}

/// The checks whose failure the door would not catch, done before the request.
///
/// Both are reads, not writes: a row under an id the graph already holds would
/// be dropped by the injector without a word, leaving the caller believing the
/// work was filed, and a blocker that is not in the graph never completes, so
/// the row would wait forever while reading as queued.
///
/// Public because this is the command's own answer: the case that pins it
/// drives it against a graph rather than against a live submission door.
pub async fn preflight(
    backend: &dyn StateBackend,
    workspace: &str,
    id: &str,
    blocked_by: &[String],
) -> Result<(), Box<dyn Error>> {
    if let Some(held) = backend.dag_get_task(workspace, id).await? {
        return Err(format!(
            "task {id} is already in the graph as {:?} (owner {}); file under a different id, \
             or act on it with queue, next or claim",
            held.status,
            held.owner_unit.as_deref().unwrap_or("nobody")
        )
        .into());
    }
    for blocker in blocked_by {
        if backend.dag_get_task(workspace, blocker).await?.is_none() {
            return Err(format!(
                "task {id} waits on {blocker}, which is not in the graph; readiness is computed \
                 over rows that exist, so this row would wait forever"
            )
            .into());
        }
    }
    Ok(())
}

/// The task a caller named, provided this unit owns it.
async fn owned_task(
    backend: &dyn StateBackend,
    workspace: &str,
    task_id: &str,
    unit: &str,
) -> Result<Task, Box<dyn Error>> {
    let task = backend
        .dag_get_task(workspace, task_id)
        .await?
        .ok_or_else(|| format!("task {task_id} does not exist"))?;
    // 两种说法都算「这件活是这个人的」：提交方把它指定给了这个 unit，或者这个
    // unit 在任务板上把它接走了。只认第一种，等于接活接不成的活；只认第二种，
    // 等于指定的活没法开工——两句话都在同一个行上说，读它的人得能读到两处。
    let designated = task.owner_unit.as_deref() == Some(unit);
    let taken = task.claimed_by() == Some(unit);
    if let Some(owner) = task.owner_unit.as_deref() {
        if !designated && !taken {
            return Err(format!("task {task_id} is owned by {owner}, not {unit}").into());
        }
    }
    if designated || taken {
        if !task.is_executable {
            return Err(
                format!("task {task_id} is a graph node, not work; it has no body to run").into(),
            );
        }
        return Ok(task);
    }
    Err(format!(
        "task {task_id} names no owner and nobody has taken it; claim it first with `claim`"
    )
    .into())
}

/// 接活的人把选好的拓扑写进这一行；没选就什么都不写。
///
/// 写的是执行时读的同一格（`cog_collaboration::INPUT_TEAM`），名字在写之前
/// 验：一个认不出的拓扑名在这里就该被拒，而不是留在行上等某次运行退回默认。
fn declare_team(row: &mut Task, team: Option<String>) -> Result<(), String> {
    let Some(name) = team else {
        return Ok(());
    };
    cog_collaboration::declared_team(&name).map_err(|e| e.to_string())?;
    row.input[cog_collaboration::INPUT_TEAM] = serde_json::Value::String(name.trim().to_string());
    Ok(())
}

/// 一次被拒的认领，翻成带派命令行读得懂的一句话。
fn claim_refused_reason(
    task_id: &str,
    unit: &str,
    refusal: cog_orchestrator::ready_queue::ClaimRefusal,
) -> String {
    use cog_orchestrator::ready_queue::ClaimRefusal as Refused;
    match refusal {
        Refused::Anonymous => format!("task {task_id} was claimed with no unit name"),
        Refused::MovedOn(status) => format!(
            "task {task_id} is {status:?}, so {unit} cannot take it: work that is running or \
             settled is not taken again"
        ),
        // 也叫「你自己」：同一条活的有效认领不接第二次，否则同一条就绪消息
        // 会被同一双手跑两遍。
        Refused::HeldByAnother(held) => format!(
            "task {task_id} is already claimed by {held}, and that claim's lease has not lapsed; \
             {unit} cannot take it again"
        ),
        Refused::NamesAnotherOwner(owner) => format!(
            "task {task_id} is designated to {owner}; {unit} can only take work nobody is \
             designated for"
        ),
        Refused::NoBodyToRun => format!("task {task_id} has no body to run"),
        Refused::NoCriterion => format!(
            "task {task_id} states no acceptance criterion; taking it would start work nobody \
             can close"
        ),
        Refused::WaitingForDesignDocProjection => format!(
            "task {task_id} is waiting for its design doc draft to be projected; {unit} cannot \
             start it before the projected citation is bound"
        ),
        Refused::CriterionReviewRefused => format!(
            "task {task_id} was refused by criterion review and stays out of the batch until \
             its cells are corrected"
        ),
    }
}

fn require_running(task: &Task) -> Result<(), Box<dyn Error>> {
    if task.status == TaskStatus::Running {
        return Ok(());
    }
    Err(format!(
        "task {} is {:?}, not running; start it before reporting a result",
        task.id, task.status
    )
    .into())
}

/// The dependencies of one row, indexed for the readiness check.
///
/// `is_ready` looks at `blocked_by` and nothing else, so a claim or a start
/// needs those rows and no others. Reading the whole graph here made every
/// pick-up pay for the size of the ledger -- on 2026-12-13 the read took
/// longer than a minute and `work claim` timed out before it could move a row.
async fn dependency_state_of(
    backend: &dyn StateBackend,
    workspace: &str,
    task: &Task,
) -> Result<HashMap<String, Task>, Box<dyn Error>> {
    let mut tasks = HashMap::new();
    for dep_id in &task.blocked_by {
        if let Some(dep) = backend.dag_get_task(workspace, dep_id).await? {
            tasks.insert(dep_id.clone(), dep);
        }
    }
    Ok(tasks)
}

/// Every task in the graph, indexed for the readiness check. `next` needs the
/// whole set to choose from; a claim needs only the rows it checks.
async fn dependency_state(
    backend: &dyn StateBackend,
    workspace: &str,
) -> Result<HashMap<String, Task>, Box<dyn Error>> {
    let tasks = backend.dag_get_all_tasks(workspace).await?;
    Ok(tasks.into_iter().map(|t| (t.id.clone(), t)).collect())
}

/// Apply one transition under the guard that says the row is this unit's.
///
/// The row is re-read here rather than carried from the caller's earlier read:
/// between that read and this write another session may have moved the row,
/// and the guard can only refuse the stale state if it is checked against the
/// row as it stands now.
///
/// Which guard applies is read off the row, not chosen here: a designated row is
/// guarded by its `owner_unit` (a handover that rebinds it between the two reads
/// must win), and a row this unit took off the board is guarded by its status
/// transition — the claim already decided whose it is, and the store refuses a
/// move on a row that has left the expected state.
async fn transition<F>(
    backend: &dyn StateBackend,
    workspace: &str,
    task_id: &str,
    expected: &[TaskStatus],
    unit: &str,
    mutate: F,
) -> Result<(), Box<dyn Error>>
where
    F: FnOnce(&mut Task),
{
    let mut updated = backend
        .dag_get_task(workspace, task_id)
        .await?
        .ok_or_else(|| format!("task {task_id} does not exist"))?;
    if updated.owner_unit.as_deref() != Some(unit) && updated.claimed_by() != Some(unit) {
        return Err(format!(
            "task {task_id} is neither designated to {unit} nor taken by it; refusing to move it"
        )
        .into());
    }
    mutate(&mut updated);
    updated.updated_at = Utc::now();
    if updated.owner_unit.as_deref() == Some(unit) {
        backend
            .dag_transition_owned_task(workspace, &updated.id, expected, &updated, unit)
            .await?;
    } else {
        backend
            .dag_transition_task(workspace, &updated.id, expected, &updated)
            .await?;
    }
    Ok(())
}

/// Push every lease this unit holds forward.
///
/// Renewal is per task because the lease lives on the row: a worker that lost a
/// task to a reclaim has nothing to renew, and the count it prints is the
/// answer to "how much work does this unit still hold".
async fn heartbeat(
    backend: &dyn StateBackend,
    workspace: &str,
    unit: &str,
    lease_secs: u64,
) -> Result<usize, Box<dyn Error>> {
    let tasks = backend.dag_get_all_tasks(workspace).await?;
    let lease = chrono::Duration::seconds(lease_secs as i64);
    let mut renewed = 0usize;
    for task in tasks {
        // 两种说法都算这个人的：提交方指定给他，或者他在任务板上接走的。
        let designated = task.owner_unit.as_deref() == Some(unit);
        if (!designated && task.claimed_by() != Some(unit)) || task.status != TaskStatus::Running {
            continue;
        }
        if task.lease_owner.as_deref() != Some(unit) {
            // The row is running under a holder this unit cannot renew. That
            // is not a failure of the heartbeat: a lease that does not name
            // this unit is one this unit no longer answers for.
            continue;
        }
        let now = Utc::now();
        let mut updated = task;
        updated.lease_expires_at = Some(now + lease);
        updated.updated_at = now;
        if designated {
            backend
                .dag_transition_owned_task(
                    workspace,
                    &updated.id,
                    &[TaskStatus::Running],
                    &updated,
                    unit,
                )
                .await?;
        } else {
            backend
                .dag_transition_task(workspace, &updated.id, &[TaskStatus::Running], &updated)
                .await?;
        }
        renewed += 1;
    }
    Ok(renewed)
}

async fn queue(
    backend: &dyn StateBackend,
    workspace: &str,
    unit: &str,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let tasks = backend.dag_get_all_tasks(workspace).await?;
    let mut mine: Vec<Task> = tasks
        .into_iter()
        // 两种说法都算「这件活是我的」：提交方指定给我，或者我在任务板上接走了。
        // 只读第一种，接来的活就从这个人的队列里消失——他接了却看不到它。
        .filter(|t| t.owner_unit.as_deref() == Some(unit) || t.claimed_by() == Some(unit))
        // Face nodes name their owner on the same field and are not work: the
        // roster is read with `cogneva governance`, not from the queue.
        .filter(|t| t.is_executable)
        .filter(|t| {
            matches!(
                t.status,
                TaskStatus::Pending | TaskStatus::Scheduled | TaskStatus::Running
            )
        })
        .collect();
    mine.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.updated_at.cmp(&b.updated_at))
    });
    if json {
        println!("{}", serde_json::to_string_pretty(&mine)?);
        return Ok(());
    }
    println!("task\tstatus\tface\ttype\tupdated_at");
    for task in &mine {
        println!(
            "{}\t{}\t{}\t{:?}\t{}",
            task.id,
            task.status.as_str(),
            task.face_id.as_deref().unwrap_or("-"),
            task.task_type,
            task.updated_at.to_rfc3339(),
        );
    }
    // The census is a note about the reading, not part of it: on stdout it
    // would make `--json` unparseable and a piped table one line longer than
    // the header promises.
    eprintln!(
        "# generated_at={} unit={} tasks={}",
        Utc::now().to_rfc3339(),
        unit,
        mine.len()
    );
    Ok(())
}

/// The one task this unit can start right now.
///
/// The shared queue never offers an owned task, so the readiness the publisher
/// would have applied is this command's to apply: without it a worker would
/// have to claim tasks one by one and learn from refusals which of them the
/// graph is not ready to run. The count of owned tasks rides along because
/// "nothing ready" and "nothing assigned" are different answers to "why is
/// this unit idle", and a bare empty line gives neither.
async fn next(
    backend: &dyn StateBackend,
    workspace: &str,
    unit: &str,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let tasks = backend.dag_get_all_tasks(workspace).await?;
    let deps = dependency_state(backend, workspace).await?;
    let (ready, owned) = ready_owned(tasks, &deps, unit);
    match ready.first() {
        Some(task) if json => println!("{}", serde_json::to_string_pretty(task)?),
        Some(task) => println!("{}", task.id),
        None if json => println!("null"),
        None => {}
    }
    // Why this unit is idle is a note beside the answer, not the answer, so it
    // goes to stderr: stdout stays one task id (or `null`) that a caller can
    // read without stripping anything.
    eprintln!(
        "# generated_at={} unit={} ready={} owned={}",
        Utc::now().to_rfc3339(),
        unit,
        ready.len(),
        owned
    );
    Ok(())
}

/// How long a unit's presence outlives its last heartbeat.
///
/// The registry's own TTL is half a minute, which is shorter than the window
/// the idle rule reads over: the record would be gone before the rule could see
/// how long its owner had been quiet, and "quiet for ten minutes" and "never
/// registered" would both arrive as the same missing key. Keep the record past
/// that window and let the rule read a timestamp.
// cap: fixed — the record must outlive the idle window the rule reads; 1.5 windows is past that window with room for one renewal
// keep: 删掉后在位记录活得比它要盖住的空闲窗短，规则读到时记录已经没了；由「1.5 个空闲窗」兜住
const UNIT_PRESENCE_TTL_SECS: u64 = cog_core::OWNER_IDLE_AFTER_SECS as u64 * 3 / 2;

/// Record that this unit is alive, under the name its faces name it by.
///
/// The registration is rewritten rather than renewed: the registry's TTL is
/// shorter than any interval a person would choose between heartbeats, so a
/// renewal can legitimately find nothing to renew, and that is not a failure of
/// this command. Registering is idempotent and carries the fresh timestamp the
/// reading looks at.
async fn presence(unit: &str, workspace: &str, redis_url: &str) -> Result<(), Box<dyn Error>> {
    if redis_url.trim().is_empty() {
        return Err("no heartbeat store is configured: pass --redis-url or set \
                    dag_executor.redis_url"
            .into());
    }
    let registry = cog_storage::redis::RedisAgentRegistry::from_url(redis_url)
        .await?
        .with_ttl_seconds(UNIT_PRESENCE_TTL_SECS);
    let hostname = std::env::var("HOSTNAME").unwrap_or_else(|_| "external-worker".into());
    // The same name the staffing pass reads back: a unit that registers under
    // another role is present and is not somebody a face can be handed to, so
    // the writer and the predicate take the role from the same constant.
    let registration = cog_core::AgentRegistration::new(
        unit,
        hostname,
        "",
        cog_supervisor::registry::EXTERNAL_WORKER_ROLE,
        workspace,
        cog_core::ResourceInfo::default(),
    );
    use cog_core::AgentRegistry as _;
    registry.register(&registration).await?;
    Ok(())
}

/// How often a listening unit re-states that it is alive.
///
/// Half of [`UNIT_PRESENCE_TTL_SECS`], so one missed renewal still leaves the
/// record standing: a unit that is listening is alive whatever its queue looks
/// like, and the face readings ask the registry rather than the queue.
// cap: fixed — half the record TTL, so one missed renewal still leaves the record standing
// keep: 删掉后续期节奏与 TTL 脱钩，一次漏续就让记录消失；由「记录 TTL 的一半」兜住
const INBOX_PRESENCE_RENEWAL: Duration = Duration::from_secs(UNIT_PRESENCE_TTL_SECS / 2);

/// Read the messages other agents sent this unit, and acknowledge them.
///
/// The graph is one direction of this unit's traffic -- it asks for work and
/// answers with a result -- and the inbox is the other. Both exist, and a unit
/// that only ever pulled would be reachable as a name nobody can speak to: the
/// producer checks the registry before it publishes and refuses a name nobody
/// holds, so listening and registering are the same act here rather than two
/// steps a caller has to remember.
///
/// Registering matters for a second reason: the retirement pass deletes the
/// inbox of a unit the registry does not know, so a listener that never
/// registered would have the stream it is reading taken out from under it.
async fn inbox(unit: &str, endpoints: &Endpoints) -> Result<(), Box<dyn Error>> {
    let backend = transport(endpoints).await?;
    presence(unit, &endpoints.workspace, &endpoints.redis_url).await?;
    let renewal = {
        let unit = unit.to_string();
        let workspace = endpoints.workspace.clone();
        let redis_url = endpoints.redis_url.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(INBOX_PRESENCE_RENEWAL).await;
                if let Err(e) = presence(&unit, &workspace, &redis_url).await {
                    // Named rather than silent: a unit whose presence lapsed
                    // keeps reading, but nothing can be addressed to it, and
                    // that is not visible from inside the read loop.
                    eprintln!("# could not renew presence for {unit}: {e}");
                }
            }
        })
    };
    let consumer = cog_agent::AgentConsumer::new(unit, backend);
    let result = consumer
        .run(|message| async move {
            let line = serde_json::to_string(&message).map_err(cog_core::SFError::Serialization)?;
            // One line per message, printed before the ack: a reader that was
            // handed the message and then lost it would have been answered
            // with an acknowledgement it never earned.
            println!("{line}");
            Ok(())
        })
        .await;
    renewal.abort();
    result?;
    Ok(())
}

/// The owned tasks this unit can start now, and how many it owns at all.
///
/// Split out from the command so the filter is a function of the rows: the
/// readiness check is the whole reason this subcommand exists, and a check that
/// can only be exercised against a database is a check nobody runs.
fn ready_owned(tasks: Vec<Task>, deps: &HashMap<String, Task>, unit: &str) -> (Vec<Task>, usize) {
    let mut owned = 0usize;
    let mut ready: Vec<Task> = Vec::new();
    for task in tasks {
        let designated = task.owner_unit.as_deref() == Some(unit);
        // 「还欠我几件活」这个读数必须把接来的也算进去：只数指定的，一个人从
        // 任务板上接得越多，他看上去越闲。
        if (!designated && task.claimed_by() != Some(unit)) || !task.is_executable {
            continue;
        }
        owned += 1;
        if task.status == TaskStatus::Pending && task.is_ready(deps) {
            ready.push(task);
        }
    }
    ready.sort_by(|a, b| {
        b.priority
            .cmp(&a.priority)
            .then_with(|| a.updated_at.cmp(&b.updated_at))
    });
    (ready, owned)
}

/// Publish one result message on the transport the platform's executors read.
///
/// The platform picks NATS when URLs are configured and falls back to Redis
/// when NATS cannot be reached; mirroring that here is what keeps a result from
/// landing on a stream nobody reads. A transport that cannot be opened is an
/// error rather than a silent in-memory drop: the bytes would be lost exactly
/// when the worker believes it reported.
async fn publish(endpoints: &Endpoints, message: DagMessage) -> Result<(), Box<dyn Error>> {
    let payload = serde_json::to_vec(&message)?;
    let stream = cog_core::task_result_stream(&endpoints.workspace);
    let backend = transport(endpoints).await?;
    backend.publish(&stream, &payload).await?;
    eprintln!("# published to {stream}");
    Ok(())
}

async fn transport(endpoints: &Endpoints) -> Result<Arc<dyn MessageBackend>, Box<dyn Error>> {
    if !endpoints.nats_urls.is_empty() {
        match cog_stream::NatsMessageBackend::new(&cog_core::NatsConfig {
            urls: endpoints.nats_urls.clone(),
            ..Default::default()
        })
        .await
        {
            Ok(backend) => return Ok(Arc::new(backend)),
            Err(e) => eprintln!(
                "cogneva work: NATS is configured but unreachable ({e}); publishing to Redis"
            ),
        }
    }
    if endpoints.redis_url.trim().is_empty() {
        return Err(
            "no message transport is configured: pass --redis-url or set \
                    dag_executor.redis_url"
                .into(),
        );
    }
    let backend = cog_stream::RedisMessageBackend::new(&endpoints.redis_url).await?;
    Ok(Arc::new(backend))
}

fn message_id(kind: &str, task_id: &str) -> String {
    format!("work-{kind}-{task_id}-{}", Utc::now().timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    /// A pickup reads the dependencies it checks, not the whole ledger. The
    /// whole-graph read is `next`'s job; on `claim`/`start` it made one row's
    /// readiness pay for every row in the graph.
    #[test]
    fn a_pickup_reads_only_the_dependencies_it_checks() {
        let src = include_str!("work.rs");
        for marker in [
            "Action::Claim { task, team } =>",
            "Action::Start { task } =>",
        ] {
            let body = src.split(marker).nth(1).expect("动作的正文");
            let body = body.split("Action::").next().unwrap_or(body);
            assert!(
                body.contains("dependency_state_of"),
                "{marker} 没有按依赖取行"
            );
            assert!(!body.contains("dag_get_all_tasks"), "{marker} 仍然读整张图");
        }
    }

    #[test]
    fn every_subcommand_parses_with_its_operands() {
        let request = parse_args(&args(&["queue", "--unit", "8b"])).unwrap();
        assert_eq!(request.unit, "8b");
        assert_eq!(request.action, Action::Queue { json: false });

        let request = parse_args(&args(&["next", "--unit", "8b"])).unwrap();
        assert_eq!(request.action, Action::Next { json: false });

        let request = parse_args(&args(&["claim", "--unit", "8b", "--task", "t-1"])).unwrap();
        assert_eq!(
            request.action,
            Action::Claim {
                task: "t-1".into(),
                team: None
            }
        );

        // 接活的人可以顺手把组队方式钉在行上；名字原样交给执行时读的同一格。
        let request = parse_args(&args(&[
            "claim",
            "--unit",
            "8b",
            "--task",
            "t-1",
            "--team",
            "roundtable",
        ]))
        .unwrap();
        assert_eq!(
            request.action,
            Action::Claim {
                task: "t-1".into(),
                team: Some("roundtable".into())
            }
        );

        let request = parse_args(&args(&["heartbeat", "--unit", "8b"])).unwrap();
        assert_eq!(request.action, Action::Heartbeat);

        // Listening needs no task: the unit is the whole operand, and a
        // listener that had to name a task would have nothing to listen for.
        let request = parse_args(&args(&["inbox", "--unit", "8b"])).unwrap();
        assert_eq!(request.action, Action::Inbox);

        let request = parse_args(&args(&[
            "complete",
            "--unit",
            "8b",
            "--task",
            "t-1",
            "--result",
            "{\"ok\":true}",
        ]))
        .unwrap();
        assert_eq!(
            request.action,
            Action::Complete {
                task: "t-1".into(),
                result: serde_json::json!({"ok": true}),
            }
        );
    }

    #[test]
    fn a_listening_unit_renews_its_presence_before_the_record_lapses() {
        // The renewal is what keeps a listener addressable: a producer refuses
        // a name the registry does not hold, and the retirement pass deletes
        // the inbox of a unit it cannot find. A renewal at or beyond the
        // record's own lifetime would let both happen while the unit was
        // reading.
        assert!(
            INBOX_PRESENCE_RENEWAL < Duration::from_secs(UNIT_PRESENCE_TTL_SECS),
            "renewal {INBOX_PRESENCE_RENEWAL:?} must be inside the presence record's lifetime \
             of {UNIT_PRESENCE_TTL_SECS}s"
        );
    }

    #[test]
    fn a_missing_operand_is_refused_at_parse_time() {
        // Each of these would otherwise reach a transition that names no task.
        assert!(parse_args(&args(&["claim", "--unit", "8b"])).is_err());
        assert!(parse_args(&args(&["fail", "--unit", "8b", "--task", "t-1"])).is_err());
        assert!(parse_args(&args(&["queue"])).is_err());
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["queue", "--unit", ""])).is_err());
        assert!(parse_args(&args(&["queue", "--unit", "8b", "--nope"])).is_err());
    }

    fn owned(id: &str, owner: &str) -> Task {
        let mut task = Task::new(id, cog_core::TaskType::DagNode, serde_json::json!({}));
        task.owner_unit = Some(owner.into());
        task
    }

    /// A task whose dependencies are not finished is the case the shared queue
    /// used to filter out. Carry that filter here or the worker starts work the
    /// graph is not ready to run -- and nothing in the reading would say why.
    #[test]
    fn a_blocked_task_is_not_offered_and_the_count_says_how_much_is_owned() {
        let mut dag: HashMap<String, Task> = HashMap::new();
        let mut done = owned("dep-done", "8b");
        done.status = TaskStatus::Completed;
        let mut open = owned("dep-open", "8b");
        open.status = TaskStatus::Running;
        dag.insert(done.id.clone(), done);
        dag.insert(open.id.clone(), open);

        let mut ready = owned("ready", "8b");
        ready.blocked_by = vec!["dep-done".into()];
        ready.priority = 5;
        let mut blocked = owned("blocked", "8b");
        blocked.blocked_by = vec!["dep-open".into()];
        blocked.priority = 9;
        let mut other = owned("someone-elses", "6e");
        other.priority = 100;
        let mut face = owned("a-face", "8b");
        face.is_executable = false;

        let (picked, owned_count) = ready_owned(vec![ready, blocked, other, face], &dag, "8b");
        assert_eq!(
            picked.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["ready"],
            "the blocked task ranks higher but cannot run yet"
        );
        assert_eq!(
            owned_count, 2,
            "the face node and another unit's task are not this unit's work"
        );
    }

    /// 接活时选定的拓扑落在执行时读的那一格上，认不出的名字一个字节也不落。
    ///
    /// 写侧与读侧是两段代码：`--team` 只被解析、没人写进行里的话，运行起来
    /// 照样退回测量，而命令行看起来已经接受了这个决定。
    #[test]
    fn the_team_the_claimant_chose_lands_on_the_row_it_claims() {
        let mut row = Task::new("t-1", cog_core::TaskType::DagNode, serde_json::json!({}));

        declare_team(&mut row, None).expect("没选拓扑不是错误");
        assert!(
            row.input.get(cog_collaboration::INPUT_TEAM).is_none(),
            "没表态就不该在行上留下一个值"
        );

        declare_team(&mut row, Some("pipeline".into())).expect("pipeline 是可写的执行图名");
        assert_eq!(
            row.input
                .get(cog_collaboration::INPUT_TEAM)
                .and_then(|v| v.as_str()),
            Some("pipeline"),
            "负责人写的执行图名必须落在执行时读的同一格上"
        );

        let mut untouched = Task::new("t-2", cog_core::TaskType::DagNode, serde_json::json!({}));
        let err = declare_team(&mut untouched, Some("debate".into()))
            .expect_err("debate 不是本 build 认得的图名");
        assert!(err.contains("debate"), "{err}");
        assert!(
            untouched.input.get(cog_collaboration::INPUT_TEAM).is_none(),
            "被拒的名字不留在行上，等一次运行去猜"
        );

        let err = declare_team(&mut untouched, Some("plan_only".into()))
            .expect_err("plan_only 是分解路径的模式，不是原子运行能选的拓扑");
        assert!(err.contains("plan_only"), "{err}");
    }

    /// 从任务板上接来的活，也算这个 unit 手上欠着的。
    #[test]
    fn a_row_taken_off_the_board_counts_as_owned_too() {
        let dag: HashMap<String, Task> = HashMap::new();
        let mut taken = Task::new("taken", cog_core::TaskType::DagNode, serde_json::json!({}));
        taken.take_claim("8b", chrono::Duration::seconds(300), chrono::Utc::now());
        let (picked, owned_count) = ready_owned(vec![taken], &dag, "8b");
        assert!(
            picked.is_empty(),
            "已经接走的行在等 start，不在等下一次挑选"
        );
        assert_eq!(
            owned_count, 1,
            "接了却没被数进手上的活，这个人会越干越显得闲"
        );
    }

    /// The idle rule answers "how long has this owner been quiet" from a
    /// timestamp. If the record expires sooner than the rule's window, that
    /// question loses its answer before it can be asked and every quiet owner
    /// reads the same as one that was never registered.
    #[test]
    fn a_units_presence_outlives_the_window_the_idle_rule_reads_over() {
        assert!(
            UNIT_PRESENCE_TTL_SECS > cog_core::OWNER_IDLE_AFTER_SECS as u64,
            "presence TTL {UNIT_PRESENCE_TTL_SECS}s expires before the idle window \
             ({OWNER_IDLE_AFTER_SECS}s) can be observed",
            OWNER_IDLE_AFTER_SECS = cog_core::OWNER_IDLE_AFTER_SECS
        );
    }

    /// Higher priority first, then the one that has been waiting longest.
    #[test]
    fn ready_tasks_are_offered_in_priority_order() {
        let dag: HashMap<String, Task> = HashMap::new();
        let mut low = owned("low", "8b");
        low.priority = 1;
        let mut high = owned("high", "8b");
        high.priority = 9;
        let (picked, _) = ready_owned(vec![low, high], &dag, "8b");
        assert_eq!(picked[0].id, "high");
    }

    /// The face travels as the roster spells it, not as an invented ASCII name.
    ///
    /// Every real face id is Chinese and some carry a slash; a fixture with a
    /// hyphenated ASCII id proves the field is copied and says nothing about
    /// whether the spelling the roster actually uses survives the trip -- a
    /// normalisation that mangles `/` or non-ASCII would leave every row filed
    /// under a face the readings never count, and every assertion here would
    /// still pass.
    fn file_args() -> Vec<String> {
        args(&[
            "file",
            "--unit",
            "8b",
            "--task",
            "close-the-ci-gap",
            "--goal",
            "Close the gap on the CI/构建/部署 face",
            "--face",
            "CI/构建/部署",
            "--acceptance",
            "CI is green on main",
        ])
    }

    /// The same invocation with one flag and its value taken out.
    fn file_without(flag: &str) -> Vec<String> {
        let mut items = file_args();
        let at = items
            .iter()
            .position(|item| item == flag)
            .unwrap_or_else(|| panic!("{flag} is not in the fixture"));
        items.drain(at..=at + 1);
        items
    }

    #[test]
    fn file_parses_and_refuses_each_operand_it_goes_on_to_need() {
        let request = parse_args(&file_args()).unwrap();
        assert_eq!(
            request.action,
            Action::File {
                task: "close-the-ci-gap".into(),
                goal: "Close the gap on the CI/构建/部署 face".into(),
                face: Some("CI/构建/部署".into()),
                acceptance: vec!["CI is green on main".into()],
                priority: 1,
                blocked_by: Vec::new(),
                declared_secs: UNIT_WORK_DECLARED_SECS,
            }
        );
        // Each of these would otherwise reach a row that says less than a row
        // has to: no goal means nothing a reader could act on, no criterion
        // means nothing that says when it is done, and no id means a row nobody
        // can name. The face is not in this list: a unit that owns no face
        // still files its own work, and the row then serves none.
        for flag in ["--task", "--goal", "--acceptance"] {
            assert!(
                parse_args(&file_without(flag)).is_err(),
                "file accepted a missing {flag}"
            );
        }
        let mut bad_priority = file_args();
        bad_priority.push("--priority".into());
        bad_priority.push("high".into());
        assert!(parse_args(&bad_priority).is_err());
    }

    /// What this command sends has to be a submission the door accepts and
    /// turns into the row its readers expect.
    ///
    /// Every field asserted here is one the door copies onto the row: the face
    /// and the unit it is bound to (resolved against the roster at the door),
    /// the criteria that say what done means (carried onto the row, and left in
    /// `input` where a reader shows a task's own words), the declared budget,
    /// the blockers and the verified claim. A submission that dropped any of
    /// them would be accepted as something else than what the caller meant.
    #[test]
    fn the_filing_is_a_submission_the_door_turns_into_the_row() {
        let request = parse_args(&file_args()).unwrap();
        let Action::File {
            task,
            goal,
            face,
            acceptance,
            priority,
            blocked_by,
            declared_secs,
        } = request.action
        else {
            panic!("file must parse as file");
        };
        let filing = Filing {
            id: &task,
            goal: &goal,
            face: face.as_deref(),
            acceptance: &acceptance,
            priority,
            blocked_by: &blocked_by,
            declared_secs,
        };
        let body = filing_body(&filing, &request.unit, "cogneva").unwrap();

        assert_eq!(
            body["intent_kind"], "task",
            "a goal submission is decomposed; this one is already decided"
        );
        assert_eq!(body["workspace_id"], "cogneva");
        let rows = body["tasks"].as_array().expect("one row");
        assert_eq!(rows.len(), 1);
        let row = &rows[0];
        assert_eq!(row["id"], "close-the-ci-gap");
        assert_eq!(row["task_type"], UNIT_WORK_KIND);
        assert_eq!(row["face_id"], "CI/构建/部署");
        assert_eq!(row["owner_unit"], "8b");
        assert_eq!(row["priority"], 1);
        assert_eq!(row["declared_duration_seconds"], UNIT_WORK_DECLARED_SECS);
        assert_eq!(
            row["action_planner_meta"]["verified"], true,
            "without the verified claim the orchestrator plans the row again"
        );
        assert_eq!(
            row["terminal"], "CI is green on main",
            "a verified row states what done means in its terminal, or the door refuses it"
        );
        assert_eq!(row["input"]["goal"], goal);
    }

    /// The body has to be read by the door as what this command meant.
    ///
    /// Both sides spell the submission in JSON, and serde ignores a key it does
    /// not know: renaming `face_id` on either side would leave the request
    /// valid, the row unbound, and the drift reading to report the mismatch
    /// later. Deserialising into the door's own type is what holds the two
    /// spellings together -- a field either arrives under the name the door
    /// reads or it does not arrive at all.
    #[test]
    fn the_door_reads_the_filing_as_the_task_it_was_meant_to_be() {
        use cog_gateway::tasks::{CreateTaskRequest, IntentKind};

        let request = parse_args(&file_args()).unwrap();
        let Action::File {
            task,
            goal,
            face,
            acceptance,
            priority,
            blocked_by,
            declared_secs,
        } = request.action
        else {
            panic!("file must parse as file");
        };
        let filing = Filing {
            id: &task,
            goal: &goal,
            face: face.as_deref(),
            acceptance: &acceptance,
            priority,
            blocked_by: &blocked_by,
            declared_secs,
        };
        let body = filing_body(&filing, &request.unit, "cogneva").unwrap();
        let read: CreateTaskRequest =
            serde_json::from_value(body).expect("the door's own type must accept this body");

        assert_eq!(read.intent_kind, IntentKind::Task);
        assert_eq!(read.workspace_id, "cogneva");
        let rows = read.tasks.expect("one row");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, "close-the-ci-gap");
        assert_eq!(rows[0].face_id.as_deref(), Some("CI/构建/部署"));
        assert_eq!(rows[0].owner_unit.as_deref(), Some("8b"));
        assert_eq!(rows[0].declared_duration_seconds, UNIT_WORK_DECLARED_SECS);
        assert!(
            rows[0]
                .action_planner_meta
                .as_ref()
                .is_some_and(|claim| claim.verified),
            "the row is injected without decomposition only if this claim arrives"
        );
    }

    /// A unit that owns no face has none to name, and its work still has to
    /// exist in the graph: the row says who holds it and nothing about a face.
    ///
    /// Absent is not empty. An empty `face_id` names a face the roster does not
    /// have, so the door would refuse the row over a face nobody meant -- and a
    /// caller who wrote `--face ""` meant "no face", not "a face called blank".
    #[test]
    fn a_filing_with_no_face_is_the_units_own_row() {
        use cog_gateway::tasks::{CreateTaskRequest, IntentKind};

        let stated = vec!["the row is filed and started".to_string()];
        let mut own = filing("own-work", "do the thing", &stated);
        own.face = None;
        let body = filing_body(&own, "89", "cogneva").unwrap();

        let rows = body["tasks"].as_array().expect("one row");
        assert!(
            rows[0].get("face_id").is_none(),
            "no face is absent, not a name the roster would be asked about"
        );
        assert_eq!(rows[0]["owner_unit"], "89");

        let read: CreateTaskRequest =
            serde_json::from_value(body).expect("the door's own type must accept this body");
        assert_eq!(read.intent_kind, IntentKind::Task);
        let rows = read.tasks.expect("one row");
        assert_eq!(rows[0].face_id, None);
        assert_eq!(rows[0].owner_unit.as_deref(), Some("89"));

        let mut blank = filing("own-work", "do the thing", &stated);
        blank.face = Some("   ");
        assert!(
            filing_body(&blank, "89", "cogneva").is_err(),
            "a blank face is neither a face nor an omission"
        );
    }

    /// A criterion made of blanks is a list that says nothing. Filed as it
    /// arrives, it would pass every "is there an acceptance" test downstream
    /// while stating nothing at all.
    fn filing<'a>(id: &'a str, goal: &'a str, acceptance: &'a [String]) -> Filing<'a> {
        Filing {
            id,
            goal,
            face: Some("CI/构建/部署"),
            acceptance,
            priority: 1,
            blocked_by: &[],
            declared_secs: UNIT_WORK_DECLARED_SECS,
        }
    }

    #[test]
    fn a_blank_acceptance_criterion_is_not_an_answer() {
        let nobody: Vec<String> = Vec::new();
        assert!(
            filing_body(&filing("t", "g", &nobody), "8b", "ws").is_err(),
            "no criterion at all"
        );
        let blanks = vec!["   ".to_string(), String::new()];
        assert!(filing_body(&filing("t", "g", &blanks), "8b", "ws").is_err());
        let stated = vec!["a".to_string()];
        assert!(filing_body(&filing("  ", "g", &stated), "8b", "ws").is_err());
        assert!(filing_body(&filing("t", " ", &stated), "8b", "ws").is_err());
    }

    /// The executor's own row default is five minutes, sized for one dispatched
    /// round. Nothing ends the row at the declared number -- a held row is
    /// judged by whether its holder keeps stepping -- so this field is what a
    /// reader sizes its patience from, and a filed row that said five minutes
    /// would tell every reader a unit's work is one round long.
    #[test]
    fn a_filed_row_declares_a_units_length_not_one_executor_round() {
        let stated = vec!["CI is green on main".to_string()];
        let body = filing_body(&filing("t", "g", &stated), "8b", "ws").unwrap();
        let stated_duration = body["tasks"][0]["declared_duration_seconds"]
            .as_u64()
            .expect("the budget travels with the submission");
        assert!(
            stated_duration > 300,
            "a filed row reading as one dispatched round misstates the unit's work"
        );
        assert_eq!(stated_duration, UNIT_WORK_DECLARED_SECS);
    }

    /// The door is addressed the way every other caller of that face addresses
    /// it, and a deployment that opens no such face says so instead of failing
    /// at connect time with an address nobody meant.
    #[test]
    fn the_door_is_addressed_by_the_deployment_name_or_the_port() {
        assert_eq!(
            door_base(Some("http://10.0.0.5:8085/"), None, 8085).unwrap(),
            "http://10.0.0.5:8085",
            "an explicit address wins, without its trailing slash"
        );
        assert_eq!(
            door_base(None, Some("http://cogneva:8085"), 9999).unwrap(),
            "http://cogneva:8085",
            "the name the deployment gave this face wins over the default"
        );
        assert_eq!(door_base(None, None, 8085).unwrap(), "http://cogneva:8085");
        let refused = door_base(None, None, 0).unwrap_err();
        assert!(
            refused.contains(cog_core::MEMORY_API_BASE_ENV),
            "a deployment with no face to file through must name the setting that points at one: {refused}"
        );
    }

    /// `--door-url` is an operand of `file`, not a free-floating flag: it must
    /// reach the request, and it must not become a way to smear the subcommand.
    #[test]
    fn file_takes_the_door_address_as_an_operand() {
        let mut items = file_args();
        items.push("--door-url".into());
        items.push("http://10.0.0.5:8085".into());
        let request = parse_args(&items).unwrap();
        assert_eq!(request.door_url.as_deref(), Some("http://10.0.0.5:8085"));
        items.pop();
        assert!(
            parse_args(&items).is_err(),
            "--door-url without its value must not parse"
        );
    }

    #[test]
    fn a_result_may_be_empty_but_must_be_json() {
        let request = parse_args(&args(&["complete", "--unit", "8b", "--task", "t-1"])).unwrap();
        assert_eq!(
            request.action,
            Action::Complete {
                task: "t-1".into(),
                result: serde_json::Value::Null,
            }
        );
        assert!(parse_args(&args(&[
            "complete", "--unit", "8b", "--task", "t-1", "--result", "not json",
        ]))
        .is_err());
    }
}
