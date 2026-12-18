//! principle: feedback_a_read_only_subcommand_is_not_the_one_that_writes_the_artifact
//! Command-line dispatch for the `cogneva` binary.
//!
//! Parsing is a pure function so that the rule below is testable: **an argument
//! we do not recognize stops the process with a usage message.** An earlier
//! version dispatched only known subcommands and let everything else fall
//! through to a full application boot, so `--help` answered with a plugin
//! initialization error and `--health-check` — which the image runs inside a
//! container already serving on the target port — answered with `bind failed`.
//! Both were the same hole: a missing branch was indistinguishable from
//! "no arguments". Handling them one argument at a time would have left the
//! next unknown argument on the same path.

/// What the binary was asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// No arguments: run the application.
    Run,
    Help,
    Version,
    HealthCheck,
    SecurityGateway,
    SandboxExecutor,
    /// 2.1–2.4 的入口：把 2.5 的假清单变成一次生成请求。
    BatchEdit,
    /// 照着流重建一段会话的 `chat_turns`。
    ChatRebuild,
    RosterRebuild,
    /// 把 Markdown 台账的五格表导进任务图（台账退役的迁移入口）。
    LedgerImport,
    /// 把超出保留期的可观测事件搬进对象存储、核对后删热副本。
    ArchiveEvents,
    /// 把一个文件放进对象存储，读回逐字节核对后印出 key 与 sha256。
    PutObject,
    /// 把一个月的分区搬进对象存储、核对后释放。
    ArchiveFacts,
    /// 签名钥匙的生命周期：list/issue/rotate/revoke。
    Keys,
    /// 表与流的分工：普查的分类计数与旧主存清单。
    TableCensus,
    /// 评估判词与最终结局的分歧率。
    ChangeDivergence,
    /// 变更账与流逐格比对（`--project` 先增量重折）：空的输出就是「表是流的一份
    /// 投影」的证据。
    ChangeLedgerParity,
    /// 窗口里每一次没命中按为什么没命中分类计数（前缀断在哪一格／接得上却没命中）。
    CacheMisses,
    /// 这一批要跑哪些格、哪些可以复用（给宿主脚本决定怎么调 cargo）。
    CellPlan,
    BuildPlans,
    /// 每条变更此刻的落地状态，从流上读（文件只是缓存）。
    LandingStates,
    /// 一张表的逐行内容摘要（迁移前后对照用）。
    TableDigest,
    /// 两张表逐行对照（迁移前后/双写两侧）。
    TableDiff,
    /// 把一张表搬到另一张：可中断、可从任意一点接着做（水位就是目标表的主键）。
    TableCopy,
    /// 换表走到第几段、能不能往下一段走（判据是这一刻的逐行对照）。
    TableSwap,
    /// 库自己那几格读数（体积、事务、临时文件、死锁）。
    DbPressure,
    /// 四条压力读数装成一次判词：存储还跟不跟得上，该不该前移写入口。
    StoragePressure,
    /// 用量行与事件流在同一窗口里的逐项对照（停写行之前盯它）。
    UsageParity,
    /// 按平台面汇总 LLM token（input/output/cached），无归属行落 unknown。
    TokenFaces,
    BatchPlan,
    /// 五格台账的读法与批次规则：`cogneva ledger status`。
    Ledger,
    VolumeWalker,
    HostLedger,
    ProcessCensus,
    ClaimStore,
    ValidateConfig,
    MainlineRollout,
    MainlineUndeliver,
    /// 渲染器的交付流：把本次交付要 apply 的对象打到 stdout（`kubectl apply -f -`）。
    RenderManifests,
    ExecuteChange,
    Backup,
    RegistryBackup,
    RegistryRestore,
    Restore,
    BackupDrill,
    RebuildMetricProjections,
    ImportChangeRecords,
    ExportChangeDiff,
    RepairAof,
    EvalTable,
    EvalCaseSubset,
    EvolutionStandbyReconcile,
    WalArchiveServer,
    PgBasebackupShip,
    RestorePgPhysical,
    BackupWorkerCopy,
    ObjectReplicator,
    ObjectReplicatorRestore,
    GitMirrorUpload,
    McpServe,
    WriteRole,
    Governance,
    Work,
    Outbox,
    Principles,
    /// Host-driven design-document projector: build/project a document bundle.
    Wiki,
    WindowsService,
}

/// Subcommands, in the order they appear in [`USAGE`]. A command added here but
/// not documented fails the usage test.
const SUBCOMMANDS: [(&str, Command); 62] = [
    ("security-gateway", Command::SecurityGateway),
    ("sandbox-executor", Command::SandboxExecutor),
    ("volume-walker", Command::VolumeWalker),
    ("host-ledger", Command::HostLedger),
    ("process-census", Command::ProcessCensus),
    ("claim-store", Command::ClaimStore),
    ("validate-config", Command::ValidateConfig),
    ("mainline-rollout", Command::MainlineRollout),
    ("mainline-undeliver", Command::MainlineUndeliver),
    ("render-manifests", Command::RenderManifests),
    ("execute-change", Command::ExecuteChange),
    ("backup", Command::Backup),
    ("registry-backup", Command::RegistryBackup),
    ("registry-restore", Command::RegistryRestore),
    ("restore", Command::Restore),
    ("backup-drill", Command::BackupDrill),
    (
        "rebuild-metric-projections",
        Command::RebuildMetricProjections,
    ),
    ("import-change-records", Command::ImportChangeRecords),
    ("export-change-diff", Command::ExportChangeDiff),
    ("repair-aof", Command::RepairAof),
    ("eval-table", Command::EvalTable),
    ("eval-case-subset", Command::EvalCaseSubset),
    (
        "evolution-standby-reconcile",
        Command::EvolutionStandbyReconcile,
    ),
    ("wal-archive-server", Command::WalArchiveServer),
    ("pg-basebackup-ship", Command::PgBasebackupShip),
    ("restore-pg-physical", Command::RestorePgPhysical),
    ("backup-worker-copy", Command::BackupWorkerCopy),
    ("object-replicator", Command::ObjectReplicator),
    (
        "object-replicator-restore",
        Command::ObjectReplicatorRestore,
    ),
    ("git-mirror-upload", Command::GitMirrorUpload),
    ("mcp-serve", Command::McpServe),
    ("write-role", Command::WriteRole),
    ("governance", Command::Governance),
    ("work", Command::Work),
    ("outbox", Command::Outbox),
    ("principles", Command::Principles),
    ("wiki", Command::Wiki),
    // `batch-edit` 与 `batch-plan` 一直不在表里：枚举里有、分发里有，而 `parse` 查的是
    // 这张表——于是「这条命令不存在」，而代码看起来写完了（2026-11-23 实测：`BatchEdit`
    // 的 match 臂从加进来那天起没有一条命令能走到）。
    ("batch-edit", Command::BatchEdit),
    ("batch-plan", Command::BatchPlan),
    ("chat-rebuild", Command::ChatRebuild),
    ("roster-rebuild", Command::RosterRebuild),
    ("ledger-import", Command::LedgerImport),
    ("archive-events", Command::ArchiveEvents),
    ("put-object", Command::PutObject),
    ("archive-facts", Command::ArchiveFacts),
    ("keys", Command::Keys),
    ("table-census", Command::TableCensus),
    ("change-divergence", Command::ChangeDivergence),
    ("change-ledger-parity", Command::ChangeLedgerParity),
    ("cache-misses", Command::CacheMisses),
    ("cell-plan", Command::CellPlan),
    ("build-plans", Command::BuildPlans),
    ("landing-states", Command::LandingStates),
    ("table-digest", Command::TableDigest),
    ("table-diff", Command::TableDiff),
    ("table-copy", Command::TableCopy),
    ("table-swap", Command::TableSwap),
    ("db-pressure", Command::DbPressure),
    ("storage-pressure", Command::StoragePressure),
    ("usage-parity", Command::UsageParity),
    ("token-faces", Command::TokenFaces),
    ("ledger", Command::Ledger),
];

/// Flags that take effect wherever they appear in the argument list.
const FLAGS: [(&str, Command); 6] = [
    ("--version", Command::Version),
    ("-V", Command::Version),
    ("--help", Command::Help),
    ("-h", Command::Help),
    ("--health-check", Command::HealthCheck),
    ("--service", Command::WindowsService),
];

/// Subcommands that only ever read: they print or serve a projection out of
/// state they hold no lease on, then exit. A subcommand whose name reads like
/// "generate a projection" — a lister that prints its kind-to-path table and
/// exits 0 — belongs here, and the principle
/// `feedback_a_read_only_subcommand_is_not_the_one_that_writes_the_artifact`
/// is the rule that it must never grow the write it prints. The set is a list
/// rather than a name pattern because the pattern is what the test scans the
/// names with: a lister whose name says what it is fails that test until it is
/// classified here, which is what decides the question at parse time, before
/// the handler runs.
///
/// Writers are everything not in this list, so the read-only set and the
/// writer set are disjoint by construction rather than by two tables kept in
/// step by hand.
const READ_ONLY_SUBCOMMANDS: &[Command] = &[
    Command::ValidateConfig,
    Command::HostLedger,
    Command::ClaimStore,
    Command::BatchEdit,
    Command::BatchPlan,
    Command::Ledger,
    Command::VolumeWalker,
    Command::McpServe,
    Command::RenderManifests,
    Command::TokenFaces,
];

pub const USAGE: &str = "\
Cogneva — AI multi-agent collaboration platform

USAGE:
    cogneva [COMMAND] [OPTIONS]

COMMANDS:
    security-gateway       Run the security gateway only
    sandbox-executor       Run the sandbox executor only
    volume-walker          Walk a mounted volume and serve its footprint on /metrics
    host-ledger            Read the host's cgroup slices and serve their memory on /metrics
    process-census         Report every container's process table on this node (hostPID, one
                           DaemonSet pod per node; reads the read-only host cgroup mount)
    claim-store            Walk every claim directory on the node's storage root and serve
                           their footprints on /metrics
    validate-config        Validate configuration and dependencies, then exit non-zero on errors
    mainline-rollout       Roll the mainline revision across deployments (in-cluster Job)
    render-manifests       Print the renderer's delivery stream (pipe into kubectl apply -f -)
    mainline-undeliver <rev> --to <rev> --actor <name> --reason <text>
                           Withdraw a revision: hold the mainline at --to and keep the withdrawn
                           one (and anything containing it) from rolling again; --clear removes
                           the hold. Writes the deployer's pin file and exits; the loop applies
                           it on its next round
    execute-change         Apply, verify, commit and build one evolution change, then exit
    backup                 Package the data plane into a backup file
    registry-backup        Archive the writer registry's store to the object store (writer-local Job)
    registry-restore <id>  Restore a writer registry archive into an empty directory
    restore <package>      Restore the data plane from a backup file
    backup-drill [--package <name> | --also-unproven]
                           Restore a package into a scratch database, record what it held,
                           then drop it; --package names one in the retention window instead
                           of the newest, --also-unproven adds the package the window has
                           gone longest without proving
    rebuild-metric-projections
                           Rewrite the three metric accumulation tables from Prometheus,
                           which is their source of truth; sets each row's `as_of` to the
                           moment of the query. Needs COGNEVA_DATABASE_URL and
                           COGNEVA_PROMETHEUS_URL
    export-change-diff <id>
                           Write one change's diff out of the queue, headed by the
                           `event_id` it was exported from; needs COGNEVA_DATABASE_URL
    import-change-records  Import the legacy <id>.json change records into the queue (the
                           event stream) and delete the files; needs COGNEVA_DATABASE_URL
                           and reads COGNEVA_EVOLUTION_CHANGE_DIR (default
                           ./evolution-changes). Unreadable records are left in place and
                           named, and the exit code is non-zero
    repair-aof <aof-dir>   Drop a torn tail from Redis' AOF files, then exit
    eval-table [OPTIONS]   Run the main comparison table (benchmarks x scaffolds x seeds)
                           against a pinned data root, then exit; --pins names the pins file
    eval-case-subset       Draw a fixed-seed subset of cases and archive it; runs read that
                           archive through `eval-table --subset` instead of redrawing
    evolution-standby-reconcile
                           Scale the evolution standby Deployment against the Postgres
                           active-role advisory lock (in-cluster CronJob)
    wal-archive-server     Receive PostgreSQL WAL archive files from Patroni on loopback
                           and store them under the shared WAL object prefix
    pg-basebackup-ship     Take one physical PostgreSQL base backup and stream it to the
                           shared basebackup object prefix with a digest index
    restore-pg-physical <package> <target-pgdata> [--target-time <rfc3339>] [--overwrite]
                           Extract the physical base backup and archived WAL into a target
                           data directory and prepare recovery.signal for PostgreSQL replay
    backup-worker-copy     Copy the latest uploaded backup package onto the worker site's
                           local disk, verifying its digest
    object-replicator      Copy object-store keys after the persisted cursor onto the
                           worker site's local disk without re-fetching old objects
    object-replicator-restore
                           Upload objects from the worker-site local replica back into
                           the object store, skipping keys that already exist
    git-mirror-upload      Upload the post-receive git mirror bundle to the object store
    mcp-serve              Serve this machine's tool set to an MCP client on stdin/stdout
    write-role [OPTIONS]   Ask the shared write-role lease from outside the process that
                           usually holds it; --holder names this writer, --role picks the
                           role. Exit code is the answer: 0 holds, 1 must not write,
                           2 the ask could not be made, 3 no arbiter reading, 4 no pool
                           reading
    governance <SUB>       Read the face graph, print its verdict, write its projection,
                           or import a roster; <SUB> is one of faces, drift,
                           project, import-faces, readings, drivers, fronts,
                           progress and their import-* forms
    work <SUB> --unit <u>  Act on the tasks the graph assigns to one unit; <SUB> is one
                           of queue, claim, start, heartbeat, complete, fail, release,
                           inbox
    outbox <SUB>           Node-local transfer buffer: append-task writes without a
                           database, relay replays through the event identity,
                           status prints state/depth/cursor/lag
    principles <SUB>       Read the rules the platform's employees work by, and decide
                           them; <SUB> is one of list, propose, approve, reject, retire
    wiki <SUB>             Project design documents from a host-built bundle into the
                           runtime wiki: <SUB> is project-bundle (reads JSON on stdin)
    batch-edit             Turn the current edit verdict into one generation request
    batch-plan             Write the plan for a batch of ledger rows read from stdin
    ledger <SUB>           Read the five-cell ledger, say what the next step is, or
                           open a round on it; <SUB> is one of status, next, open

    With no COMMAND the full application starts.

MAINTENANCE COMMANDS:
    chat-rebuild <session>   Rebuild one conversation's turns from the stream
    roster-rebuild           Rebuild the employee roster from the stream
    ledger-import <file> [workspace] [--open-only] [--require-contract] [--only L1,P2]
                             Import a five-cell markdown ledger into the task graph;
                             ids are namespaced by file unless the file is work-ledger-next;
                             --require-contract rejects rows without 判据/存量入口/touches/verifier
    archive-events           Move landed events into the archive partition
    put-object <file> <key>  Store one file, read it back byte-for-byte, print key+sha256
    archive-facts <YYYY-MM>  Move one month's partition to the object store, then drop it
    keys                     List the platform's signing keys and their state
    table-census             Print every table with its census class
    change-divergence        Compare the change candidates' verdicts with their outcomes
    change-ledger-parity     Compare the two change ledgers row by row
    cache-misses             Print the build cache's miss readings
    cell-plan                Print the cell plan for this batch of edits
    build-plans              Print the build plans the gate has seen
    landing-states           Print the usage landing states
    table-digest             Print one table's content digest
    table-diff               Compare a table against its digest
    table-copy <src> <dst>   Copy one table's rows into another, resumable
    table-swap <a> <b>       Swap two tables' identities
    db-pressure              Print the database's own pressure readings
    storage-pressure         Judge storage pressure, or record a decision
    usage-parity             Compare the usage rows with the events they came from
    token-faces              Sum LLM tokens by platform face (unknown for unbound rows)

OPTIONS:
    -h, --help             Print this help and exit
    -V, --version          Print version and revision, then exit
        --health-check     Probe the local HTTP health endpoint, then exit
        --service          Run as a Windows service (Windows only)";

impl Command {
    /// Whether this command only ever reads.
    ///
    /// Decided from the one classification rather than in the handler, so the
    /// answer is known at parse time — before the act — and no handler can
    /// disagree with it. A read-only command prints or serves a projection and
    /// exits; it is never the branch that writes the artifact it prints.
    pub fn reads_only(&self) -> bool {
        READ_ONLY_SUBCOMMANDS.contains(self)
    }

    /// Parse `argv` without the program name.
    ///
    /// `Err` carries the first argument that names no command and no flag; the
    /// caller prints the usage and exits non-zero. Arguments *after* a known
    /// subcommand are left alone — `restore <package>` and `mainline-rollout
    /// --tag <rev>` both read their own operands, and `execute-change
    /// --request <file>` reads the change it must run out of that file.
    pub fn parse<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let args: Vec<String> = args.into_iter().map(|a| a.as_ref().to_string()).collect();

        // Flags win over a positional argument, and keep the historical order:
        // `--version` used to be checked before every other branch.
        for (flag, command) in FLAGS {
            if args.iter().any(|a| a == flag) {
                return Ok(command);
            }
        }

        match args.first().map(String::as_str) {
            None => Ok(Self::Run),
            Some(first) => SUBCOMMANDS
                .iter()
                .find(|(name, _)| *name == first)
                .map(|(_, command)| *command)
                .ok_or_else(|| first.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command, String> {
        Command::parse(args.iter().copied())
    }

    #[test]
    fn git_mirror_upload_is_a_known_subcommand() {
        assert_eq!(parse(&["git-mirror-upload"]), Ok(Command::GitMirrorUpload));
    }

    #[test]
    fn no_arguments_runs_the_application() {
        assert_eq!(parse(&[]), Ok(Command::Run));
    }

    #[test]
    fn every_subcommand_resolves() {
        for (name, command) in SUBCOMMANDS {
            assert_eq!(parse(&[name]), Ok(command), "subcommand {name}");
        }
    }

    #[test]
    fn operands_after_a_subcommand_are_left_to_it() {
        // These forms all exist in the deployment: `restore <package>` in the
        // restore Job, `mainline-rollout --tag <rev> ...` in the rollout Job, and
        // `repair-aof <dir>` in the redis pod's init container.
        assert_eq!(
            parse(&["restore", "/backups/x.tar.zst"]),
            Ok(Command::Restore)
        );
        assert_eq!(
            parse(&["repair-aof", "/data/appendonlydir"]),
            Ok(Command::RepairAof)
        );
        assert_eq!(
            parse(&[
                "mainline-rollout",
                "--tag",
                "main-abc",
                "--namespace",
                "cogneva"
            ]),
            Ok(Command::MainlineRollout)
        );
        assert_eq!(
            parse(&[
                "execute-change",
                "--request",
                "/work/request.json",
                "--outcome",
                "/work/outcome.json"
            ]),
            Ok(Command::ExecuteChange)
        );
        // `eval-table` reads its own flags: none of them is a flag this parser knows,
        // so a run's whole command line has to land on the subcommand untouched.
        assert_eq!(
            parse(&[
                "eval-table",
                "--pins",
                "/srv/pins.tsv",
                "--tools",
                "none",
                "--backbone",
                "m@1"
            ]),
            Ok(Command::EvalTable)
        );
    }

    #[test]
    fn flags_resolve_wherever_they_appear() {
        assert_eq!(parse(&["--version"]), Ok(Command::Version));
        assert_eq!(parse(&["-V"]), Ok(Command::Version));
        assert_eq!(parse(&["--help"]), Ok(Command::Help));
        assert_eq!(parse(&["-h"]), Ok(Command::Help));
        assert_eq!(parse(&["--health-check"]), Ok(Command::HealthCheck));
        assert_eq!(parse(&["--service"]), Ok(Command::WindowsService));
        assert_eq!(parse(&["backup", "--version"]), Ok(Command::Version));
    }

    #[test]
    fn an_unknown_argument_is_an_error_not_an_application_boot() {
        assert_eq!(parse(&["--help-me"]), Err("--help-me".into()));
        assert_eq!(parse(&["--healthcheck"]), Err("--healthcheck".into()));
        assert_eq!(parse(&["--tag", "main-abc"]), Err("--tag".into()));
        assert_eq!(parse(&["validat-config"]), Err("validat-config".into()));
    }

    #[test]
    fn every_command_and_flag_is_documented_in_the_usage_text() {
        for (name, _) in SUBCOMMANDS {
            assert!(USAGE.contains(name), "usage text omits subcommand {name}");
        }
        for (flag, _) in FLAGS {
            assert!(USAGE.contains(flag), "usage text omits flag {flag}");
        }
    }

    #[test]
    fn flags_start_with_a_dash_so_they_cannot_shadow_a_subcommand() {
        // A flag without the leading dash would swallow the positional slot and
        // make `cogneva <name>` resolve to it instead of the subcommand.
        for (flag, _) in FLAGS {
            assert!(flag.starts_with('-'), "{flag} is not flag-shaped");
        }
    }

    /// principle: feedback_a_read_only_subcommand_is_not_the_one_that_writes_the_artifact
    ///
    /// A subcommand whose name reads like "generate a projection" — a lister
    /// that prints its kind-to-path table and exits 0 — may only ever print
    /// it. The gate answers from the shape of the act it rules out, and it
    /// answers before the act: the classification is read off the parse table,
    /// so a projection-shaped name nobody classified fails here, before any
    /// handler of it could run.
    #[test]
    fn a_projection_shaped_subcommand_is_classified_read_only() {
        // The prefixes a projection printer's name is spelled with. A name
        // carrying one claims to print a view of state rather than to change
        // it, so the classification has to agree.
        const PROJECTION_PREFIXES: [&str; 6] = [
            "list-",
            "print-",
            "render-",
            "show-",
            "describe-",
            "project-",
        ];
        for (name, command) in SUBCOMMANDS {
            if PROJECTION_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                assert!(
                    command.reads_only(),
                    "{name} names a projection printer but is not classified read-only"
                );
            }
        }
    }

    /// The other half of the rule: the read-only set and the writer set are
    /// one classification read two ways, so they are disjoint by construction
    /// — a command is a writer exactly when it is not listed. What can still
    /// drift is the name, so a name that promises to change state must never
    /// be classified read-only: that is the writer hiding behind a lister's
    /// answer.
    #[test]
    fn a_writer_shaped_subcommand_is_never_classified_read_only() {
        const WRITER_PREFIXES: [&str; 6] = [
            "write-",
            "execute-",
            "repair-",
            "restore",
            "backup",
            "mainline-",
        ];
        for (name, command) in SUBCOMMANDS {
            if WRITER_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
            {
                assert!(
                    !command.reads_only(),
                    "{name} names a writer but is classified read-only"
                );
            }
        }
    }

    /// One classification with one answer per command: a command listed twice
    /// would be two answers to the same question, and the writer set —
    /// everything not listed — stays disjoint from this one only while this
    /// one carries no duplicates.
    #[test]
    fn the_read_only_classification_has_one_answer_per_command() {
        for (index, command) in READ_ONLY_SUBCOMMANDS.iter().enumerate() {
            assert!(
                !READ_ONLY_SUBCOMMANDS[..index].contains(command),
                "{command:?} is classified read-only twice"
            );
        }
    }
}
