//! `cogneva governance` — the host's one-shot view of the face graph.
//!
//! The faces, their owners and their verdict are not kept anywhere of their
//! own: they are nodes in the task graph, and the graph is in the shared
//! database. This command opens that database directly rather than going
//! through the gateway, for the same reason `write-role` does — the caller may
//! be a host process with no platform token, and two ways to reach the same
//! row would be two places to keep in step. It calls the same functions the
//! resident loop calls, so there is no second reading and no second truth.
//!
//! It never writes a verdict down. `faces` and `drift` compute from the graph
//! at the moment they run, and print that moment with the answer; `project`
//! writes the same computation to files, stamped with when it was taken.
//!
//! The one write is `import-faces`, which takes the roster file and puts each
//! row into the graph through the same import the HTTP face uses. A row whose
//! ownership has already moved past the file's first revision keeps its
//! ownership: the file says what ownership was proposed, the graph says what
//! was signed. With `--keep-ownership` no existing row's ownership moves at
//! all, which is the mode a clock-driven writer runs in.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};

use cog_core::{
    Face, FaceImportOutcome, FaceKind, FaceSpec, GovernanceStore, Handover, PrincipleState,
    StateBackend, Task, TaskStatus, HANDOVER_TASK_TYPE,
};
use cog_orchestrator::face_drift::UnexplainedOwner;
use cog_storage::{
    PostgresChangeLedgerStore, PostgresGovernanceStore, PostgresPrincipleLedgerStore,
    PostgresStateBackend, RedisAgentRegistry,
};

/// Columns of a roster row, in the order the file writes them.
///
/// One list, so the header the projection writes and the position the import
/// reads cannot come apart: a column added on either side is added here once,
/// and the arity check below is the list's own length rather than a second
/// number that has to be kept equal by hand.
const ROSTER_COLUMNS: &[&str] = &[
    "face",
    "kind",
    "owner",
    "deputy",
    "witness",
    "time_share",
    "vacancy_until",
    "vacancy_assigner",
    "gap_task",
    "first_reading",
    "entry_path",
    "updated_at",
    "source_fronts",
];

pub const USAGE: &str = "\
cogneva governance <SUBCOMMAND> [OPTIONS]

Reads and seeds the face graph. Faces are non-executable task nodes, so every
answer below is computed from the task graph at the moment it is asked for.

SUBCOMMANDS:
    faces [--brief]        Print every face with its owner and staffing.
                           --brief prints one line per face, for a reader that
                           only needs owner and kind.
    drift [--json]         Print the current verdict of every face. Reads the
                           workers' heartbeats too; an owner nobody can see
                           reads unread, never green.
    project --out <dir>    Write faces.tsv, drift.tsv, decisions.tsv,
                           tasks.tsv and one <kind>.tsv per declaration kind
                           into <dir>, each with its generated_at and the
                           graph's largest revision. This is the write a
                           freshness gate reads.
    import-faces --from <file> [--keep-ownership]
                           Put each roster row into the graph. Columns:
                           face kind owner deputy witness time_share
                           vacancy_until vacancy_assigner gap_task first_reading
                           entry_path updated_at source_fronts
                           Idempotent; printed counts say what happened.
                           --keep-ownership refreshes descriptions and never
                           moves an existing face: the continuous writer uses
                           it, because a clock re-reading a file is not a
                           decision to hand a face over, and only a signed
                           handover carries the work bound to the face.
                           `--from -` reads stdin, so the one-time move of a
                           deleted roster file needs nothing staged on the pod.
    handover <SUB>         Open, sign, apply, withdraw or list a move of a face
                           from one unit to another. A move counts only when
                           every required unit signed and it was applied.
    vote <SUB>             Open, cast, withdraw, close or list a decision.
                           Ballot rules are written at open time and never
                           rewritten; a principle that settles the question
                           records its basis and closes with no votes.
    readings               Print the host-reading roster, four columns:
                           producer script note series-families. This is the
                           list the host aggregator runs: the readings live in
                           the graph, not in a file somebody edits.
    import-readings --from <file>
                           Put every row of a four-column roster into the graph
                           and cancel the rows the file no longer names. The
                           import is authoritative in both directions, so a
                           script that was deleted leaves the roster in the same
                           act that removes it. `--from -` reads stdin, which is
                           how a host with no database credentials feeds it in:
                           `kubectl exec -i ... import-readings --from -`.
    drivers                Print the driver roster, five columns:
                           front kind unit stopped-reading host. One unit is one
                           node; a unit that drives several fronts states its
                           stopped-reading once per front. The self-sufficiency
                           gate parses this exactly as it parsed the declaration
                           file, which no longer exists.
    import-drivers --from <file> [--upsert]
                           Put a five-column roster into the graph. Without
                           --upsert it replaces the roster: units the input no
                           longer names are cancelled, which is the shape of the
                           one-time move of the legacy declaration table.
                           --upsert only writes the units the input names: the
                           host re-reads the unit files that exist, and a unit
                           that is not installed is a red the gate must keep
                           seeing, not a row to drop. `--from -` reads stdin for
                           the same reason as import-readings — the host that
                           owns the units holds no database credentials.
    fronts                 Print the closed set of fronts the self-sufficiency
                           gate judges, two columns: front what-it-covers. The
                           gate pairs the first column with the driver roster's
                           first column; ownership is not here, because the face
                           node owns it and a signed handover moves it.
    import-fronts --from <file> [--upsert]
                           Put a front roster into the graph. Columns past the
                           second are ignored and counted: the legacy file
                           carried owner and deputy there, and importing them
                           would be a second ownership truth. Without --upsert
                           the input replaces the set (fronts it no longer names
                           are cancelled); --upsert only writes the fronts it
                           names. `--from -` reads stdin, so the one-time move
                           of the deleted file needs nothing staged on the pod.
    exemptions             Print every exemption in force, one line per row:
                           kind, the kind's columns, then its expiry date. A
                           row states why it exists and the last day it is in
                           force; a reader judges the date, not a prose memory.
    import-exemptions --from <file> [--upsert]
                           Put exemption rows into the graph. Without --upsert
                           the input is the whole set in force: rows it no
                           longer states are withdrawn from their kind's node.
                           --upsert only adds or renews the rows it names, which
                           is how one exemption is granted without restating the
                           rest. `--from -` reads stdin for the same reason as
                           the other imports.
    declarations --kind <kind>
                           Print one declaration table from the graph: the rows
                           a host reading judges against, in the kind's own
                           columns and no header. Kinds:
                           face-reading-criteria, principle-face-map.
    import-declarations --kind <kind> --from <file> [--upsert]
                           Put a declaration table into the graph. Without
                           --upsert the input is the whole table: rows it no
                           longer states are withdrawn from the kind's node.
                           Row contracts and closed sets are enforced here, so
                           a row the reader cannot use is refused on import.
    progress [--json]
                           One reading of three ledgers at the same instant: the
                           task graph by the unit it names, the change account,
                           and the principle account. The task section says who
                           holds each open row and whether that unit still
                           answers, because a name in the owner column with
                           nobody behind it is the one way ownership fails while
                           every count still looks calm. Rows nobody owns are
                           counted on their own rather than folded into an
                           unnamed remainder.
    assign [--face <id>] [--workspace <id>]
                           Give every staffed face one standing work row,
                           owned by the face's owner and carrying its face id,
                           so the owner's queue is that row and the reading
                           can tell an idle face from a face nobody gave work
                           to. Idempotent per face: an open row is kept, a row
                           the drift pass released is taken back once its owner
                           answers to the heartbeat store again, and a face
                           whose owner has no heartbeat key is counted as
                           absent instead of being given a row it cannot hold.

OPTIONS:
    --database-url <url>   Override the graph's URL. Default: COGNEVA_DATABASE_URL,
                           then the application configuration.
    --redis-url <url>      Override the heartbeat store's URL. Default: the
                           application configuration (dag_executor.redis_url,
                           which COGNEVA_REDIS_URL overrides). Without it every
                           staffed face reads unread.";

/// What the caller asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Faces {
        brief: bool,
    },
    Drift {
        json: bool,
    },
    Project {
        out: PathBuf,
    },
    ImportFaces {
        from: PathBuf,
        /// Refresh descriptions without moving any face's ownership. The
        /// continuous writer asks for this: a clock re-reading a file is not a
        /// decision to hand a face over, and the only act that carries the
        /// work bound to a face is a signed handover.
        keep_ownership: bool,
    },
    Assign {
        face: Option<String>,
        workspace: Option<String>,
    },
    /// 三本账的一拍进度：谁负责什么、他还在不在、落地了多少。
    Progress {
        json: bool,
    },
    /// The host-reading roster, four columns, straight from the graph.
    Readings,
    ImportReadings {
        from: PathBuf,
    },
    /// The driver roster, five columns, straight from the graph.
    Drivers,
    ImportDrivers {
        from: PathBuf,
        /// Only write the units the input names. The host's reconciliation uses
        /// this; the one-time replacement of the legacy table does not.
        upsert: bool,
    },
    /// The closed set of fronts, two columns, straight from the graph.
    Fronts,
    ImportFronts {
        from: PathBuf,
        /// Only write the fronts the input names, so a declaration of one new
        /// front cannot narrow the gate's scope to that one.
        upsert: bool,
    },
    /// Every exemption in force, one row per line, straight from the graph.
    Exemptions,
    ImportExemptions {
        from: PathBuf,
        /// Only state the rows the input names: granting one exemption must not
        /// silently withdraw the others that were in force.
        upsert: bool,
    },
    /// One declaration table, straight from the graph: the rows a host reading
    /// judges against.
    Declarations {
        kind: String,
    },
    ImportDeclarations {
        from: PathBuf,
        kind: String,
        upsert: bool,
    },
    // Boxed: a handover carries a spec whose text fields make it the widest
    // variant, and every other action would pay for that width. One CLI
    // process builds exactly one of these, so the extra allocation costs
    // nothing a caller can observe.
    Act(Box<crate::governance_acts::Act>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub action: Action,
    pub database_url: Option<String>,
    pub redis_url: Option<String>,
}

/// Parse the arguments after `governance`.
///
/// Pure so that what a subcommand needs is testable without a database.
pub fn parse_args(args: &[String]) -> Result<Request, String> {
    // The two families that act on the graph rather than read it have their
    // own grammar: one extra word and repeatable options. The endpoint flags
    // belong to this level, so they are taken out before the delegate sees the
    // rest.
    if matches!(args.first().map(String::as_str), Some("handover" | "vote")) {
        let mut rest: Vec<String> = Vec::new();
        let mut database_url: Option<String> = None;
        let mut redis_url: Option<String> = None;
        let mut iter = args.iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--database-url" => {
                    database_url = Some(iter.next().ok_or("--database-url needs a value")?.clone());
                }
                "--redis-url" => {
                    redis_url = Some(iter.next().ok_or("--redis-url needs a value")?.clone());
                }
                other => rest.push(other.to_string()),
            }
        }
        return Ok(Request {
            action: Action::Act(Box::new(crate::governance_acts::parse_args(&rest)?)),
            database_url,
            redis_url,
        });
    }
    let mut database_url: Option<String> = None;
    let mut redis_url: Option<String> = None;
    let mut brief = false;
    let mut json = false;
    let mut keep_ownership = false;
    let mut upsert = false;
    let mut out: Option<PathBuf> = None;
    let mut from: Option<PathBuf> = None;
    let mut face: Option<String> = None;
    let mut workspace: Option<String> = None;
    let mut kind: Option<String> = None;

    let mut subcommand: Option<&str> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--database-url" => {
                database_url = Some(iter.next().ok_or("--database-url needs a value")?.clone());
            }
            "--redis-url" => {
                redis_url = Some(iter.next().ok_or("--redis-url needs a value")?.clone());
            }
            "--brief" => brief = true,
            "--json" => json = true,
            "--keep-ownership" => keep_ownership = true,
            "--upsert" => upsert = true,
            "--out" => {
                out = Some(PathBuf::from(iter.next().ok_or("--out needs a directory")?));
            }
            "--from" => {
                from = Some(PathBuf::from(iter.next().ok_or("--from needs a file")?));
            }
            "--face" => {
                face = Some(iter.next().ok_or("--face needs a face id")?.clone());
            }
            "--workspace" => {
                workspace = Some(iter.next().ok_or("--workspace needs an id")?.clone());
            }
            "--kind" => {
                kind = Some(iter.next().ok_or("--kind needs a name")?.clone());
            }
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            other => {
                if subcommand.replace(other).is_some() {
                    return Err(format!("unexpected argument {other}"));
                }
            }
        }
    }

    let action = match subcommand {
        Some("faces") => Action::Faces { brief },
        Some("drift") => Action::Drift { json },
        Some("project") => Action::Project {
            out: out.ok_or("project needs --out <dir>")?,
        },
        Some("import-faces") => Action::ImportFaces {
            from: from.ok_or("import-faces needs --from <file>")?,
            keep_ownership,
        },
        Some("assign") => Action::Assign { face, workspace },
        Some("progress") => Action::Progress { json },
        Some("readings") => Action::Readings,
        Some("import-readings") => Action::ImportReadings {
            from: from.ok_or("import-readings needs --from <file>")?,
        },
        Some("drivers") => Action::Drivers,
        Some("import-drivers") => Action::ImportDrivers {
            from: from.ok_or("import-drivers needs --from <file>")?,
            upsert,
        },
        Some("fronts") => Action::Fronts,
        Some("import-fronts") => Action::ImportFronts {
            from: from.ok_or("import-fronts needs --from <file>")?,
            upsert,
        },
        Some("exemptions") => Action::Exemptions,
        Some("import-exemptions") => Action::ImportExemptions {
            from: from.ok_or("import-exemptions needs --from <file>")?,
            upsert,
        },
        Some("declarations") => Action::Declarations {
            kind: known_kind(kind)?,
        },
        Some("import-declarations") => Action::ImportDeclarations {
            from: from.ok_or("import-declarations needs --from <file>")?,
            kind: known_kind(kind)?,
            upsert,
        },
        Some(other) => return Err(format!("unknown governance subcommand {other}")),
        None => return Err("governance needs a subcommand".into()),
    };
    Ok(Request {
        action,
        database_url,
        redis_url,
    })
}

/// Run one governance command, printing what it read.
pub async fn run_from_args() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let request = match parse_args(&args) {
        Ok(request) => request,
        Err(e) => {
            eprintln!("cogneva governance: {e}");
            eprintln!("{USAGE}");
            return Err(e.into());
        }
    };
    run(request).await
}

async fn run(request: Request) -> Result<(), Box<dyn Error>> {
    let config = crate::config_loader::load();
    let database_url = request
        .database_url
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
    let redis_url = request.redis_url.or_else(|| {
        let url = config.dag_executor.redis_url.trim();
        (!url.is_empty()).then(|| url.to_string())
    });

    let pool = sqlx::PgPool::connect(&database_url).await?;
    let assign_pool = pool.clone();
    let progress_pool = pool.clone();
    let store: Arc<dyn GovernanceStore> = Arc::new(PostgresGovernanceStore::new(pool));

    match request.action {
        Action::Faces { brief } => faces(&*store, brief).await?,
        Action::Drift { json } => drift(&*store, redis_url.as_deref(), json).await?,
        Action::Project { out } => project(&*store, redis_url.as_deref(), &out).await?,
        Action::ImportFaces {
            from,
            keep_ownership,
        } => {
            import_faces(
                &*store,
                &assign_pool,
                &from,
                keep_ownership,
                &config.dag_executor.workspace_id,
            )
            .await?
        }
        Action::Assign { face, workspace } => {
            let workspace = workspace.unwrap_or_else(|| config.dag_executor.workspace_id.clone());
            let (registry, note) = agent_registry(redis_url.as_deref()).await;
            if let Some(note) = note {
                eprintln!("cogneva governance: {note}");
            }
            let presence = registry.map(RedisPresenceProbe);
            assign(
                &*store,
                &assign_pool,
                &workspace,
                face.as_deref(),
                presence
                    .as_ref()
                    .map(|p| p as &dyn crate::governance_acts::PresenceProbe),
            )
            .await?;
        }
        Action::Progress { json } => {
            // 在岗账读不出来时这条读数照样成立：每个 unit 的 `presence` 会落成
            // `unreadable`，而不是把所有人读成「不在」。
            let (registry, note) = agent_registry(redis_url.as_deref()).await;
            if let Some(note) = note {
                eprintln!("cogneva governance: {note}");
            }
            let backend = PostgresStateBackend::new(progress_pool.clone());
            let events: Arc<dyn cog_core::EventStore> =
                Arc::new(cog_storage::postgres::event_log::EventLogStore::new(
                    progress_pool.clone(),
                    "cogneva",
                ));
            let change: Arc<dyn cog_core::ChangeLedgerStore> =
                Arc::new(PostgresChangeLedgerStore::new(progress_pool.clone()).with_events(events));
            let principle: Arc<dyn cog_core::PrincipleLedgerStore> =
                Arc::new(PostgresPrincipleLedgerStore::new(progress_pool));
            progress(
                &*store,
                &backend,
                change.as_ref(),
                principle.as_ref(),
                registry
                    .as_deref()
                    .map(|r| r as &dyn cog_core::AgentRegistry),
                &config.dag_executor.workspace_id,
                json,
            )
            .await?
        }
        Action::Readings => readings_roster(&*store).await?,
        Action::ImportReadings { from } => import_readings(&*store, &from).await?,
        Action::Drivers => drivers_roster(&*store).await?,
        Action::ImportDrivers { from, upsert } => import_drivers(&*store, &from, upsert).await?,
        Action::Fronts => fronts_roster(&*store).await?,
        Action::ImportFronts { from, upsert } => import_fronts(&*store, &from, upsert).await?,
        Action::Exemptions => exemptions_roster(&*store).await?,
        Action::ImportExemptions { from, upsert } => {
            import_exemptions(&*store, &from, upsert).await?
        }
        Action::Declarations { kind } => declarations_table(&*store, &kind).await?,
        Action::ImportDeclarations { from, kind, upsert } => {
            import_declarations(&*store, &from, &kind, upsert).await?
        }
        Action::Act(act) => {
            // The heartbeat store is what an exit handover's apply step
            // re-reads. Without it the command still works for every handover
            // whose signatures are all human; only the one that replaced a
            // signature with an absence has nothing to check it against.
            let (registry, note) = agent_registry(redis_url.as_deref()).await;
            if let Some(note) = note {
                eprintln!("cogneva governance: {note}");
            }
            let probe = registry.map(RedisPresenceProbe);
            crate::governance_acts::run_with_presence(
                *act,
                &*store,
                probe
                    .as_ref()
                    .map(|p| p as &dyn crate::governance_acts::PresenceProbe),
                Utc::now(),
            )
            .await?
        }
    }
    Ok(())
}

async fn faces(store: &dyn GovernanceStore, brief: bool) -> Result<(), Box<dyn Error>> {
    let now = Utc::now();
    let faces: Vec<Face> = store
        .face_nodes()
        .await?
        .iter()
        .filter_map(Face::from_task)
        .collect();
    let census = cog_core::census(&faces, now);
    if brief {
        // A named vacancy and an unowned face both print `-` in the owner
        // column. The two columns after it are what tells a reader which one
        // this is: a deadline and the unit responsible for filling it, or two
        // dashes meaning nobody has said anybody will.
        for face in &faces {
            println!(
                "{}\t{}\t{}\t{}\t{}",
                face.face_id,
                face.spec.kind.as_str(),
                face.owner_unit.as_deref().unwrap_or("-"),
                face.spec
                    .vacancy_until
                    .map(|t| t.to_rfc3339())
                    .unwrap_or_else(|| "-".into()),
                face.spec.vacancy_assigner.as_deref().unwrap_or("-"),
            );
        }
    } else {
        println!("face\tkind\towner\tdeputy\twitness\tstaffed\trevision");
        for face in &faces {
            println!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                face.face_id,
                face.spec.kind.as_str(),
                face.owner_unit.as_deref().unwrap_or("-"),
                face.spec.deputy_unit.as_deref().unwrap_or("-"),
                face.spec.witness_unit.as_deref().unwrap_or("-"),
                if face.is_staffed() { "yes" } else { "no" },
                face.revision()
            );
        }
    }
    println!(
        "# generated_at={} faces={} cross={} unstaffed={} expired={}",
        now.to_rfc3339(),
        census.faces,
        census.cross,
        census.unstaffed,
        census.expired
    );
    Ok(())
}

/// Open the heartbeat store, or say why there is none.
///
/// No registry is not fatal: the rules then read every staffed face as unread,
/// which is the honest answer to "nobody can see the owner". Printing green
/// instead would make an unreachable registry look like a healthy fleet.
/// The registry read as a liveness question rather than a roster lookup.
///
/// The store's TTL codes are translated here, once: negative means the key is
/// not there, and a key that is there means the unit is renewing it.
struct RedisPresenceProbe(Arc<RedisAgentRegistry>);

#[async_trait::async_trait]
impl crate::governance_acts::PresenceProbe for RedisPresenceProbe {
    async fn presence_ttl_secs(&self, unit: &str) -> Result<Option<u64>, String> {
        match self.0.ttl_secs(unit).await {
            Ok(-2) => Ok(None),
            Ok(-1) => Ok(Some(u64::MAX)),
            Ok(ttl) if ttl >= 0 => Ok(Some(ttl as u64)),
            Ok(other) => Err(format!(
                "the heartbeat store answered ttl {other} for {unit}, which is neither a \
                 live nor a missing key"
            )),
            Err(e) => Err(e.to_string()),
        }
    }
}

async fn agent_registry(url: Option<&str>) -> (Option<Arc<RedisAgentRegistry>>, Option<String>) {
    let Some(url) = url else {
        return (
            None,
            Some("no heartbeat store is configured; owners read unread".into()),
        );
    };
    match RedisAgentRegistry::from_url(url).await {
        Ok(registry) => match registry.ping().await {
            Ok(()) => (Some(Arc::new(registry)), None),
            Err(e) => (
                None,
                Some(format!(
                    "the heartbeat store could not be opened; owners read unread: {e}"
                )),
            ),
        },
        Err(e) => (
            None,
            Some(format!(
                "the heartbeat store could not be opened; owners read unread: {e}"
            )),
        ),
    }
}

/// The host-reading roster, exactly the four columns the aggregator parses.
///
/// Printed from the graph on every call rather than cached anywhere: the whole
/// point of the move is that there is one account, and a cache would be a second
/// one. The aggregation is what repeats every minute, not this query.
async fn readings_roster(store: &dyn GovernanceStore) -> Result<(), Box<dyn Error>> {
    print!("{}", crate::governance_readings::roster(store).await?);
    Ok(())
}

/// A roster import's input. `-` reads stdin: the roster has to get into the graph
/// from a host that holds no database credentials, so the route is
/// `kubectl exec -i ... import-<roster> --from -`: piped in, nothing staged on
/// the pod's disk and nothing left there.
fn read_roster_input(from: &Path) -> Result<String, Box<dyn Error>> {
    if from == Path::new("-") {
        let mut text = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
            .map_err(|why| format!("cannot read stdin: {why}"))?;
        Ok(text)
    } else {
        std::fs::read_to_string(from)
            .map_err(|why| format!("cannot read {}: {why}", from.display()).into())
    }
}

async fn import_readings(store: &dyn GovernanceStore, from: &Path) -> Result<(), Box<dyn Error>> {
    let text = read_roster_input(from)?;
    let summary = crate::governance_readings::import_from_text(store, &text).await?;
    println!("{}", summary.line());
    Ok(())
}

/// The driver roster, exactly the five columns the self-sufficiency gate parses.
///
/// Printed from the graph on every call: the gate has to judge the same rows the
/// platform holds, and a cached copy on the host would be a second account of
/// which units drive what — the thing the declaration file already was.
async fn drivers_roster(store: &dyn GovernanceStore) -> Result<(), Box<dyn Error>> {
    print!("{}", crate::governance_drivers::roster(store).await?);
    Ok(())
}

async fn import_drivers(
    store: &dyn GovernanceStore,
    from: &Path,
    upsert: bool,
) -> Result<(), Box<dyn Error>> {
    let text = read_roster_input(from)?;
    let summary = if upsert {
        crate::governance_drivers::upsert_from_text(store, &text).await?
    } else {
        crate::governance_drivers::import_from_text(store, &text).await?
    };
    println!("{}", summary.line());
    Ok(())
}

/// The closed set, exactly the two columns the self-sufficiency gate parses.
async fn fronts_roster(store: &dyn GovernanceStore) -> Result<(), Box<dyn Error>> {
    print!("{}", crate::governance_fronts::fronts(store).await?);
    Ok(())
}

async fn import_fronts(
    store: &dyn GovernanceStore,
    from: &Path,
    upsert: bool,
) -> Result<(), Box<dyn Error>> {
    let text = read_roster_input(from)?;
    let summary = if upsert {
        crate::governance_fronts::upsert_from_text(store, &text).await?
    } else {
        crate::governance_fronts::import_from_text(store, &text).await?
    };
    println!("{}", summary.line());
    Ok(())
}

/// The kind a `--kind` named, checked against the closed set here rather than
/// inside the import: an unknown kind would otherwise write a node nobody
/// reads, which looks exactly like a table with no rows.
fn known_kind(kind: Option<String>) -> Result<String, String> {
    let name = kind.ok_or("--kind <name> is required")?;
    if crate::governance_declarations::kind_by_name(&name).is_none() {
        return Err(format!(
            "`{name}` is not one of {}",
            crate::governance_declarations::kind_names()
        ));
    }
    Ok(name)
}

fn declaration_kind(name: &str) -> &'static crate::governance_declarations::Kind {
    crate::governance_declarations::kind_by_name(name)
        .expect("parse_args only accepts declared kinds")
}

/// One declaration table, printed from the graph on every call: a consumer that
/// judged a cached copy would be judging rows somebody already withdrew.
async fn declarations_table(store: &dyn GovernanceStore, kind: &str) -> Result<(), Box<dyn Error>> {
    print!(
        "{}",
        crate::governance_declarations::table(store, declaration_kind(kind)).await?
    );
    Ok(())
}

async fn import_declarations(
    store: &dyn GovernanceStore,
    from: &Path,
    kind: &str,
    upsert: bool,
) -> Result<(), Box<dyn Error>> {
    let text = read_roster_input(from)?;
    let kind = declaration_kind(kind);
    let summary = if upsert {
        crate::governance_declarations::upsert_from_text(store, kind, &text).await?
    } else {
        crate::governance_declarations::import_from_text(store, kind, &text).await?
    };
    println!("{}", summary.line());
    Ok(())
}

/// Every exemption in force, printed from the graph on every call: a consumer
/// that judged a cached copy would be judging exemptions somebody already
/// withdrew.
async fn exemptions_roster(store: &dyn GovernanceStore) -> Result<(), Box<dyn Error>> {
    print!("{}", crate::governance_exemptions::exemptions(store).await?);
    Ok(())
}

async fn import_exemptions(
    store: &dyn GovernanceStore,
    from: &Path,
    upsert: bool,
) -> Result<(), Box<dyn Error>> {
    let text = read_roster_input(from)?;
    let summary = if upsert {
        crate::governance_exemptions::upsert_from_text(store, &text).await?
    } else {
        crate::governance_exemptions::import_from_text(store, &text).await?
    };
    println!("{}", summary.line());
    Ok(())
}

async fn readings(
    store: &dyn GovernanceStore,
    redis_url: Option<&str>,
) -> Result<Vec<cog_core::FaceDriftReading>, Box<dyn Error>> {
    let (registry, note) = agent_registry(redis_url).await;
    if let Some(note) = note {
        eprintln!("cogneva governance: {note}");
    }
    let agents = registry
        .as_ref()
        .map(|r| r.as_ref() as &dyn cog_core::AgentRegistry);
    Ok(cog_core::read_drift(store, agents, Utc::now()).await?)
}

async fn drift(
    store: &dyn GovernanceStore,
    redis_url: Option<&str>,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let readings = readings(store, redis_url).await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&readings)?);
        return Ok(());
    }
    println!("face\tstate\tred\tyellow\tdetail");
    for reading in &readings {
        println!(
            "{}\t{}\t{}\t{}\t{}",
            reading.face_id,
            reading.state.as_str(),
            join_or_dash(&reading.red_rules),
            join_or_dash(&reading.yellow_rules),
            reading.detail.as_deref().unwrap_or("-"),
        );
    }
    Ok(())
}

/// 三本账的一拍进度。
///
/// 任务行取这个工作区的那一片，面节点由 `collect` 从治理工作区补上并去重：一个
/// 进程只读得到自己工作区的行，而「进度」问的是整个平台。
#[allow(clippy::too_many_arguments)]
async fn progress(
    store: &dyn GovernanceStore,
    backend: &dyn StateBackend,
    change: &dyn cog_core::ChangeLedgerStore,
    principle: &dyn cog_core::PrincipleLedgerStore,
    registry: Option<&dyn cog_core::AgentRegistry>,
    workspace: &str,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let tasks = backend.dag_get_all_tasks(workspace).await?;
    let read = cog_gateway::progress::collect(
        tasks,
        cog_gateway::progress::Sources {
            governance: Some(store),
            change_ledger: Some(change),
            principle_ledger: Some(principle),
            registry,
        },
    )
    .await?;
    if json {
        println!("{}", serde_json::to_string_pretty(&read)?);
        return Ok(());
    }

    let tasks = &read.tasks;
    println!(
        "tasks\trows={} open={} unowned_open={} unowned_goals={} returned_to_line={}",
        tasks.rows, tasks.open, tasks.unowned_open, tasks.unowned_goals, tasks.returned_to_line
    );
    println!("\tstate\trows");
    for cell in &tasks.by_state {
        println!("\t{}\t{}", cell.state, cell.rows);
    }
    println!("unit\tpresence\topen\tcompleted\tfailed\tcancelled\toldest_open");
    for owner in &tasks.owners {
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}",
            owner.unit,
            owner.presence.as_str(),
            owner.open,
            owner.completed,
            owner.failed,
            owner.cancelled,
            owner
                .oldest_open_at
                .map(|at| at.format(cog_core::DAY_KEY_FORMAT).to_string())
                .unwrap_or_else(|| "-".into()),
        );
    }
    match &read.changes {
        Some(changes) => {
            println!(
                "changes\trows={} outstanding={} settled={}",
                changes.rows, changes.outstanding, changes.settled
            );
        }
        // 一把零会被读成「没有欠账」，而那与「这一本没接上」是两件事。
        None => println!("changes\tunavailable"),
    }
    match &read.principles {
        Some(principles) => println!(
            "principles\trows={} enforced={} unenforced={} unmeasured={} retired={}",
            principles.rows,
            principles.enforced,
            principles.unenforced,
            principles.unmeasured,
            principles.retired,
        ),
        None => println!("principles\tunavailable"),
    }
    Ok(())
}

fn join_or_dash(items: &[String]) -> String {
    if items.is_empty() {
        "-".into()
    } else {
        items.join(",")
    }
}

/// The roster, one line per face, in the column order `import-faces` reads.
///
/// The projection is written under the name the import reads, so it has to be
/// the same schema: a projection that carried fewer columns would be a second
/// format behind one file name, unreadable by the reader it is named after, and
/// every field it dropped would live only in whichever hand-kept copy happened
/// to have it. Those are the fields a reader needs most -- the reading a face is
/// judged by, where its work enters the change path, the share of a person's
/// time it takes -- so losing them here is losing the whole point of projecting.
///
/// A vacancy is a claim with three parts: by when, who fills it, and the task
/// expected to close it. Only the deadline would let a reader mistake a bare
/// date for a declared vacancy, which is the difference between a staffed face
/// and `no_owner`.
fn render_roster(faces: &[Face]) -> String {
    let mut out = format!("# {}\n", ROSTER_COLUMNS.join("\t"));
    for face in faces {
        let or_dash = |v: Option<&str>| v.unwrap_or("-").to_string();
        let fields = [
            face.face_id.clone(),
            face.spec.kind.as_str().to_string(),
            or_dash(face.owner_unit.as_deref()),
            or_dash(face.spec.deputy_unit.as_deref()),
            or_dash(face.spec.witness_unit.as_deref()),
            or_dash(face.spec.time_share.as_deref()),
            or_dash(face.spec.vacancy_until.map(|t| t.to_rfc3339()).as_deref()),
            or_dash(face.spec.vacancy_assigner.as_deref()),
            or_dash(face.spec.gap_task_id.as_deref()),
            or_dash(face.spec.first_reading.as_deref()),
            or_dash(face.spec.entry_path.as_deref()),
            face.updated_at.to_rfc3339(),
            or_dash(face.spec.source_fronts.as_deref()),
        ];
        // The row and the header come from the same list, so a field added to
        // one side fails here instead of writing a file the import rejects
        // line by line.
        assert_eq!(
            fields.len(),
            ROSTER_COLUMNS.len(),
            "a roster row and its header must carry the same fields"
        );
        out.push_str(&fields.join("\t"));
        out.push('\n');
    }
    out
}

/// The projection a freshness gate reads.
///
/// Two header lines carry when the file was taken and which revision of the
/// graph it saw. A file without them cannot be told apart from a stale one, so
/// the gate reads their absence as unread rather than as old-but-fine.
async fn project(
    store: &dyn GovernanceStore,
    redis_url: Option<&str>,
    out: &Path,
) -> Result<(), Box<dyn Error>> {
    std::fs::create_dir_all(out)?;
    let now = Utc::now();
    let nodes = store.face_nodes().await?;
    let faces: Vec<Face> = nodes.iter().filter_map(Face::from_task).collect();
    let revision = faces.iter().map(Face::revision).max().unwrap_or(0);
    let stamp = format!(
        "# generated_at: {}\n# source_revision: {}\n",
        now.to_rfc3339(),
        revision
    );

    // The owner column is the measurement's answer, not the row's declaration.
    // A projection that copies the declaration is a copy of what somebody
    // typed, and it keeps saying so after that person is gone; the reading is
    // the closed loop's own answer -- whoever holds the face's open work, as
    // long as the heartbeat registry has them. The declaration stays where it
    // is, on the node, so a signed handover still has something to move.
    let readings = readings(store, redis_url).await?;
    let measured: std::collections::BTreeMap<&str, Option<&str>> = readings
        .iter()
        .map(|reading| (reading.face_id.as_str(), reading.owner.as_deref()))
        .collect();
    let projected: Vec<Face> = faces
        .iter()
        .map(|face| {
            let mut face = face.clone();
            if let Some(owner) = measured.get(face.face_id.as_str()) {
                face.owner_unit = owner.map(str::to_string);
            }
            face
        })
        .collect();

    // An owner that neither the roster nor a signed move accounts for is the
    // one thing this file could show and would otherwise hide. The column
    // holds a bare unit name, so a reader comparing it with the roster sees a
    // difference with no reason beside it, and the graph cannot be asked --
    // only the pair (what the file said, which handover moved it) can answer.
    // Written into the header rather than a column because it is a statement
    // about the set of rows, not about any one of them.
    let handovers: Vec<Handover> = store
        .governance_nodes(HANDOVER_TASK_TYPE)
        .await?
        .iter()
        .filter_map(Handover::from_task)
        .collect();
    let unexplained = cog_orchestrator::face_drift::owners_no_act_explains(
        &faces,
        &cog_orchestrator::face_drift::RecordedMove::from_handovers(&handovers),
    );

    let mut faces_tsv = String::from(&stamp);
    faces_tsv.push_str(&unexplained_owner_lines(&unexplained));
    faces_tsv.push_str(&render_roster(&projected));

    let mut drift_tsv = String::from(&stamp);
    drift_tsv.push_str("face\tstate\tred\tyellow\tdetail\n");
    for reading in &readings {
        drift_tsv.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            reading.face_id,
            reading.state.as_str(),
            join_or_dash(&reading.red_rules),
            join_or_dash(&reading.yellow_rules),
            reading.detail.as_deref().unwrap_or("-"),
        ));
    }

    // Decisions are rows like the faces, so the same projection carries them:
    // a reader can see which questions the ledger holds, how each was settled,
    // and -- for a backfilled one -- that its rules were not predeclared.
    let decisions: Vec<cog_core::Decision> = store
        .governance_nodes(cog_core::DECISION_TASK_TYPE)
        .await?
        .iter()
        .filter_map(cog_core::Decision::from_task)
        .collect();
    let mut decisions_tsv = String::from(&stamp);
    decisions_tsv.push_str(
        "decision\tkind\tmode\tstate\tsubject\tresult\tresult_reason\tdeadline\tprovenance\tpredeclared\n",
    );
    for decision in &decisions {
        let spec = &decision.spec;
        decisions_tsv.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            decision.id,
            spec.kind,
            spec.mode.as_str(),
            spec.state.as_str(),
            spec.subject.replace('\t', " "),
            spec.result_option.as_deref().unwrap_or("-"),
            spec.result_reason
                .as_deref()
                .map(|reason| reason.replace('\t', " "))
                .unwrap_or_else(|| "-".into()),
            spec.deadline
                .map(|t| t.to_rfc3339())
                .unwrap_or_else(|| "-".into()),
            spec.provenance.as_deref().unwrap_or("-"),
            spec.predeclared,
        ));
    }

    // The open work bound to a face. This is what makes "the owner is on it"
    // checkable from the host without asking the database twice.
    let open_tasks = store.open_face_bound_tasks().await?;
    let mut tasks_tsv = String::from(&stamp);
    tasks_tsv.push_str("task\tface\towner\tstatus\tworkspace\n");
    for task in &open_tasks {
        tasks_tsv.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            task.id,
            task.face_id.as_deref().unwrap_or("-"),
            task.owner_unit.as_deref().unwrap_or("-"),
            task.status.as_str(),
            task.workspace_id.as_deref().unwrap_or("-"),
        ));
    }

    // The declaration tables are contracts the host readings judge against: a
    // criteria row says how a face's owed reading fails, a principle-face row
    // says which face a theme belongs to. They are declarations, not
    // measurements, so this projection is their only copy on a host that has no
    // repository to read them from.
    // A kind the graph does not state writes no file at all: a header over no
    // rows would read as "the table is empty" to a reader, which is a different
    // answer from "this platform never received the table".
    let mut declaration_rows = 0usize;
    let mut declaration_files: Vec<(String, String)> = Vec::new();
    for kind in crate::governance_declarations::KINDS {
        let Some(table) = crate::governance_declarations::declared_table(store, kind).await? else {
            continue;
        };
        declaration_rows += table.lines().count();
        declaration_files.push((format!("{}.tsv", kind.name), format!("{stamp}{table}")));
    }

    std::fs::write(out.join("faces.tsv"), faces_tsv)?;
    std::fs::write(out.join("drift.tsv"), drift_tsv)?;
    std::fs::write(out.join("decisions.tsv"), decisions_tsv)?;
    std::fs::write(out.join("tasks.tsv"), tasks_tsv)?;
    for (name, body) in &declaration_files {
        std::fs::write(out.join(name), body)?;
    }
    println!(
        "wrote faces.tsv, drift.tsv, decisions.tsv, tasks.tsv and {} declaration \
         tables at {} (faces={}, decisions={}, open_tasks={}, declaration_rows={}, \
         source_revision={}, owners_no_act_explains={})",
        declaration_files.len(),
        now.to_rfc3339(),
        faces.len(),
        decisions.len(),
        open_tasks.len(),
        declaration_rows,
        revision,
        unexplained.len()
    );
    Ok(())
}

/// The header lines naming faces whose owner nothing on record explains.
///
/// Tab-separated because a face id is not: the registry has ids with spaces in
/// them (`token 管理`) and ids with slashes (`CI/构建/部署`), and a roster value
/// carries a slash of its own (`operator/8b2`). A line split on whitespace
/// would turn `token 管理` into a face called `token` plus a stray word, and
/// the slash would make two different fields read as the same shape -- both
/// silently, since the reader that guessed wrong still gets a plausible
/// answer. Tab is what this file already uses between columns, and no id
/// contains one.
fn unexplained_owner_lines(rows: &[UnexplainedOwner]) -> String {
    if rows.is_empty() {
        return "# owners_no_act_explains: 0\n".to_string();
    }
    // The field order is written next to the count rather than in a separate
    // column header: the two lines are read together or not at all.
    let mut out = format!(
        "# owners_no_act_explains: {} (face<TAB>owner<TAB>roster_said)\n",
        rows.len()
    );
    for row in rows {
        out.push_str(&format!(
            "# unexplained_owner: {}\t{}\t{}\n",
            row.face_id,
            row.owner_unit,
            row.roster_said.as_deref().unwrap_or("-"),
        ));
    }
    out
}

/// One parsed roster row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterRow {
    pub face: Face,
}

/// The first underscore-separated word of a `first_reading` cell decides
/// whether the cell is a state list at all. Only then is the whole cell read
/// as states: ordinary reading names (`tasks_rows_read`,
/// `principle_ledger_enforced`) pass through untouched. This is the same
/// boundary the commit-time vocabulary gate used while the roster was a file;
/// the rule moves to the declaration point because the file is going away.
///
/// `never_measured` is the one word that is not a contract state:
/// `Verdict::Unsettled` writes no state, so a row judged unsettled is read as
/// never measured. It is a reading name, not a promise the platform produces.
fn a_state_list_names_only_producible_states(cell: &str) -> Result<(), String> {
    let states: Vec<&str> = PrincipleState::ALL.iter().map(|s| s.as_str()).collect();
    let head = cell.split('_').next().unwrap_or("");
    if !states.contains(&head) {
        return Ok(());
    }
    let mut vocabulary: Vec<&str> = states;
    vocabulary.push("never_measured");
    // Longest first: `enforced` and `unenforced` share a suffix, and a short
    // match taken at the wrong offset would leave a piece of a real word
    // behind and report it as an unknown state.
    vocabulary.sort_by_key(|w| std::cmp::Reverse(w.len()));
    let mut rest = cell;
    while !rest.is_empty() {
        let Some(word) = vocabulary.iter().copied().find(|w| rest.starts_with(*w)) else {
            return Err(rest.split('_').next().unwrap_or(rest).to_string());
        };
        rest = &rest[word.len()..];
        if rest.is_empty() {
            break;
        }
        match rest.strip_prefix('_') {
            Some(tail) => rest = tail,
            None => return Err(rest.split('_').next().unwrap_or(rest).to_string()),
        }
    }
    Ok(())
}

/// Parse the roster file.
///
/// Comment and blank lines are skipped. A row with the wrong width is an error
/// rather than a row with the missing fields left empty: an empty owner is a
/// declared vacancy in this format, so a short row would turn a typo into a
/// face nobody owns.
pub fn parse_roster(text: &str) -> Result<Vec<RosterRow>, String> {
    let mut rows = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        if columns.len() != ROSTER_COLUMNS.len() {
            return Err(format!(
                "line {}: expected {} columns, found {}",
                index + 1,
                ROSTER_COLUMNS.len(),
                columns.len()
            ));
        }
        let field = |i: usize| -> Option<String> {
            let value = columns[i].trim();
            (!value.is_empty() && value != "-").then(|| value.to_string())
        };
        let kind = FaceKind::parse(columns[1].trim())
            .ok_or_else(|| format!("line {}: unknown kind {}", index + 1, columns[1]))?;
        let vacancy_until = match field(6) {
            Some(raw) => Some(
                DateTime::parse_from_rfc3339(&raw)
                    .map_err(|e| format!("line {}: vacancy_until: {e}", index + 1))?
                    .with_timezone(&Utc),
            ),
            None => None,
        };
        let face_id = columns[0].trim().to_string();
        if face_id.is_empty() {
            return Err(format!("line {}: no face name", index + 1));
        }
        let first_reading = field(9);
        // A `first_reading` that names a state list has to name states the
        // contract really publishes. A reader waiting for a state like
        // `unsettled` waits forever -- `Verdict::Unsettled` writes no state at
        // all -- and that failure is invisible until somebody reads the row.
        // Refusing it here answers at declaration time, before the graph
        // carries a promise nothing can keep.
        if let Some(cell) = &first_reading {
            if let Err(unknown) = a_state_list_names_only_producible_states(cell) {
                return Err(format!(
                    "line {}: first_reading {cell:?} names {unknown:?}, which the principle contract cannot produce",
                    index + 1
                ));
            }
        }
        rows.push(RosterRow {
            face: Face {
                spec: FaceSpec {
                    display_name: face_id.clone(),
                    kind,
                    deputy_unit: field(3),
                    witness_unit: field(4),
                    time_share: field(5),
                    vacancy_until,
                    vacancy_assigner: field(7),
                    gap_task_id: field(8),
                    first_reading,
                    entry_path: field(10),
                    legacy_front_id: None,
                    source_fronts: field(12),
                    revision: 1,
                },
                owner_unit: field(2),
                // A roster describes proposed ownership; the signed handover
                // that would justify a move is a separate row.
                bound_by_handover_id: None,
                face_id,
                // The file's own timestamp says when its content was written;
                // the node's is set by the graph when it is written.
                updated_at: Utc::now(),
            },
        });
    }
    Ok(rows)
}

/// Give staffed faces one standing work row each.
///
/// A face reading can only tell "idle" from "never handed any work" if there is
/// a row to look at, and the owner's queue can only answer what it should do
/// next if the duty is a task like every other duty. The row is executable and
/// owned, so the shared ready queue leaves it alone and only the named unit can
/// claim it; it is one row per face rather than one per day, because a face's
/// duty does not expire at midnight.
///
/// The id is derived from the face, so running this twice keeps the open row
/// instead of blaming somebody for not having started the second copy.
///
/// A face whose owner the heartbeat registry does not know gets no row. The row
/// would be released on the next drift pass, because an owner that is not there
/// cannot hold work, so writing it buys one rewrite and one release -- and if
/// the shared queue claims it in between, the row comes out running with nobody
/// named, which the verdict reads as `drifted_binding`: red, a louder fault than
/// the yellow the row was written to clear. An absent owner is counted by name
/// instead, and the reading says the same thing once the cause is decided by
/// repair order rather than by which condition is cheapest to test.
async fn assign(
    store: &dyn GovernanceStore,
    pool: &sqlx::PgPool,
    workspace: &str,
    only: Option<&str>,
    presence: Option<&dyn crate::governance_acts::PresenceProbe>,
) -> Result<(), Box<dyn Error>> {
    if workspace.trim().is_empty() {
        return Err("no workspace to assign work in: pass --workspace or set \
                    dag_executor.workspace_id"
            .into());
    }
    // The governance workspace holds the face nodes themselves, so the drift
    // reading deliberately skips it; work written there is invisible to the
    // very reading it was meant to satisfy, and the pass would still report
    // every face as assigned.
    if workspace == cog_core::GOVERNANCE_WORKSPACE {
        return Err(format!(
            "{workspace} holds the face nodes and is excluded from the drift reading: \
             assign the work into the workspace the faces are measured in"
        )
        .into());
    }
    let backend = PostgresStateBackend::new(pool.clone());
    let all: Vec<Face> = store
        .face_nodes()
        .await?
        .iter()
        .filter_map(Face::from_task)
        .collect();
    let selected: Vec<Face> = match only {
        Some(id) => all.into_iter().filter(|face| face.face_id == id).collect(),
        None => all,
    };
    if selected.is_empty() {
        return Err(match only {
            Some(id) => format!("face {id} is not in the graph; import the roster first"),
            None => "the graph holds no faces; import the roster first".to_string(),
        }
        .into());
    }
    let mut assigned = 0usize;
    let mut rebound = 0usize;
    let mut kept = 0usize;
    let mut repaired = 0usize;
    let mut released = 0usize;
    let mut vacant = 0usize;
    let mut absent: Vec<String> = Vec::new();
    for face in selected {
        let Some(owner) = face.owner_unit.clone() else {
            vacant += 1;
            eprintln!(
                "{}: declared vacancy; a vacancy cannot hold work until somebody owns the face",
                face.face_id
            );
            continue;
        };
        // Keep `assign` and the drift pass from undoing each other: see the
        // doc comment above. A registry that cannot be read is not evidence of
        // absence, so the row is written and the note says why.
        let mut owner_present = None;
        if let Some(probe) = presence {
            match absence_of(probe.presence_ttl_secs(&owner).await) {
                Ok(true) => {
                    absent.push(format!("{}:{}", face.face_id, owner));
                    continue;
                }
                Ok(false) => owner_present = Some(true),
                Err(e) => eprintln!(
                    "{}: the owner's presence could not be read ({e}); writing the row anyway",
                    face.face_id
                ),
            }
        }
        let id = cog_orchestrator::governance_acts::face_work_id(&face.face_id);
        if let Some(existing) = backend.dag_get_task(workspace, &id).await? {
            if !matches!(
                existing.status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
            ) {
                let running = existing.status == TaskStatus::Running;
                match standing_row_disposition(
                    existing.owner_unit.as_deref(),
                    &owner,
                    owner_present == Some(true),
                    running,
                ) {
                    StandingRow::Keep => {
                        if let Some(shaped) = kept_row_repair(&existing, running) {
                            backend.dag_set_task(workspace, &id, &shaped).await?;
                            repaired += 1;
                            continue;
                        }
                        kept += 1;
                        continue;
                    }
                    StandingRow::LeaveReleased => {
                        released += 1;
                        continue;
                    }
                    // The face's owner moved after this row was written, and
                    // a row that keeps the previous name is not "kept work":
                    // the drift reading takes the row as the evidence of who
                    // is doing the face, so it goes on reporting the face as
                    // bound to nobody while a row for it sits in the queue.
                    StandingRow::Rebind => {
                        let moved = rebind_standing_row(existing, &face.face_id, &owner, workspace);
                        backend.dag_set_task(workspace, &id, &moved).await?;
                        rebound += 1;
                        continue;
                    }
                }
            }
        }
        let task = cog_orchestrator::governance_acts::standing_row(&face, workspace);
        backend.dag_set_task(workspace, &id, &task).await?;
        assigned += 1;
    }
    println!(
        "assigned {assigned}, rebound {rebound}, repaired {repaired}, kept {kept}, \
         released {released}, vacant {vacant}, absent {} (workspace {workspace})",
        absent.len()
    );
    // Named, not just counted: the repair is somebody bringing that unit back
    // or a signed handover moving the face, and neither can start from a number.
    for entry in &absent {
        eprintln!("{entry}: the owner has no heartbeat key; no standing row written");
    }
    Ok(())
}

/// What a presence answer means for writing a standing row.
///
/// Only a positive "there is no such key" refuses the row. A store that could
/// not be read says nothing about who is there, and reading it as an absence
/// would stop staffing every face the first time Redis blinked -- a repair that
/// takes hold of the whole graph on the strength of one failed GET.
fn absence_of(answer: Result<Option<u64>, String>) -> Result<bool, String> {
    match answer {
        Ok(Some(_left)) => Ok(false),
        Ok(None) => Ok(true),
        Err(e) => Err(e),
    }
}

/// What `assign` does with an open standing work row it already found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StandingRow {
    /// The row already names the face's owner.
    Keep,
    /// The row names some other unit: the face changed hands after the row was
    /// written, and the row is the evidence the drift reading takes of who is
    /// doing the face.
    Rebind,
    /// The row names nobody, which is the state the drift pass leaves behind
    /// when the unit it named stopped answering to the registry. Clearing the
    /// owner is the only move that puts the work back in front of every
    /// executor -- the shared queue hands out unowned work only -- so while
    /// that name is still absent, giving the row an owner again takes it off
    /// the queue and hands it to nobody. `assign` and the drift pass would then
    /// undo each other for as long as both ran, while the face read as staffed
    /// the whole time.
    LeaveReleased,
}

/// Which of the three dispositions an open standing row gets.
///
/// A row with no owner is left released only while its unit is still gone.
/// Once the unit answers to the registry again the reason `LeaveReleased`
/// exists is gone: the row can be held, the face can read as staffed, and the
/// duty goes back to the unit whose name is on the face. Without that, the
/// release is one-way -- a face whose owner blinked once would read
/// `no_bound_task` for the rest of its life, and no later `assign` could ever
/// put work back in front of it.
///
/// A running row is never rebound. It belongs to whoever holds its lease; the
/// release path only moves unstarted rows, and re-owning a run in flight would
/// name a unit that is not the one executing it.
fn standing_row_disposition(
    existing_owner: Option<&str>,
    face_owner: &str,
    face_owner_present: bool,
    running: bool,
) -> StandingRow {
    match existing_owner {
        Some(owner) if owner == face_owner => StandingRow::Keep,
        Some(_) => StandingRow::Rebind,
        None if face_owner_present && !running => StandingRow::Rebind,
        None => StandingRow::LeaveReleased,
    }
}

/// Point an open standing row at the face's current owner.
///
/// The owner is written three times into one row: the struct field, the
/// payload's `owner_unit`, and the executor's `input.owner_unit`. The reading
/// takes the row's own binding, and the executor hands the goal in `input` to
/// whoever claims it, so a row whose copies disagree either reads as somebody
/// else's work or tells the claimer about a unit that no longer owns the face.
fn rebind_standing_row(mut row: Task, face_id: &str, owner: &str, workspace: &str) -> Task {
    row.face_id = Some(face_id.to_string());
    row.owner_unit = Some(owner.to_string());
    row.workspace_id = Some(workspace.to_string());
    // A row written before the standing shape was settled can be in either
    // broken form -- executable and untyped, or typed and non-executable -- and
    // re-binding is the pass that already has the row in hand, so it is also
    // the pass that puts the shape right.
    cog_orchestrator::governance_acts::ensure_duty_shape(&mut row);
    match row.input.as_object_mut() {
        Some(input) => {
            input.insert("face".into(), face_id.into());
            input.insert("owner_unit".into(), owner.into());
        }
        None => {
            row.input = serde_json::json!({"face": face_id, "owner_unit": owner});
        }
    }
    row
}

/// The shaped copy of a row the pass decided to keep, when keeping it would
/// leave something wrong in the graph.
///
/// Bound to the right unit is not the same as shaped right. A row written
/// before the standing shape was settled sits there with no parent and no
/// acceptance criterion, and every project view -- the tree, the rollup,
/// earned value -- reads exactly those two fields. `Keep` used to mean
/// "nothing to write", so such a row stayed flat for as long as its owner did
/// not change, and the face read as an empty project the whole time.
///
/// `None` means there is nothing to write, which is the ordinary answer: the
/// shape is applied to a copy and only a row that actually moved is handed
/// back, so a whole row still costs no write. A running row is left alone --
/// its progress lives in the same record -- and a completed one is re-created
/// from the settled shape by the pass's insert branch anyway.
fn kept_row_repair(existing: &Task, running: bool) -> Option<Task> {
    if running {
        return None;
    }
    let mut shaped = existing.clone();
    cog_orchestrator::governance_acts::ensure_duty_shape(&mut shaped);
    (shaped != *existing).then_some(shaped)
}

/// Put the standing rows already in the graph into the settled shape.
///
/// The pass that writes these rows is `assign`, and nothing calls it on a
/// cadence -- its only caller is the command line -- so a row keeps whatever
/// shape it happened to be written in until somebody remembers to run that one
/// command. Every project view reads that shape: the tree takes
/// `parent_task_id`, and both earned value and the plan-baseline refusal take
/// `acceptance`. An unsettled row therefore reads as a project with no children
/// and a work package whose "done" has no criterion, and no reading says the
/// difference is a missing write rather than a face with no work in it.
///
/// The roster import already runs on a cadence and already holds every face, so
/// it is the pass that puts those rows right. The ordinary path writes nothing:
/// a row that is already whole compares equal to its shaped copy. A running row
/// is left alone, and a finished one is re-created from the settled shape by
/// `assign` whenever that next runs.
///
/// An empty workspace means this deployment has no DAG workspace configured, so
/// there is nowhere these rows could be; that is said out loud rather than
/// counted as "no row needed repair", because the two call for opposite fixes.
///
/// The face node itself is published here too, under its own id. The roster
/// keeps that node in its own workspace, while the duties that answer to it are
/// written into the executing one -- so the parent pointer those duties carry
/// names a row no reader of their workspace can find. Every reader is scoped to
/// one workspace (`dag_get_all_tasks(workspace)`, and the project views filter
/// what that returns), so a parent in the other one is dangling by construction:
/// the tree reports each duty as orphaned, `replan` refuses a group with no root,
/// and the fix that put the pointer there reads as never having landed. Publishing
/// the root beside its children is what makes the pointer resolvable; the roster
/// copy stays the record of who owns the face.
fn face_root_repair(face: &Face, workspace: &str, existing: Option<&Task>) -> Option<Task> {
    if let Some(row) = existing {
        if row.status == TaskStatus::Running
            || matches!(
                row.status,
                TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
            )
        {
            return None;
        }
    }
    let mut shaped = face.to_task(existing.cloned());
    shaped.workspace_id = Some(workspace.to_string());
    match existing {
        Some(row) if row == &shaped => None,
        _ => Some(shaped),
    }
}

/// What one settle pass wrote, cell by cell: the roots published beside their
/// duties, and the duty rows put back into their shape.
pub struct SettledRows {
    pub roots: usize,
    pub duties: usize,
}

async fn settle_standing_rows(
    store: &dyn GovernanceStore,
    pool: &sqlx::PgPool,
    workspace: &str,
) -> Result<SettledRows, Box<dyn Error>> {
    if workspace.trim().is_empty() {
        eprintln!(
            "cogneva governance: no dag_executor.workspace_id is configured, so no standing row \
             was settled; the faces read as projects with no children until one is set"
        );
        return Ok(SettledRows {
            roots: 0,
            duties: 0,
        });
    }
    let backend = PostgresStateBackend::new(pool.clone());
    let faces: Vec<Face> = store
        .face_nodes()
        .await?
        .iter()
        .filter_map(Face::from_task)
        .collect();
    let mut roots = 0usize;
    let mut repaired = 0usize;
    for face in faces {
        let root_id = face.face_id.clone();
        let existing_root = backend.dag_get_task(workspace, &root_id).await?;
        if let Some(root) = face_root_repair(&face, workspace, existing_root.as_ref()) {
            backend.dag_set_task(workspace, &root_id, &root).await?;
            roots += 1;
        }
        let id = cog_orchestrator::governance_acts::face_work_id(&face.face_id);
        let Some(existing) = backend.dag_get_task(workspace, &id).await? else {
            continue;
        };
        if matches!(
            existing.status,
            TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Cancelled
        ) {
            continue;
        }
        let running = existing.status == TaskStatus::Running;
        if let Some(shaped) = kept_row_repair(&existing, running) {
            backend.dag_set_task(workspace, &id, &shaped).await?;
            repaired += 1;
        }
    }
    Ok(SettledRows {
        roots,
        duties: repaired,
    })
}

/// What one roster import did, cell by cell.
///
/// The counts describe the pass, not the graph: `updated` says how many rows
/// the file moved, and `bindings_erased` names the faces that came out of the
/// pass with no handover where they had one going in.
pub struct ImportSummary {
    pub rows: usize,
    pub inserted: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub ownership_kept: usize,
    /// Faces bound by a handover before the pass and unbound after it.
    pub bindings_erased: Vec<String>,
}

impl ImportSummary {
    /// The one line a caller reads to learn what was written.
    pub fn line(&self) -> String {
        format!(
            "imported {} rows: inserted={} updated={} unchanged={} ownership_kept={} \
             bindings_erased={}",
            self.rows,
            self.inserted,
            self.updated,
            self.unchanged,
            self.ownership_kept,
            self.bindings_erased.len()
        )
    }
}

/// Which faces lost the handover that bound them across one pass.
///
/// A roster is rewritten by a clock, so the one fact it must never carry is an
/// erasure: a face whose binding is empty after an import reads exactly like a
/// face no handover ever reached, and nothing left on the row tells the two
/// apart afterwards. The import keeps the cell from the row it found, so this
/// count is zero; reading it every pass is what makes the next regression
/// visible at the moment it happens instead of at the next drift verdict, which
/// can only say the binding is missing now, never that it was there before.
fn faces_that_lost_their_binding(before: &[Face], after: &[Face]) -> Vec<String> {
    let was_bound: std::collections::HashMap<&str, bool> = before
        .iter()
        .map(|face| (face.face_id.as_str(), face.bound_by_handover_id.is_some()))
        .collect();
    let mut lost: Vec<String> = after
        .iter()
        .filter(|face| face.bound_by_handover_id.is_none())
        .filter(|face| {
            was_bound
                .get(face.face_id.as_str())
                .copied()
                .unwrap_or(false)
        })
        .map(|face| face.face_id.clone())
        .collect();
    lost.sort();
    lost
}

/// Put one roster's rows into the graph and report what the pass did.
///
/// Takes the text rather than a path so the same pass can be run against a
/// caller that already holds the bytes, and so a test can seed the graph
/// without a file.
pub async fn import_faces_from_roster(
    store: &dyn GovernanceStore,
    text: &str,
    keep_ownership: bool,
) -> Result<ImportSummary, Box<dyn Error>> {
    let rows = parse_roster(text)?;
    let ownership = if keep_ownership {
        cog_core::ImportOwnership::HandoverOnly
    } else {
        cog_core::ImportOwnership::FromFile
    };
    // Read before and after the writes: the erasure this counts is a transition
    // between two states of the same row, and only the pass that made it can
    // see both ends.
    let before: Vec<Face> = store
        .face_nodes()
        .await?
        .iter()
        .filter_map(Face::from_task)
        .collect();
    let mut inserted = 0;
    let mut updated = 0;
    let mut unchanged = 0;
    let mut kept = 0;
    for row in &rows {
        match cog_core::import_face_with(store, &row.face, ownership).await? {
            FaceImportOutcome::Inserted => inserted += 1,
            FaceImportOutcome::Updated => updated += 1,
            FaceImportOutcome::Unchanged => unchanged += 1,
            FaceImportOutcome::OwnershipKept { revision } => {
                kept += 1;
                println!(
                    "{}: ownership kept at revision {revision}; the file describes an older move",
                    row.face.face_id
                );
            }
        }
    }
    let after: Vec<Face> = store
        .face_nodes()
        .await?
        .iter()
        .filter_map(Face::from_task)
        .collect();
    Ok(ImportSummary {
        rows: rows.len(),
        inserted,
        updated,
        unchanged,
        ownership_kept: kept,
        bindings_erased: faces_that_lost_their_binding(&before, &after),
    })
}

async fn import_faces(
    store: &dyn GovernanceStore,
    pool: &sqlx::PgPool,
    from: &Path,
    keep_ownership: bool,
    workspace: &str,
) -> Result<(), Box<dyn Error>> {
    let text = read_roster_input(from)?;
    let summary = import_faces_from_roster(store, &text, keep_ownership).await?;
    println!("{}", summary.line());
    // Before the refusal below: an import that erased a binding still wrote the
    // rows it was asked to write, and the shape of the standing rows is a
    // separate fact from who owns the faces.
    let settled = settle_standing_rows(store, pool, workspace).await?;
    if settled.roots > 0 {
        println!(
            "published {} face root(s) beside their duties in workspace {workspace}",
            settled.roots
        );
    }
    if settled.duties > 0 {
        println!(
            "settled {} standing row(s) into the rooted shape",
            settled.duties
        );
    }
    // The line is printed before this refusal so a reader of the log sees the
    // count it is about; the exit code is what makes it a failure rather than a
    // number somebody has to notice.
    if !summary.bindings_erased.is_empty() {
        return Err(format!(
            "this pass erased the handover binding of {} face(s): {}; an import may refresh a \
             description, never take away the record of who moved the face",
            summary.bindings_erased.len(),
            summary.bindings_erased.join(", ")
        )
        .into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn each_subcommand_parses_to_its_own_action() {
        assert_eq!(
            parse_args(&args(&["faces", "--brief"])).unwrap().action,
            Action::Faces { brief: true }
        );
        assert_eq!(
            parse_args(&args(&["drift", "--json"])).unwrap().action,
            Action::Drift { json: true }
        );
        assert_eq!(
            parse_args(&args(&["project", "--out", "/tmp/g"]))
                .unwrap()
                .action,
            Action::Project {
                out: PathBuf::from("/tmp/g")
            }
        );
        assert_eq!(
            parse_args(&args(&["import-faces", "--from", "faces.tsv"]))
                .unwrap()
                .action,
            Action::ImportFaces {
                from: PathBuf::from("faces.tsv"),
                keep_ownership: false,
            }
        );
        assert_eq!(
            parse_args(&args(&[
                "import-faces",
                "--from",
                "faces.tsv",
                "--keep-ownership"
            ]))
            .unwrap()
            .action,
            Action::ImportFaces {
                from: PathBuf::from("faces.tsv"),
                keep_ownership: true,
            },
            "the continuous writer refreshes descriptions and never moves a face"
        );
        assert_eq!(
            parse_args(&args(&["fronts"])).unwrap().action,
            Action::Fronts
        );
        assert_eq!(
            parse_args(&args(&["import-fronts", "--from", "-", "--upsert"]))
                .unwrap()
                .action,
            Action::ImportFronts {
                from: PathBuf::from("-"),
                upsert: true,
            }
        );
        assert_eq!(
            parse_args(&args(&["import-fronts", "--from", "fronts.tsv"]))
                .unwrap()
                .action,
            Action::ImportFronts {
                from: PathBuf::from("fronts.tsv"),
                upsert: false,
            }
        );
        assert_eq!(
            parse_args(&args(&["exemptions"])).unwrap().action,
            Action::Exemptions
        );
        assert_eq!(
            parse_args(&args(&["import-exemptions", "--from", "-", "--upsert"]))
                .unwrap()
                .action,
            Action::ImportExemptions {
                from: PathBuf::from("-"),
                upsert: true,
            }
        );
        assert_eq!(
            parse_args(&args(&["declarations", "--kind", "principle-face-map"]))
                .unwrap()
                .action,
            Action::Declarations {
                kind: "principle-face-map".into()
            }
        );
        assert_eq!(
            parse_args(&args(&[
                "import-declarations",
                "--kind",
                "face-reading-criteria",
                "--from",
                "-",
                "--upsert"
            ]))
            .unwrap()
            .action,
            Action::ImportDeclarations {
                from: PathBuf::from("-"),
                kind: "face-reading-criteria".into(),
                upsert: true,
            }
        );
        assert_eq!(
            parse_args(&args(&["assign"])).unwrap().action,
            Action::Assign {
                face: None,
                workspace: None
            }
        );
        assert_eq!(
            parse_args(&args(&["assign", "--face", "通信", "--workspace", "ws"]))
                .unwrap()
                .action,
            Action::Assign {
                face: Some("通信".into()),
                workspace: Some("ws".into())
            }
        );
    }

    #[test]
    fn a_subcommand_missing_its_operand_is_refused_rather_than_defaulted() {
        assert!(parse_args(&args(&["project"])).is_err());
        assert!(parse_args(&args(&["import-faces"])).is_err());
        assert!(parse_args(&args(&["import-fronts"])).is_err());
        assert!(parse_args(&args(&["import-exemptions"])).is_err());
        assert!(parse_args(&args(&["declarations"])).is_err());
        assert!(parse_args(&args(&["import-declarations", "--kind", "nope"])).is_err());
        assert!(parse_args(&args(&[
            "import-declarations",
            "--kind",
            "principle-face-map"
        ]))
        .is_err());
        assert!(parse_args(&args(&["faces", "--out"])).is_err());
        assert!(parse_args(&args(&[])).is_err());
        assert!(parse_args(&args(&["no-such-face"])).is_err());
    }

    #[test]
    fn a_roster_row_becomes_a_face_with_a_declared_vacancy() {
        let text = "\
# comment
安全与凭证\tface\t\t-\t38\t-\t2026-10-20T14:16:00+08:00\toperator\tSEC-BASELINE\tcredential_surface_live\t-\t2026-10-19T14:55:00+08:00\t-
";
        let rows = parse_roster(text).unwrap();
        assert_eq!(rows.len(), 1);
        let face = &rows[0].face;
        assert_eq!(face.face_id, "安全与凭证");
        assert_eq!(face.owner_unit, None);
        assert!(face.spec.has_named_vacancy());
        assert_eq!(face.spec.gap_task_id.as_deref(), Some("SEC-BASELINE"));
        assert_eq!(face.spec.revision, 1);
    }

    /// A face's owner moves while its standing row stays open. Counting that
    /// row as "kept" leaves the face bound to the previous name, and the drift
    /// reading takes the row's binding as its evidence -- so the face keeps
    /// reporting as bound to nobody while a row for it sits in the queue.
    #[test]
    fn a_standing_row_written_before_the_owner_moved_follows_the_face() {
        let mut stale = Task::new(
            "face-work-~901a~4fe1",
            cog_core::TaskType::DagNode,
            serde_json::json!({
                "goal": "keep the face in the target state",
                "face": "通信",
                "owner_unit": "operator",
            }),
        );
        stale.face_id = Some("通信".into());
        stale.owner_unit = Some("operator".into());
        stale.workspace_id = Some("default".into());
        let status_before = stale.status;

        let moved = rebind_standing_row(stale, "通信", "f5", "default");

        assert_eq!(moved.owner_unit.as_deref(), Some("f5"));
        assert_eq!(
            moved.status, status_before,
            "rebinding changes who the row belongs to, not how far it got"
        );
        assert_eq!(
            moved.input.get("owner_unit").and_then(|v| v.as_str()),
            Some("f5"),
            "the claimer is told from input which unit owns the face: {moved:?}"
        );
        assert_eq!(
            moved.input.get("face").and_then(|v| v.as_str()),
            Some("通信"),
            "the row keeps the face it was written for: {moved:?}"
        );
        assert!(
            moved.input.get("goal").and_then(|v| v.as_str()).is_some(),
            "a rebind must not drop the goal: {moved:?}"
        );
        // The two readers of this row disagree on purpose, and a rebind that
        // satisfies only one of them takes the face's binding away: a
        // non-executable row is invisible to the drift reading's count of open
        // work (the face reads idle with a row right there), and an untyped
        // executable row is started by the dispatcher, failed for having no
        // body, and leaves the face with nothing bound to it.
        assert!(
            moved.is_executable,
            "the reading counts only executable rows, so a rebind must leave it executable: {moved:?}"
        );
        assert!(
            !cog_orchestrator::ready_queue::is_dispatchable_work(&moved),
            "a duty has no body to run, so the dispatcher must leave it alone: {moved:?}"
        );
    }

    /// A duty row whose owner never changes is the ordinary case, and `Keep`
    /// used to mean the pass wrote nothing at all -- so a row written before
    /// the shape was settled stayed flat for the rest of its life. Every
    /// project view reads `parent_task_id` and `acceptance`; a face whose row
    /// never gets them reads as a project with no children and no work
    /// package that can hold a baseline, which is exactly what A2/A3 need.
    #[test]
    fn a_kept_row_written_before_the_shape_settled_is_repaired() {
        let mut flat = old_flat_duty();
        flat.owner_unit = Some("c2".into());

        let shaped = kept_row_repair(&flat, false)
            .expect("a flat duty row cannot be kept as it stands: nothing reads it as work");

        assert_eq!(
            shaped.parent_task_id.as_deref(),
            Some("通信"),
            "the duty hangs under its face node, which is what makes the tree two levels deep: {shaped:?}"
        );
        assert_eq!(
            shaped.goal_id.as_deref(),
            Some("通信"),
            "the duty lives in the face's project, not a project of its own: {shaped:?}"
        );
        assert!(
            shaped.states_how_it_ends(),
            "a work package whose done has no criterion cannot take a plan baseline: {shaped:?}"
        );
    }

    /// The repair has to be free when there is nothing to repair, or every
    /// drift pass writes all eighteen rows and the queue churns forever.
    #[test]
    fn a_row_already_shaped_costs_no_write() {
        let mut whole = old_flat_duty();
        cog_orchestrator::governance_acts::ensure_duty_shape(&mut whole);

        assert_eq!(
            kept_row_repair(&whole, false),
            None,
            "a whole row must not be written again: {whole:?}"
        );
    }

    /// A running row carries its progress in the same record; a pass that
    /// rewrites it from a copy taken a moment earlier can lose a step.
    #[test]
    fn a_running_row_is_not_rewritten_even_when_its_shape_is_old() {
        let flat = old_flat_duty();

        assert_eq!(
            kept_row_repair(&flat, true),
            None,
            "the repair has to wait for the row to stop running: {flat:?}"
        );
    }

    /// A duty row in the form rows were written before the shape was settled:
    /// executable, typed as a plain dag node, carrying its face and owner, and
    /// with neither a parent nor an acceptance criterion.
    fn old_flat_duty() -> Task {
        let mut row = Task::new(
            "face-work-~901a~4fe1",
            cog_core::TaskType::DagNode,
            serde_json::json!({"goal": "keep the face in the target state", "face": "通信"}),
        );
        row.face_id = Some("通信".into());
        row.owner_unit = Some("c2".into());
        row.workspace_id = Some("default".into());
        row.is_executable = true;
        row
    }

    /// A face the roster holds in its own workspace has no root in the one its
    /// duties are written to. Every reader is scoped to a single workspace, so
    /// the parent pointer those duties carry resolves to nothing: the tree lists
    /// each duty as orphaned, `replan` refuses a group with no root, and the
    /// graph reads as a face with no work at all. Publishing the root beside
    /// its children is what makes the pointer resolvable.
    #[test]
    fn a_face_with_no_root_in_the_executor_workspace_gets_one() {
        let face = a_face();

        let root = face_root_repair(&face, "default", None)
            .expect("a workspace holding no root for this face has nothing to keep");

        assert_eq!(
            root.id, "通信",
            "the root answers to the face's own id: {root:?}"
        );
        assert_eq!(
            root.parent_task_id, None,
            "the root is the row with no parent, which is what `replan` looks for: {root:?}"
        );
        assert_eq!(
            root.goal_id.as_deref(),
            Some("通信"),
            "the root names the project its duties group under: {root:?}"
        );
        assert_eq!(
            root.workspace_id.as_deref(),
            Some("default"),
            "the root has to live where its children are read, not in the roster's workspace: {root:?}"
        );
        assert!(
            !root.is_executable,
            "a standing root is not work, so no queue may pick it up: {root:?}"
        );
        assert_eq!(root.status, TaskStatus::Pending);
    }

    /// The row found in the executor workspace can only be one a previous pass
    /// published. Writing it again every pass churns the graph and says a
    /// repair happened when nothing needed one.
    #[test]
    fn a_root_already_published_beside_its_duties_costs_no_write() {
        let face = a_face();
        let published = face_root_repair(&face, "default", None)
            .expect("the first pass has to publish the root");

        assert_eq!(
            face_root_repair(&face, "default", Some(&published)),
            None,
            "a root already in place must not be written again: {published:?}"
        );
    }

    /// The root is written whole, so a pass that rewrote a row the executor is
    /// already running replaces its progress with the settled shape. A finished
    /// row is left to the next `assign`, which re-creates it from that shape.
    #[test]
    fn a_root_the_executor_is_running_or_has_finished_is_left_alone() {
        let face = a_face();
        let published = face_root_repair(&face, "default", None)
            .expect("the first pass has to publish the root");

        for status in [
            TaskStatus::Running,
            TaskStatus::Completed,
            TaskStatus::Failed,
            TaskStatus::Cancelled,
        ] {
            let mut row = published.clone();
            row.status = status;
            assert_eq!(
                face_root_repair(&face, "default", Some(&row)),
                None,
                "a {status:?} row carries state the settled shape does not: {row:?}"
            );
        }
    }

    /// One staffed face as the roster import leaves it: owned, described, and
    /// bound to no handover.
    fn a_face() -> Face {
        Face {
            face_id: "通信".into(),
            owner_unit: Some("c2".into()),
            bound_by_handover_id: None,
            spec: FaceSpec::first("通信", FaceKind::Face),
            updated_at: Utc::now(),
        }
    }

    /// A row the drift pass released must not be handed back to the absent
    /// name by the next `assign` -- and must be handed back once that name
    /// answers again.
    ///
    /// The two passes have opposite jobs on the same row: the drift pass
    /// clears the owner when the unit it names stops answering, `assign`
    /// makes the row name the face's owner again. Run together on a face
    /// whose owner is gone, they undo each other -- the row never becomes
    /// runnable, and because it is owned again the face stops reading as
    /// drifted. Measured on the live cluster: eighteen face rows stayed
    /// unstarted for five days this way. Leaving a released row alone is
    /// what breaks the loop while the owner is away.
    ///
    /// Leaving it alone forever would be a different fault: the release is
    /// only meant to last as long as the absence does. Seventeen faces whose
    /// owner had no heartbeat key were released, the owner came back, and
    /// every later `assign` reported `released` and wrote nothing -- the faces
    /// had no standing row left to hold and no pass that would ever give them
    /// one, so their idle reading could not change again.
    #[test]
    fn a_released_standing_row_comes_back_when_its_owner_does() {
        assert_eq!(
            standing_row_disposition(None, "f5", false, false),
            StandingRow::LeaveReleased,
            "while the owner is gone, re-owning the row takes it off the queue"
        );
        assert_eq!(
            standing_row_disposition(None, "f5", true, false),
            StandingRow::Rebind,
            "an owner that answers again can hold the duty, and the loop is why it was released"
        );
        assert_eq!(
            standing_row_disposition(None, "f5", true, true),
            StandingRow::LeaveReleased,
            "a run in flight belongs to whoever holds its lease, not to the face's owner"
        );
        assert_eq!(
            standing_row_disposition(Some("f5"), "f5", true, false),
            StandingRow::Keep,
            "a row that already names the face's owner is kept as it is"
        );
        assert_eq!(
            standing_row_disposition(Some("c2"), "f5", true, false),
            StandingRow::Rebind,
            "a face that changed hands moves its open row with it"
        );
    }

    /// A face whose owner has no heartbeat key gets no standing row at all.
    ///
    /// `assign` used to write the row and leave the drift pass to release it one
    /// pass later. Measured on the live cluster with seventeen faces owned by a
    /// unit that had no key: the rows went out, the pass cleared them, and the
    /// shared queue claimed four inside that window -- each a running row naming
    /// nobody, which the verdict reads as `drifted_binding`. Assigning work to
    /// those faces is what turned four of them from yellow into red.
    #[test]
    fn a_face_whose_owner_is_absent_gets_no_standing_row() {
        assert!(
            absence_of(Ok(None)).unwrap(),
            "no key is the absence: nothing else in the tree writes it"
        );
        assert!(
            !absence_of(Ok(Some(1))).unwrap(),
            "a key with a second left is still a unit that is here"
        );
        assert!(
            absence_of(Err("redis timed out".into())).is_err(),
            "a GET that failed is not evidence the owner is gone; reading it as one \
             would stop staffing every face on one blink"
        );
    }

    /// The file the projection writes is the file the import reads, so it has
    /// to survive a round trip through the parser. A projection that dropped a
    /// column would still look complete to a human reading it -- the rows are
    /// there, the names are right -- and only the import would notice, at the
    /// moment somebody tried to seed a machine from it.
    #[test]
    fn the_projection_is_a_roster_the_import_reads_back_unchanged() {
        let text = "\
任务管理\tface\toperator\t8b2\tc2\ttoken:60,comm:40\t-\t-\t-\ttasks_rows_read\toperator/8b2\t2026-10-19T14:55:00+08:00\toperator/8b2
可评估\tface\t-\t-\t-\t-\t2026-11-06T00:00:00+08:00\toperator\tEVAL-BENCH\teval_bench_score\t-\t2026-10-24T00:20:00+08:00\t-
";
        let faces: Vec<Face> = parse_roster(text)
            .unwrap()
            .into_iter()
            .map(|row| row.face)
            .collect();
        let projection = render_roster(&faces);
        // The host readers find their columns by name in this line, and the
        // comment marker is what keeps the importer from reading it as a data
        // row. Both halves are pinned here: a host reader that looks for
        // `face` fails on `# face` and reports the projection as having no
        // such column, which reads downstream as a producer that cannot read
        // its input on every beat. Which side carries the bug does not matter
        // to whoever sees the alert; a change to this line has to be made
        // knowing both consumers exist.
        assert_eq!(
            projection.lines().next(),
            Some(
                "# face\tkind\towner\tdeputy\twitness\ttime_share\tvacancy_until\t\
                 vacancy_assigner\tgap_task\tfirst_reading\tentry_path\tupdated_at\t\
                 source_fronts"
            ),
            "the column line is the contract with the host readers that locate columns by name"
        );
        let back = parse_roster(&projection).unwrap_or_else(|e| {
            panic!("the projection must be readable by the import it is named after: {e}\n{projection}")
        });
        assert_eq!(back.len(), faces.len());
        for (before, after) in faces.iter().zip(back.iter().map(|row| &row.face)) {
            let name = &before.face_id;
            assert_eq!(&after.face_id, name);
            assert_eq!(after.owner_unit, before.owner_unit, "{name}: owner");
            assert_eq!(after.spec.kind, before.spec.kind, "{name}: kind");
            assert_eq!(
                after.spec.deputy_unit, before.spec.deputy_unit,
                "{name}: deputy"
            );
            assert_eq!(
                after.spec.witness_unit, before.spec.witness_unit,
                "{name}: witness"
            );
            assert_eq!(
                after.spec.time_share, before.spec.time_share,
                "{name}: time_share"
            );
            assert_eq!(
                after.spec.vacancy_until, before.spec.vacancy_until,
                "{name}: vacancy_until"
            );
            assert_eq!(
                after.spec.vacancy_assigner, before.spec.vacancy_assigner,
                "{name}: vacancy_assigner"
            );
            assert_eq!(
                after.spec.gap_task_id, before.spec.gap_task_id,
                "{name}: gap_task"
            );
            assert_eq!(
                after.spec.first_reading, before.spec.first_reading,
                "{name}: first_reading is the reading the face is judged by"
            );
            assert_eq!(
                after.spec.entry_path, before.spec.entry_path,
                "{name}: entry_path"
            );
            assert_eq!(
                after.spec.source_fronts, before.spec.source_fronts,
                "{name}: source_fronts"
            );
        }
    }

    #[test]
    fn a_short_row_is_an_error_not_a_face_nobody_owns() {
        let text = "任务管理\tface\toperator\n";
        let err = parse_roster(text).unwrap_err();
        assert!(err.contains("expected 13 columns"), "{err}");
    }

    #[test]
    fn an_unknown_kind_is_refused() {
        let line = ["-"; 11].join("\t");
        let text = format!("某面\tline\t{line}\n");
        assert!(parse_roster(&text).is_err());
    }

    fn face_line(first_reading: &str) -> String {
        let mut columns = ["-"; 13];
        columns[0] = "某面";
        columns[1] = "face";
        columns[9] = first_reading;
        columns.join("\t") + "\n"
    }

    /// A reader waiting for a state the contract cannot produce waits forever,
    /// and no reading says so. The import is the last place that still holds
    /// the bytes before they become a graph node, so it refuses them there.
    #[test]
    fn a_first_reading_naming_an_unproducible_state_is_refused() {
        let err = parse_roster(&face_line("enforced_unenforced_unsettled_retired")).unwrap_err();
        assert!(err.contains("unsettled"), "{err}");
    }

    #[test]
    fn a_first_reading_naming_published_states_is_accepted() {
        let cell = "enforced_unenforced_never_measured";
        let rows = parse_roster(&face_line(cell)).unwrap();
        assert_eq!(rows[0].face.spec.first_reading.as_deref(), Some(cell));
    }

    /// The state check only starts when the first segment is a state word.
    /// A reading name that merely ends in one -- `principle_ledger_enforced`
    /// -- is a reading, not a promise about states.
    #[test]
    fn an_ordinary_reading_name_is_not_mistaken_for_a_state_list() {
        for cell in [
            "principle_ledger_enforced",
            "tasks_rows_read",
            "reading_enforced",
        ] {
            assert!(parse_roster(&face_line(cell)).is_ok(), "{cell}");
        }
    }

    /// 没有在岗账时的形状必须是「读不到」而不是「没人」：调用方拿 None 就说不出
    /// 谁在岗，而说「没人」会把「账没接上」读成「十几个人都擅离职守」。
    #[tokio::test]
    async fn without_a_heartbeat_store_the_reason_says_unread_rather_than_nobody() {
        let (registry, reason) = agent_registry(None).await;
        assert!(registry.is_none());
        let reason = reason.expect("缺在岗账时必须留下理由，否则调用方只能猜");
        assert!(
            reason.contains("unread"),
            "理由要自报「读成 unread」，实际是 {reason}"
        );
        assert!(
            !reason.contains("nobody") && !reason.contains("no one"),
            "理由不能读成「没人在岗」：{reason}"
        );
    }

    /// 与上一条同源的另一支：配了地址但连不上。两支的判词必须同时守住，
    /// 否则只改一支的词不会红——而这两句话在读数上长得一样。
    ///
    /// 127.0.0.1:1 是必然被拒的地址（内核立刻回 ECONNREFUSED），所以这条不依赖
    /// 任何外部服务，也不碰凭证。
    #[tokio::test]
    async fn an_unreachable_heartbeat_store_also_reads_unread_rather_than_nobody() {
        let (registry, reason) = agent_registry(Some("redis://127.0.0.1:1/")).await;
        assert!(registry.is_none());
        let reason = reason.expect("连不上时必须留下理由，否则调用方只能猜");
        assert!(
            reason.contains("unread"),
            "理由要自报「读成 unread」，实际是 {reason}"
        );
        assert!(
            !reason.contains("nobody") && !reason.contains("no one"),
            "理由不能读成「没人在岗」：{reason}"
        );
    }

    fn face_bound(face_id: &str, binding: Option<&str>) -> Face {
        Face {
            face_id: face_id.to_string(),
            owner_unit: Some("worker".into()),
            bound_by_handover_id: binding.map(str::to_string),
            spec: FaceSpec::first(face_id, FaceKind::Face),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn a_pass_that_takes_a_binding_away_names_the_face_it_took_it_from() {
        let before = vec![face_bound("token", Some("handover:token:1"))];
        let after = vec![face_bound("token", None)];
        assert_eq!(
            faces_that_lost_their_binding(&before, &after),
            vec!["token".to_string()],
            "a face bound before the pass and unbound after it is the one case this reading exists for"
        );
    }

    /// The reverse control: without it, a reading that counted every unbound
    /// face would pass the test above and report every face that never had a
    /// handover as having lost one.
    #[test]
    fn a_face_that_was_never_bound_has_not_lost_one() {
        let before = vec![face_bound("token", None)];
        let after = vec![face_bound("token", None)];
        assert!(faces_that_lost_their_binding(&before, &after).is_empty());
    }

    /// The other reverse control: the binding being there on both sides is what
    /// an ordinary import does, and it must not be counted as an erasure just
    /// because the pass wrote the row.
    #[test]
    fn a_binding_that_survived_the_pass_is_not_an_erasure() {
        let before = vec![face_bound("token", Some("handover:token:1"))];
        let after = vec![face_bound("token", Some("handover:token:2"))];
        assert!(faces_that_lost_their_binding(&before, &after).is_empty());
    }

    #[test]
    fn the_summary_line_carries_the_erasure_count_a_reader_greps_for() {
        let summary = ImportSummary {
            rows: 17,
            inserted: 0,
            updated: 3,
            unchanged: 14,
            ownership_kept: 0,
            bindings_erased: Vec::new(),
        };
        assert!(
            summary.line().contains("bindings_erased=0"),
            "the line has to carry the count even when it is zero: a reader that has to tell \
             'absent' from 'zero' cannot do it from a missing cell"
        );
    }

    /// The header has to survive the face ids the registry actually has.
    ///
    /// Two of them carry a space (`token 管理`) and one carries a slash
    /// (`CI/构建/部署`), which is also the separator inside a roster value
    /// (`operator/8b2`). A line split on whitespace reads the first as a face
    /// called `token` plus a stray word; a line split on slashes reads the
    /// last as a face called `CI` plus a roster value called `构建`. Both give
    /// a plausible answer, which is why the check is on the round trip and not
    /// on the rendering.
    #[test]
    fn a_face_id_with_a_space_or_a_slash_survives_the_header() {
        let rows = vec![
            UnexplainedOwner {
                face_id: "token 管理".into(),
                owner_unit: "f5".into(),
                roster_said: Some("worker".into()),
            },
            UnexplainedOwner {
                face_id: "CI/构建/部署".into(),
                owner_unit: "f5".into(),
                roster_said: Some("operator/8b2".into()),
            },
        ];
        let text = unexplained_owner_lines(&rows);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "one count line and one line per face");
        assert!(lines[0].contains('2'));
        assert!(lines[0].contains("face<TAB>owner<TAB>roster_said"));

        let parsed: Vec<(&str, &str, &str)> = lines[1..]
            .iter()
            .map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                assert_eq!(
                    fields.len(),
                    3,
                    "a face id that splits into more fields than the header declares: {line}"
                );
                (fields[0], fields[1], fields[2])
            })
            .collect();
        assert!(
            parsed[0].0.ends_with("token 管理"),
            "the space in the id belongs to the id: {:?}",
            parsed[0].0
        );
        assert!(
            parsed[1].0.ends_with("CI/构建/部署"),
            "the slashes in the id are not field separators: {:?}",
            parsed[1].0
        );
        assert_eq!(parsed[1].2, "operator/8b2");
    }

    /// Without rows the header still says so, in a form a reader can test
    /// rather than a line that is simply missing.
    #[test]
    fn no_unexplained_owners_still_prints_a_count() {
        assert_eq!(
            unexplained_owner_lines(&[]),
            "# owners_no_act_explains: 0\n"
        );
    }
}
