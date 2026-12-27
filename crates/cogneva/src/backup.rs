//! principle: feedback_a_named_sample_that_falls_back_to_the_default_answers_a_different_question
//! principle: feedback_a_rotation_ranked_by_never_proven_must_exclude_the_always_picked_one
//! `cogneva backup` / `cogneva restore`：把权威数据面打成可搬运备份包。
//!
//! 权威面 = 关系数据（逻辑导出）+ 向量索引（服务端一致性快照）+ 对象 raw 层
//! （文件级复制）+ 非凭证的实例身份。其余状态（NATS/Redis/Meilisearch/registry/
//! 进化克隆）全部可重建，不进包。
//!
//! 凭证材料**永远不进包**：内部密钥与带外凭证由各自的归属方在恢复时重新生成或
//! 签发。包级口令只决定包是明文还是密文，不决定凭证进不进包。
//!
//! 包布局：
//! ```text
//! <pkg>/manifest.json                 版本/rev/实例指纹/时间/各段内容清单
//! <pkg>/pg/public.<table>.csv         COPY ... TO STDOUT CSV（分区父表含全分区）
//! <pkg>/pg/sequences.sql              全部序列的 setval 语句
//! <pkg>/qdrant/<collection>.snapshot  服务端一致性快照
//! <pkg>/objects/storage/...           cogneva-data-pvc 的 storage 子树原样
//! <pkg>/artifacts/<root>/policies/... 每个数据根的产物级进化策略库
//! <pkg>/artifacts/<root>/meta_learning/decision_stats.json  调参证据
//! <pkg>/artifacts/<root>/workspace/... 编辑器工作区整树
//! ```
//!
//! `artifacts/` 只收 `policies/`、`meta_learning/decision_stats.json` 与 `workspace/`，
//! 不收数据根的其余子树（工作树、数仓、原始日志）：那些要么可重建，要么体积以百 GiB
//! 计，且不属于「换机后必须逐字节相同」的权威面。`workspace/` 是例外里的例外——它
//! 没有第二条重建路径，用户在编辑器里新建的文件只有这一份。
//! 整包打成 `cogneva-backup-<UTC 时间戳>.tar.zst`，时间戳字典序即新旧序。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use cog_core::{
    BackupDrillRecord, BackupOutcome, BackupRunClosing, BackupRunOpening, BackupRunStore,
};
use cog_storage::{PostgresBackupRunStore, PostgresDecisionStatsStore};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

/// 包名前缀与时间戳格式：字典序排序即时间序，保留策略依赖这一点。
///
/// 前缀与后缀声明在 cog-core：网关按同一组名字列举、下载、删除包，两处各写一份
/// 时改一处不报错，另处的清单读成「一个包也没有」——而那正是第一次备份还没
/// 跑完时的读数，保留策略读着它什么也不删，看着像闲、不像坏。
pub const PACKAGE_PREFIX: &str = cog_core::BACKUP_PACKAGE_PREFIX;
pub const PACKAGE_SUFFIX: &str = cog_core::BACKUP_PACKAGE_SUFFIX;
const TIMESTAMP_FORMAT: &str = "%Y%m%dT%H%M%SZ";

/// 打包与还原两侧都读的同几个环境变量。名字在这里写一次：写两遍的时候，改
/// 一处不会报错，另一处会读到一个再没人设置的名字，而「读不到」在调用点上
/// 与「没配」同形。
const BACKUP_KEEP_ENV: &str = "COGNEVA_BACKUP_KEEP";
const BACKUP_RUN_DEADLINE_ENV: &str = "COGNEVA_BACKUP_RUN_DEADLINE_SECONDS";
const BACKUP_DIR_ENV: &str = "COGNEVA_BACKUP_DIR";
const BACKUP_OFFSITE_DIR_ENV: &str = cog_core::env::BACKUP_OFFSITE_DIR;
/// 演练静默多久算停：**这一步之内也没有一处推进**，不是这一步走了多久，也不是部署里
/// 写死的一个数。
///
/// 判据从「这一趟总共用了多久」换成「还有没有在搬」：一趟开得慢不是问题，停下来才是。
/// 旧的那个数是整趟的钟，它杀的是**还在一步一步往前走**的运行——2026-10-27 实测：
/// 第一趟 2271 s 之后，第二趟在 3600 s 的整趟界上被杀，账上那一行都没留下。
///
/// 光把单位从整趟换到单步还不够：一次 COPY 一张几百万行的表，能在这「一步」里跑上
/// 几十分钟，边界上仍然只有一次拍，于是「灌得很久」与「灌不动了」读起来一样。所以
/// 导出、灌回、打包、解包、算摘要这五条搬数据的路都按块记拍（[`BeatsOnIo`]），对面
/// 还在执行时另有一条证据（[`PEER_PROGRESS_TASK`]）——只要还有一条通道在前进，这一跑
/// 就还在动，判词也就不会落在它身上。
///
/// 界本身不在这里：它是这个作业类上一次运行量到的最长间隔（`progress_bounds`），
/// 开工时采纳（[`load_measured_bound`]）。量不到就不判停。
const QDRANT_HTTP_URL_ENV: &str = cog_core::env::QDRANT_HTTP_URL;
const IMAGE_REF_ENV: &str = cog_core::env::IMAGE_REF;

/// 一次运行开出来时记下的期限：只落进账本，不杀任何东西。
///
/// 容器的死活由备份 Job 的存活探针判——每走一步更新一次进展文件，超过实测到的
/// 最长步间隔没有新的一拍，kubelet 才判这一趟停了。整趟跑了多久不参与判定，
/// 一次慢但一直在推进的运行不会被它收走。
///
/// 这个数只写进账本 `backup_runs` 那一行的 `run_deadline_seconds`，让「一条开着
/// 却没人收尾的记录」有一个可判的时刻：判那一行要用**它自己被开出来时**的期限，
/// 不是今天的旋钮。实测一次运行 41 秒（含导出、快照、打包、裁剪），一小时的界
/// 是它的一百多倍。
// cap: fixed — 账本里一条开着的记录没有别的判据；这个数只判那一行，不掐正在跑的容器
// keep: 删掉后账本里开着的记录没有别的判据，孤儿记录永远开着；由「只判那一行，不掐正在跑的容器」兜住
const DEFAULT_RUN_DEADLINE_SECONDS: i32 = 3600;

/// 内部实例密钥对象名：业务 Pod 读的那一份（数据库/缓存/内部签名/S3/邮件）。
pub const SECRET_NAME_INTERNAL: &str = cog_core::topology::SECRET_INTERNAL;
/// 带外凭证对象名：只被安全网关读的那一份（LLM 上游、平台 token、git 身份私钥…）。
/// 两片是权限边界，不是分类：内部那份是整对象 get，谁持它就读得到里面每一个键。
pub const SECRET_NAME_OOB: &str = cog_core::topology::SECRET_OOB;

/// 表发现查询：public schema 的普通表（relkind=r）与分区父表（p），
/// 排除分区子表（pg_inherits 有登记的就是子表——父子都导会双份）与
/// `_sqlx_migrations`（schema 版本由迁移器自己管，恢复目标先跑迁移，
/// 恢复旧行只会把版本记录拧回过去）。
const DISCOVER_TABLES_SQL: &str = r#"
    SELECT c.relname::text
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = 'public'
      AND c.relkind IN ('r', 'p')
      AND NOT EXISTS (SELECT 1 FROM pg_inherits i WHERE i.inhrelid = c.oid)
      AND c.relname <> '_sqlx_migrations'
      -- 读数表是可重建的时间序列：保留窗口由样本/告警自己的界管，备份它既不是
      -- 状态正本，又会把整表 COPY 拖成小时级（2026-12-08 实测：metrics 单表 COPY
      -- 已跑 1h17m，备份 Job 连续 3 天未完成并把库压慢）。其余表照旧。
      AND c.relname <> 'cog_metrics_samples'
    ORDER BY c.relname
"#;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TableReport {
    pub name: String,
    pub rows: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CollectionReport {
    pub name: String,
    pub snapshot: String,
    /// 这个集合里有多少点，`None` 是「数不出来」。
    ///
    /// 快照已经下下来了，数不出来只影响这一格读数，所以它不让整趟备份失败；但它
    /// 也不能写成 0：0 读作「这个集合是空的」，那是另一个事实，而清单正是读这份
    /// 包覆盖了什么的地方。
    pub points: Option<u64>,
}

/// 一段正文在包里的读数：oid 与字节数。
///
/// 正文落在 `pg_largeobject` 里，表行只存 oid。oid 是行的引用键，恢复必须把它
/// 原样建回去——换一个 oid，表里的引用就指向空处；字节数进清单，核包时才判得出
/// 「这一段在包里是全的」。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LargeObjectReport {
    pub oid: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PostgresReport {
    pub tables: Vec<TableReport>,
    pub sequences: usize,
    /// 正文段。旧包没有这一段（`serde(default)` 读成空），核包按「当年没声明」跳过。
    #[serde(default)]
    pub large_objects: Vec<LargeObjectReport>,
}

/// 一个策略库的打包读数：版本数、链头、当前激活版本。
///
/// `active_version` 与 `head_version` 分开记，因为 ACTIVE 指旧版本是合法的回滚态，
/// 不是损坏。恢复端要判的是「ACTIVE 指向的那个版本在包里、且 hash 对得上」，不是
/// 「ACTIVE 等于最大版本」。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PolicyStoreReport {
    pub name: String,
    pub versions: u64,
    pub head_version: u64,
    pub head_hash: String,
    /// ACTIVE 读不出来时为 0、`active_hash` 为空，原因进 `problem`。
    pub active_version: u64,
    pub active_hash: String,
    #[serde(default)]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DecisionStatsReport {
    pub groups: u64,
    pub trials: u64,
    pub bytes: u64,
}

/// 一个数据根下的产物层：策略库与调参证据。
///
/// 身份是「根名 + 库名」，不是库名：主应用与进化 Pod 可能各有一套同名库，
/// 它们是两份独立状态，不允许在清单里合成一条。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArtifactRootReport {
    pub root: String,
    /// 备份 Pod 里看到的挂载点，只作现场记录；恢复端按 `root` 选择目标根。
    pub data_dir: String,
    /// `policies/` 是否存在。空目录与「从来没有过」不是同一件事。
    pub policies_present: bool,
    #[serde(default)]
    pub policy_stores: Vec<PolicyStoreReport>,
    #[serde(default)]
    pub decision_stats: Option<DecisionStatsReport>,
    /// 编辑器工作区树（`{data_dir}/workspace`）的读数。`None` = 这个根没有工作区，
    /// 或者这个包是按更早的格式打出来的——两种情况都表示「包里没有这一棵树」，
    /// 恢复端不做任何事，而不是把它当成「有一个空工作区」。
    ///
    /// 它进包的理由与策略库不同：策略库能说「谁带它」，工作区不能——用户在那里面
    /// 写下的东西没有第二个副本，换一台机器就是没了。
    #[serde(default)]
    pub workspace: Option<WorkspaceReport>,
    /// 出包端明确检查过这个根的 workspace 位置（无论是否为空）。
    /// 旧包没有这一格，严格无损恢复会把它当作 workspace 未核实。
    #[serde(default)]
    pub workspace_checked: bool,
}

/// 工作区整棵树的读数：文件数与总字节。
///
/// 恢复端拿这两项去核**将要落地的那一份**，而不是「目录存在」——一个空目录与
/// 一棵真的抄过去的树，在 `is_dir()` 面前是同一件事。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceReport {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ObjectsReport {
    pub files: u64,
    pub bytes: u64,
}

/// 备份包的清单：备份端写下的「这个包该有什么」。
///
/// 它是恢复端**唯一**能拿包内实测去比对的声明——`run_restore` 除了把这几个字段
/// 打进日志，还要拿它逐段核包（见 `verify_package_against_manifest`）。
///
/// 每个内容段都带 `#[serde(default)]`：旧版本打出来的包可能整段没有，那种包
/// 按原设计仍然可恢复（缺段不是错，是当时的格式里没有这一段），所以读不出来时
/// 退成默认值、在核包时按「这一段当年没声明」跳过，而不是拿「没声明」当
/// 「声明为零」去拦一次合法的恢复。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupManifest {
    pub version: String,
    pub revision: String,
    pub instance_fingerprint: String,
    pub namespace: String,
    pub created_at: String,
    #[serde(default)]
    pub secrets_keys: Vec<String>,
    #[serde(default)]
    pub postgres: PostgresReport,
    #[serde(default)]
    pub qdrant: Vec<CollectionReport>,
    #[serde(default)]
    pub objects: ObjectsReport,
    /// SeaweedFS 卷上的对象元数据与旧对象。`None` = 这个包没带（旧包，或备份
    /// Pod 没挂到独立海洋卷），出包时会在 `lossy_surfaces` 点名。
    #[serde(default)]
    pub seaweedfs: Option<ObjectsReport>,
    /// 每个数据根的产物层。旧包没有这一段，读出来是空表——「当年没声明」不是
    /// 「声明为零」，演练按「没有可读的产物段」跳过，不判失败。
    #[serde(default)]
    pub artifacts: Vec<ArtifactRootReport>,
    /// 出包进程跑的镜像引用（chart 注入的同一个值）。空 = 那个部署没注入，
    /// 不是「没有镜像」。恢复端拿它与自己要跑的那一份比对，不比字符串相等就
    /// 拒绝——这是唯一能把「这个包的字节是哪份代码产出的」落到读数上的字段。
    #[serde(default)]
    pub image: String,
    /// 出包时这份二进制里最新的 PG 迁移号。0 = 没读出来，不是「没有迁移」。
    /// 数据结构只能往前走：恢复端拒绝比它自己更新的包，因为那意味着包里带着
    /// 本二进制没有的列或表。
    #[serde(default)]
    pub schema_version: i64,
    /// 这份包**没有**带走的东西，逐条写清丢了什么、为什么可以丢。清单之外
    /// 的缺失不允许「默认可以接受」——有损面必须是一条条被点名过的。
    #[serde(default)]
    pub lossy_surfaces: Vec<LossySurface>,
    /// 每一段数据被取走的时刻。包是几段在不同时刻取的东西拼起来的：PG 是一致性
    /// 快照，对象层是逐文件拷贝，产物层是逐库读。相隔太久，包里这几段就已经不是
    /// 「同一份数据」了——声明出来，恢复端才有一条能判红的读数。空 = 旧格式，
    /// 当年没声明，不是「相隔 0 秒」。
    #[serde(default)]
    pub segments: Vec<SegmentStamp>,
    /// 出包时允许的跨段偏差，与 `segments` 成对出现。0 = 没声明。
    #[serde(default)]
    pub max_segment_skew_seconds: u64,
    /// 进化 bare 仓的完整历史 bundle。`None` = 这个包没带它（旧包，或出包时仓库
    /// 还没 seed / 打包失败），此时 `lossy_surfaces` 里必须点名这一格。
    #[serde(default)]
    pub evolution_bundle: Option<EvolutionBundleReport>,
    /// k3s server 写的最新 etcd 快照。`None` = 这个包没带（宿主没有快照目录，
    /// 或旧包），此时 `lossy_surfaces` 里必须点名这一格。控制面从快照重建是
    /// 站点级故障的第一步，所以「包里有没有它」要能从清单读出来。
    #[serde(default)]
    pub etcd_snapshot: Option<EtcdSnapshotReport>,
    /// Archived PostgreSQL WAL files copied into the package. `None` means
    /// the run was not configured to collect WAL, the archive was empty, or
    /// the object store was unreadable; the package then carries only the
    /// logical export and the `postgres_wal` lossy surface names it.
    #[serde(default)]
    pub postgres_wal: Option<WalArchiveReport>,
    /// Physical PostgreSQL base backup carried by this package. `None` when no
    /// basebackup has been shipped to the object store yet; the package then
    /// carries only logical export + WAL segments and names that loss.
    #[serde(default)]
    pub postgres_basebackup: Option<PgBasebackupReport>,
    /// Rebuild inputs for the control plane: the repository revision and image
    /// the delivery was rendered from, rather than an etcd copy in the package.
    #[serde(default)]
    pub control_plane: Option<ControlPlaneReport>,
    /// Rendered delivery manifests carried for control-plane recovery.
    #[serde(default)]
    pub rendered_manifests: Option<RenderedManifestReport>,
    /// The git mirror's published RPO reading when the bare repository wrote
    /// one for the push that this backup saw.
    #[serde(default)]
    pub git_mirror_lag: Option<GitMirrorLagReport>,
}

/// Mirror freshness reading written beside the bare repository: how long the
/// last mirrored push took and when it finished.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitMirrorLagReport {
    pub mirror_lag_seconds: u64,
    #[serde(default)]
    pub mirrored_at: Option<u64>,
}

/// 包内 etcd 快照的读数：名字、字节数与摘要，恢复端据此核包内实测。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EtcdSnapshotReport {
    pub name: String,
    pub bytes: u64,
    pub digest: String,
}

/// The archived WAL tree carried by this package plus the primary's archiver
/// readings at backup time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WalArchiveReport {
    pub files: u64,
    pub bytes: u64,
    pub newest_segment: String,
    #[serde(default)]
    pub current_wal_file: Option<String>,
    #[serde(default)]
    pub last_archived_wal: Option<String>,
    #[serde(default)]
    pub last_archived_time: Option<String>,
    #[serde(default)]
    pub failed_count: Option<i64>,
}

/// The physical base backup carried by this package: size, digest and the time
/// the uploader wrote it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PgBasebackupReport {
    pub bytes: u64,
    pub sha256: String,
    pub generated_at: String,
}

/// Control-plane rebuild record: revision + rendered input basis. Restore
/// checks the package revision against the image revision by ancestry, so the
/// control plane is rebuilt from the same source tree rather than a stale copy.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ControlPlaneReport {
    pub rebuild_rev: String,
    pub image_ref: String,
    pub basis: String,
}

/// The rendered delivery manifest carried by this package. Restoring the
/// control plane needs the exact object set the backup was taken against, not
/// only the revision string that produced it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RenderedManifestReport {
    pub bytes: u64,
    pub sha256: String,
}

/// 一段数据被取走的时刻。名字用段的身份（`postgres`／`qdrant`／`objects`／
/// `artifacts`），不用文件路径：恢复端按段名说「是哪两段相隔太久」。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SegmentStamp {
    pub name: String,
    pub at: String,
}

/// 进化 bare 仓以 git bundle 形式进包时的读数。
///
/// 没有这一段（旧包，或出包时仓库还没 seed / 打包失败）＝「这个包没带」；带了就
/// 必须能回答「带了多少、HEAD 在哪」，恢复端才能核包内实测并把它种回去。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EvolutionBundleReport {
    /// bundle 文件字节数；恢复端按它核包内实测。
    pub bytes: u64,
    /// bundle 记录的 ref 数（`git bundle list-heads`，不含 HEAD 那一行）。
    pub refs: u64,
    /// 出包时 bare 仓 HEAD 指向的符号引用（如 `refs/heads/main`）。
    pub head: String,
    /// HEAD 解引用后的提交。
    pub commit: String,
}

/// 一份有损面：命名 + 丢了什么 + 为什么可丢。
///
/// 三个字段都要有值，判据是「读了这一条，能不能回答『换机后少了什么、能不能
/// 接受』」。只写名字的条目等于把问题留给下一个人。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LossySurface {
    pub name: String,
    pub lost: String,
    pub acceptable_because: String,
    /// 换机之后这一面靠谁长回来。恢复端按它决定收尾那句要点谁的名：全部照列
    /// （nats / redis / meilisearch 每次恢复都缺席）会让那句话退化成每次都亮的
    /// 告警；全部不列则「对象层没带」与「什么都带回来了」又是同一句话。
    ///
    /// 老包没有这一格，缺省按 [`SurfaceRecovery::NeedsFollowUp`] 算——没声明的
    /// 面默认要人去看，宁可按错报也不静默放过。
    #[serde(default)]
    pub recovery: SurfaceRecovery,
}

/// 一份有损面换机后的去向。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceRecovery {
    /// 平台自己长回来：消费者重连、缓存重建、镜像重拉、从公开远端重取。
    SelfRebuilding,
    /// 得有人另外去做：从别的备份恢复、或按向导重新签发。
    #[default]
    NeedsFollowUp,
}

/// 备份配置。集群 CronJob 全部由 env 注入；测试直接构造。
pub struct BackupConfig {
    pub database_url: String,
    /// Qdrant HTTP 端点（快照 API 只在 REST 6333 上，gRPC 端口不行）。
    pub qdrant_http_url: String,
    pub backup_dir: PathBuf,
    /// cogneva-data-pvc 挂载根；对象子树按约定取其下 `storage/`。
    ///
    /// 「按约定」是因为这一侧只拿得到数据根：`providers.storage.options.base_path`
    /// 在应用进程的配置里，备份进程读不到。部署把对象放在独立的 SeaweedFS 卷时，
    /// 那一份由 [`Self::seaweedfs_dir`] 单独进包；两处都读不到时，由清单里的
    /// `objects` / `seaweedfs` 有损面分别点名。
    pub data_dir: PathBuf,
    /// 独立的 SeaweedFS 数据卷挂载点；对象与元数据不在 `data_dir/storage` 时
    /// 由这一份整树进包。
    pub seaweedfs_dir: Option<PathBuf>,
    /// 主数据根之外、也要取产物层的数据根，形如 `evolution=/var/lib/...`。
    ///
    /// 备份 Pod 把进化卷**只读**挂进来，并靠同节点亲和避开 RWO 跨节点 attach
    /// 失败。名字是清单里的身份，不能重复、不能叫 `app`（主根的名字）。
    pub extra_data_roots: Vec<(String, PathBuf)>,
    /// k3s server 的 etcd 快照目录（只读挂载）。`None` = 这次部署没有把它挂进来，
    /// 包里就不带快照，清单的 `etcd-snapshot` 有损面会点名。
    pub etcd_snapshot_dir: Option<PathBuf>,
    /// 保留几个包的**部署声明**（`COGNEVA_BACKUP_KEEP`，构造时 `unwrap_or(7)`）。
    ///
    /// 生效值每趟现算：[`effective_keep_count`] 读备份卷的容量和卷上现存包的实测
    /// 大小，按 [`cog_core::retention::items_that_fit`] 得到「这一卷装得下几个」。
    /// 这个声明只在量不到卷（statvfs 失败、卷上还没有包）时顶着。
    ///
    /// 7 只是声明的来历：2026-10-09…10-15 那七个包实测 42–195 MB、合计 788 MB，
    /// 而卷声明的默认是 10 GiB。声明本身不再是窗口的长度——窗口是卷装得下的包数，卷由
    /// 容量回路按实测占用抬高。
    pub keep_count: usize,
    /// Measured RPO in seconds (`COGNEVA_BACKUP_RPO_SECONDS`, 0 = unmeasured).
    /// When present retention keeps at least the packages covering this window
    /// plus one older drill point, bounded by what the volume can hold.
    pub rpo_seconds: u64,
    // db-column: backup_runs.run_deadline_seconds — not-a-bound — 运行开出时记下的期限（判「开着却没人收尾」用）
    /// 这一次运行开出来时的期限，随这一行落进账本的 `run_deadline_seconds`。
    ///
    /// 它**不是**判这一趟死活的判据：Job 的死活由存活探针按进展文件判，整趟跑了
    /// 多久不参与判定。它跟着这一行走，是因为一条开着却没人在跑的记录，只有拿
    /// **它自己被开出来时**的期限才判得了——用今天的旋钮去判昨天那一次是两回事。
    pub run_deadline_seconds: i32,
    /// 备份卷之外的第二个落点：每跑完一次，新包再往这里复制一份。
    ///
    /// **它换掉的是什么，写清楚**：备份卷是一块 local-path PV，删除 PVC、卷被
    /// 回收、`helm uninstall` 之后换个名字重装，都会让那个卷上的包一起消失。
    /// 复制到卷外的一条路径上，救的是这些；**不救宿主丢失**——同一台机器上的
    /// 另一条路径和备份卷在同一个故障域里，「跨路径」不等于「跨机器」。真正的
    /// 异地落点要跨机器或对象存储，需要凭证，不属于这个进程能自己闭合的事。
    ///
    /// `None` = 没有配置落点。这时不复制，演练侧也量不到副本，于是「备份卷之外
    /// 有没有一份」这件事会由规则报红，而不是悄悄当作已覆盖。
    pub offsite_dir: Option<PathBuf>,
    /// 进化 bare 仓的挂载点（`gitRemote` 那一卷）。`None` = 这次部署没有进化，
    /// 包里也就不可能有它的 bundle。
    ///
    /// 它不在数据根下，是一个独立的卷：`DATA_ROOT_SUBDIRS` 里 `git-remote` 那一行
    /// 的权威面就是它。已推的 rev 能从公开远端重取，未推的不能——那些才是进化
    /// 自己产出的状态，必须逐字进入包。
    pub git_remote_dir: Option<PathBuf>,
    /// Where a package written on somebody's request is put so it can be handed
    /// back to them. `None` = the nightly run, which nobody is waiting on.
    ///
    /// It is a copy, not a move: the backup directory's retention and the drill
    /// that opens the newest package there both keep working on the run's own
    /// output. Copies here are never pruned by the run -- the caller that asked
    /// for this package decides when it is done with it.
    pub publish_dir: Option<PathBuf>,
    /// Object-store prefix whose WAL archive objects are copied into the
    /// package. `None` means this deployment did not configure WAL collection.
    pub wal_archive_prefix: Option<String>,
    /// Object-store prefix of the physical PG basebackup to pull into the package.
    pub pg_basebackup_prefix: Option<String>,
    /// Object-store prefix where the finished package is uploaded for the
    /// worker-site local disk copy.
    pub object_prefix: Option<String>,
    /// Read the SeaweedFS object store through S3 instead of a mounted volume.
    pub seaweedfs_object_store: bool,
    pub namespace: String,
}

fn trimmed_env_path(raw: Option<&str>) -> Option<PathBuf> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn env_path(key: &str) -> Option<PathBuf> {
    trimmed_env_path(std::env::var(key).ok().as_deref())
}

fn env_path_or(key: &str, default: &str) -> PathBuf {
    env_path(key).unwrap_or_else(|| PathBuf::from(default))
}

fn parse_env_bool(
    key: &str,
    raw: Option<&str>,
    default: bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(default);
    };
    match raw.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" => Ok(true),
        "0" | "false" | "no" => Ok(false),
        _ => Err(format!("{key}={raw:?} is not a boolean (use 1/true/yes or 0/false/no)").into()),
    }
}

fn env_bool(key: &str, default: bool) -> Result<bool, Box<dyn std::error::Error>> {
    parse_env_bool(key, std::env::var(key).ok().as_deref(), default)
}

fn parsed_env_or<T>(
    key: &str,
    raw: Option<&str>,
    default: T,
) -> Result<T, Box<dyn std::error::Error>>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(default);
    };
    raw.parse::<T>()
        .map_err(|error| format!("{key}={raw:?} is invalid: {error}").into())
}

impl BackupConfig {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let database_url = std::env::var(cog_core::env::DATABASE_URL)
            .map_err(|_| "COGNEVA_DATABASE_URL is required for backup")?;
        let qdrant_http_url = std::env::var(QDRANT_HTTP_URL_ENV)
            .map_err(|_| "COGNEVA_QDRANT_HTTP_URL is required for backup")?;
        let keep_count = parsed_env_or(
            BACKUP_KEEP_ENV,
            std::env::var(BACKUP_KEEP_ENV).ok().as_deref(),
            7,
        )?;
        if keep_count == 0 {
            return Err(
                "COGNEVA_BACKUP_KEEP must be at least 1; zero would delete the new package too"
                    .into(),
            );
        }
        Ok(Self {
            database_url,
            qdrant_http_url,
            backup_dir: env_path_or(BACKUP_DIR_ENV, "/backups"),
            data_dir: PathBuf::from(cog_core::paths::data_dir()),
            seaweedfs_dir: env_path(cog_core::env::BACKUP_SEAWEEDFS_DIR),
            extra_data_roots: parse_extra_data_roots(
                BACKUP_EXTRA_DATA_ROOTS_ENV,
                std::env::var(BACKUP_EXTRA_DATA_ROOTS_ENV).ok(),
            )?,
            etcd_snapshot_dir: env_path(BACKUP_ETCD_SNAPSHOT_DIR_ENV),
            keep_count,
            rpo_seconds: parsed_env_or(
                cog_core::env::BACKUP_RPO_SECONDS,
                std::env::var(cog_core::env::BACKUP_RPO_SECONDS)
                    .ok()
                    .as_deref(),
                0,
            )?,
            run_deadline_seconds: parsed_env_or(
                BACKUP_RUN_DEADLINE_ENV,
                std::env::var(BACKUP_RUN_DEADLINE_ENV).ok().as_deref(),
                DEFAULT_RUN_DEADLINE_SECONDS,
            )?,
            offsite_dir: env_path(BACKUP_OFFSITE_DIR_ENV),
            git_remote_dir: env_path(cog_core::env::BACKUP_GIT_REMOTE_DIR),
            publish_dir: env_path(cog_core::env::BACKUP_PUBLISH_DIR),
            wal_archive_prefix: std::env::var(crate::pg_wal_archive::WAL_ARCHIVE_PREFIX_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_string()),
            pg_basebackup_prefix: std::env::var(crate::pg_wal_archive::PG_BASEBACKUP_PREFIX_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_string()),
            object_prefix: std::env::var(crate::pg_wal_archive::BACKUP_OBJECT_PREFIX_ENV)
                .ok()
                .filter(|v| !v.trim().is_empty())
                .map(|v| v.trim().to_string()),
            seaweedfs_object_store: env_bool(BACKUP_SEAWEEDFS_OBJECT_STORE_ENV, false)?,
            namespace: cog_core::topology::namespace(),
        })
    }

    /// 主根在前、追加根在后。顺序只影响清单的书写顺序，不影响身份。
    pub fn data_roots(&self) -> Vec<(String, PathBuf)> {
        let mut roots = vec![("app".to_string(), self.data_dir.clone())];
        roots.extend(self.extra_data_roots.iter().cloned());
        roots
    }
}

/// 解析 `name=path[,name=path]`。
///
/// 出包端与恢复端各读一个 env，名字只在这里各写一遍。
const BACKUP_EXTRA_DATA_ROOTS_ENV: &str = cog_core::env::BACKUP_EXTRA_DATA_ROOTS;
/// 备份 Pod 里 etcd 快照目录的挂载点（宿主 k3s server 的数据目录，只读）。
const BACKUP_ETCD_SNAPSHOT_DIR_ENV: &str = cog_core::env::BACKUP_ETCD_SNAPSHOT_DIR;
/// 恢复端把包内快照写回的目录；不设就只告警（控制面快照由宿主自己恢复）。
const RESTORE_ETCD_SNAPSHOT_DIR_ENV: &str = "COGNEVA_RESTORE_ETCD_SNAPSHOT_DIR";
const RESTORE_SEAWEEDFS_DIR_ENV: &str = "COGNEVA_RESTORE_SEAWEEDFS_DIR";
/// When set, the backup reads the SeaweedFS object store through the S3 API
/// instead of mounting the volume; restore writes the package tree back the
/// same way. This keeps a backup pod on a node that holds the application
/// volumes and delegates object transport to the shared object store.
pub const BACKUP_SEAWEEDFS_OBJECT_STORE_ENV: &str = "COGNEVA_BACKUP_SEAWEEDFS_OBJECT_STORE";
/// Restore-side counterpart: recreate SeaweedFS objects through S3 instead of
/// writing into a mounted volume.
pub const RESTORE_SEAWEEDFS_OBJECT_STORE_ENV: &str = "COGNEVA_RESTORE_SEAWEEDFS_OBJECT_STORE";
/// Ask a drill to pull the latest package from the shared object store before
/// verifying it; used where the drill has no persistent local package volume.
pub const BACKUP_DRILL_FETCH_OBJECT_ENV: &str = "COGNEVA_BACKUP_DRILL_FETCH_OBJECT";
/// Object-store namespaces owned by backup machinery itself; the application
/// object backup must not recurse into them.
pub(crate) const OBJECT_STORE_INTERNAL_PREFIXES: &[&str] =
    &["pg-wal/", "pg-basebackup/", "backup-packages/"];
const RESTORE_EXTRA_DATA_ROOTS_ENV: &str = "COGNEVA_RESTORE_EXTRA_DATA_ROOTS";

/// 备份与恢复各读一个 env（[`BACKUP_EXTRA_DATA_ROOTS_ENV`] /
/// [`RESTORE_EXTRA_DATA_ROOTS_ENV`]），形状同一条：恢复端面对的是一个包里已经
/// 写下的根名，能不能给出目标路径是另一件事，所以两份表必须用同一个口径解析——
/// 两份各写一遍解析只会在某一天分叉。`var` 只用于让错误点名是哪一份表坏了。
///
/// 坏掉的条目让整次运行**失败**，不跳过：少一个数据根而包照样「成功」，正是换机后
/// 才发现某一份状态从没进过包的形状。空表 = 没有追加根，是合法值。
fn parse_extra_data_roots(
    var: &str,
    raw: Option<String>,
) -> Result<Vec<(String, PathBuf)>, Box<dyn std::error::Error>> {
    let Some(raw) = raw else {
        return Ok(Vec::new());
    };
    let mut roots: Vec<(String, PathBuf)> = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (name, path) = part
            .split_once('=')
            .ok_or_else(|| format!("{var}: {part:?} 不是 name=path"))?;
        let name = name.trim();
        let path = path.trim();
        if name.is_empty() || path.is_empty() {
            return Err(format!("{var}: {part:?} 的 name 或 path 为空").into());
        }
        if name == "app" {
            return Err(format!("{var}: `app` 是主数据根的名字，不能重复").into());
        }
        if !is_plain_file_name(name) {
            return Err(format!(
                "{var}: root name {name:?} must be one plain path segment (it becomes a directory in the package)"
            )
            .into());
        }
        if roots.iter().any(|(n, _)| n == name) {
            return Err(format!("{var}: 根名 {name:?} 重复").into());
        }
        roots.push((name.to_string(), PathBuf::from(path)));
    }
    Ok(roots)
}

pub fn package_name(at: chrono::DateTime<Utc>) -> String {
    format!(
        "{PACKAGE_PREFIX}{}{PACKAGE_SUFFIX}",
        at.format(TIMESTAMP_FORMAT)
    )
}

/// 表名只许小写字母/数字/下划线——标识符要拼进 COPY/TRUNCATE 语句，
/// 白名单校验挡住畸形包里的注入面。
/// One path segment that stays inside its parent directory. Manifest-supplied
/// names (etcd snapshot, etc.) are checked before any join or restore write.
fn is_plain_file_name(name: &str) -> bool {
    let components: Vec<_> = std::path::Path::new(name).components().collect();
    matches!(components.as_slice(), [std::path::Component::Normal(_)])
}

fn validate_table_name(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(format!("unsafe table name in package: {name:?}").into());
    }
    Ok(())
}

/// Columns the package's own header names, in the order the rows carry them.
///
/// `COPY ... FROM STDIN WITH (HEADER true)` skips the header row and then maps
/// the remaining values **by position**, not by name. A package written before
/// a column was added therefore fails against today's schema with
/// `missing data for column "..."` -- which rejects every package older than
/// the newest column, the ordinary case for a restore. Naming the columns the
/// package carries inserts exactly what it has and lets the newer columns take
/// their defaults.
fn csv_columns(header: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let columns: Vec<String> = header
        .trim_end_matches(['\r', '\n'])
        .split(',')
        .map(|column| column.trim_matches('"').to_string())
        .collect();
    for (index, column) in columns.iter().enumerate() {
        // 表头来自包内文件，是外部输入：先按普通标识符白名单判，
        // 不合格就不回显原文（错误信息会进 backup_drills.error 并随备份保存）。
        let mut chars = column.chars();
        let starts_well = matches!(chars.next(), Some(c) if c.is_ascii_lowercase() || c == '_');
        let rest_well = chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
        if !starts_well || !rest_well {
            return Err(
                format!("column {index} of the package header is not a plain identifier").into(),
            );
        }
        if columns[..index].contains(column) {
            return Err(format!("column {index} of the package header is duplicated").into());
        }
    }
    Ok(columns)
}

/// 包里有、当前 schema 里已经没有的列。
///
/// 这类列的数据恢复时无处可放：显式点名会被 Postgres 判未知列，而不点名
/// （按位置对齐）会静默把值错位到别的列上——两种都不能接受。恢复因此要
/// 拒绝整包并把名字报出来，由人决定是找回旧 schema 还是放弃那段数据；
/// 悄悄少恢复一列的话，行数比对完全看不出来。
fn columns_without_a_home<'a>(package: &'a [String], current: &[String]) -> Vec<&'a String> {
    package
        .iter()
        .filter(|column| !current.contains(*column))
        .collect()
}

/// 包里有、当前 schema 里已经没有的表。
///
/// 迁移可以删表，而保留窗口里的包会跨过那一次迁移。删掉的表在新结构里没有名字，
/// 它的行恢复时无处可放；但**拒绝整包**同样不行——同一个包里其余的表此刻正是
/// 要恢复的那批数据，为一张已经作废的表把它们一起退回去，等于让一次删表把整个
/// 保留窗口变成「不可恢复」。所以跳过它们，把名字带回去记账：沉默地跳过是另一
/// 种谎，装回来的表数与行数会全部显得与清单一致。
fn tables_without_a_home<'a>(package: &'a [String], current: &[String]) -> Vec<&'a String> {
    package
        .iter()
        .filter(|table| !current.contains(*table))
        .collect()
}

/// 包内表之间的外键边，形状是 `(子表, 父表)`。
///
/// 只取**两端都在包里**的边。父表不在包里时，它的行在这个库里本来就有（TRUNCATE
/// CASCADE 已经把它们带走过一次，剩下的就是装完再核的事），或者这张子表根本装不
/// 回去——那是外键自己会报的错，不在这里提前判一个猜出来的结论。
async fn foreign_key_edges(
    pool: &PgPool,
    tables: &[String],
) -> Result<Vec<(String, String)>, Box<dyn std::error::Error>> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT child.relname::text, parent.relname::text \
         FROM pg_constraint c \
         JOIN pg_class child ON child.oid = c.conrelid \
         JOIN pg_class parent ON parent.oid = c.confrelid \
         JOIN pg_namespace n ON n.oid = child.relnamespace \
         WHERE c.contype = 'f' AND n.nspname = 'public' \
           AND child.relname = ANY($1) AND parent.relname = ANY($1)",
    )
    .bind(tables)
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// 按外键依赖排装载顺序：被引用的表先装，同层按名字排。
///
/// 一个表能装进去的条件是它的父表都已经装好。同层按名字排是为了让同一个包每次都
/// 走同一条路——顺序不稳定时，一次装不上的位置会随运行漂，读日志的人分不清「这次
/// 与上次是不是同一个问题」。
///
/// 成环时返回环上剩下的那些表：环里任何顺序都会被外键挡住，说得出是哪几张表，比
/// 只说「装失败」有用。只有受限角色那条路会遇到它——超权那条路关掉了外键检查。
fn load_order(tables: &[String], edges: &[(String, String)]) -> Result<Vec<String>, Vec<String>> {
    use std::collections::{BTreeMap, BTreeSet};

    let in_package: BTreeSet<&str> = tables.iter().map(|table| table.as_str()).collect();
    let mut waiting_on: BTreeMap<&str, BTreeSet<&str>> = in_package
        .iter()
        .map(|table| (*table, BTreeSet::new()))
        .collect();
    for (child, parent) in edges {
        // 只等**这个包里也有**的父表：不在包里的父表要么本来就在库里（它的行
        // 不归这一趟装），要么这张子表根本装不进去——那是外键自己会报的错。
        if !in_package.contains(parent.as_str()) {
            continue;
        }
        if let Some(parents) = waiting_on.get_mut(child.as_str()) {
            parents.insert(parent.as_str());
        }
    }

    let mut order = Vec::with_capacity(tables.len());
    let mut remaining: BTreeSet<&str> = tables.iter().map(|table| table.as_str()).collect();
    loop {
        let ready: Vec<&str> = remaining
            .iter()
            .copied()
            .filter(|table| {
                waiting_on
                    .get(table)
                    .map(|parents| parents.is_empty())
                    .unwrap_or(true)
            })
            .collect();
        if ready.is_empty() {
            break;
        }
        for table in ready {
            order.push(table.to_string());
            remaining.remove(table);
            for parents in waiting_on.values_mut() {
                parents.remove(table);
            }
        }
    }

    if remaining.is_empty() {
        Ok(order)
    } else {
        Err(remaining.into_iter().map(str::to_string).collect())
    }
}

/// 包里的列中，目标表接受写入的那些：生成列由目标自己算，不在这份名单里。
/// `SELECT setval('name', …)` 里那个序列名。认不出返回 `None`，调用方按原样执行。
///
/// 只认导出端自己写的那种形状（`setval('{seq}', {last_value}, {is_called})`）；
/// 认不出就不猜——猜错的代价是把一句无关的 SQL 当成序列语句跳过。
fn sequence_named_in_setval(line: &str) -> Option<&str> {
    let start = line.find("setval('")? + "setval('".len();
    let rest = &line[start..];
    let end = rest.find('\'')?;
    let name = &rest[..end];
    (!name.is_empty()).then_some(name)
}

fn writable_columns<'a>(package: &'a [String], computed: &[String]) -> Vec<&'a String> {
    package
        .iter()
        .filter(|column| !computed.iter().any(|c| c == *column))
        .collect()
}

/// 把包内这一张表的 CSV 按块直送进 `target`，列由包自己的表头点名。
///
/// 分块流式灌入：整表读进内存会在大表上把容器打 OOM
/// （metrics 类表 CSV 可达数百 MB 并随时间增长）。
async fn copy_package_table_into(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    target: &str,
    path: &Path,
    columns: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let mut file = std::fs::File::open(path)?;
    let mut copy_in = tx
        .copy_in_raw(&copy_from_statement(target, columns))
        .await?;
    use std::io::Read;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        copy_in.send(buf[..n].to_vec()).await?;
        // 同导出：这一块进去了就是一拍。灌一张几百万行的表可以跑很久，但只要还在
        // 往里送，它就不是「停住」。
        cog_core::progress::beat(DATA_PROGRESS_TASK);
    }
    copy_in.finish().await?;
    Ok(())
}

fn copy_from_statement(table: &str, columns: &[String]) -> String {
    let list: Vec<String> = columns.iter().map(|c| format!("\"{c}\"")).collect();
    format!(
        "COPY \"{table}\" ({}) FROM STDIN WITH (FORMAT csv, HEADER true)",
        list.join(", ")
    )
}

/// The columns a package may carry: everything the table stores itself.
///
/// A generated column is refused by `COPY ... FROM STDIN` the moment it is
/// named — `Generated columns cannot be used in COPY.` — so a package that
/// carries one is a package of a whole table that cannot be restored. The value
/// is not lost by leaving it out: PostgreSQL computes it from the other columns
/// on every insert. The header and the rows are written from this same list, so
/// naming the columns on one side and the other stays one decision.
const MOVABLE_COLUMNS_SQL: &str = "SELECT column_name::text FROM information_schema.columns \
     WHERE table_schema = 'public' AND table_name = $1 \
       AND (is_generated IS NULL OR is_generated = 'NEVER') \
     ORDER BY ordinal_position";

/// The columns a table computes rather than stores, which a restore cannot name.
const GENERATED_COLUMNS_SQL: &str = "SELECT column_name::text FROM information_schema.columns \
     WHERE table_schema = 'public' AND table_name = $1 AND is_generated = 'ALWAYS'";

fn copy_to_statement(table: &str, columns: &[String]) -> String {
    let list: Vec<String> = columns.iter().map(|c| format!("\"{c}\"")).collect();
    format!(
        "COPY (SELECT {} FROM \"{table}\") TO STDOUT WITH (FORMAT csv, HEADER true)",
        list.join(", ")
    )
}

/// 运行时发现表清单：新表随迁移自动进备份，不维护手工列表。
pub async fn discover_tables(pool: &PgPool) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let tables: Vec<String> = sqlx::query_scalar(DISCOVER_TABLES_SQL)
        .fetch_all(pool)
        .await?;
    Ok(tables)
}

/// PG 逻辑导出：逐表 COPY TO CSV + 全部序列的 setval 语句。
/// 运行中实例的数据目录文件级拷贝不保证一致，逻辑导出是唯一安全形态。
/// 导出一律用 COPY (SELECT …) 形式：PG 不允许 COPY <分区父表> TO，
/// 而 SELECT 形式对普通表与分区父表都成立。列名逐个点出而不是 `SELECT *`：
/// 生成列进得了包、却进不了 `COPY FROM`，一个包只要带上它就整表恢复不了。
pub async fn backup_postgres(
    pool: &PgPool,
    out_dir: &Path,
) -> Result<PostgresReport, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(out_dir)?;
    // 逐表 COPY 只有在同一个一致性快照里才是一份数据：默认 READ COMMITTED
    // 下每张表各看各的时刻，导出期间提交的事务会让包里的表互相矛盾。
    // 表清单也在这条事务里取，避免发现表之后又冒出新表。
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    // 从这一刻起，对面还在执行就是证据：导出最先的几十分钟常常花在服务端把查询跑完上，
    // 那一整段我们这侧一个字节都没读到。
    let _peer = backend_pid(&mut tx).await.map(|pid| watch_peer(pool, pid));

    let tables: Vec<String> = sqlx::query_scalar(DISCOVER_TABLES_SQL)
        .fetch_all(&mut *tx)
        .await?;
    let mut report = PostgresReport {
        tables: Vec::with_capacity(tables.len()),
        sequences: 0,
        large_objects: Vec::new(),
    };

    for table in &tables {
        validate_table_name(table)?;
        let rows: i64 = sqlx::query_scalar(&cog_core::sql::relation_rows_sql(table))
            .fetch_one(&mut *tx)
            .await?;
        let path = out_dir.join(format!("public.{table}.csv"));
        // 只搬表自己存的列：生成列在这里点名会在恢复时被 Postgres 拒掉，
        // 而它的值是别的列算出来的，不搬不丢信息。
        let movable: Vec<String> = sqlx::query_scalar(MOVABLE_COLUMNS_SQL)
            .bind(table)
            .fetch_all(&mut *tx)
            .await?;
        let mut file = std::fs::File::create(&path)?;
        let mut copy_out = tx.copy_out_raw(&copy_to_statement(table, &movable)).await?;
        use futures::StreamExt;
        use std::io::Write;
        while let Some(chunk) = copy_out.next().await {
            file.write_all(&chunk?)?;
            // 一块就是一段工作量：大表要导很久，而「导了很久」与「导不动了」必须在
            // 读数面上分得开，否则判停只剩按时间杀这一条路。
            cog_core::progress::beat(DATA_PROGRESS_TASK);
        }
        drop(copy_out);
        report.tables.push(TableReport {
            name: table.clone(),
            rows,
        });
    }

    // 序列不属于任何表的数据行，TRUNCATE RESTART IDENTITY 会清零，
    // 必须单独导出当前值，恢复时 setval 回位。
    let sequences: Vec<String> = sqlx::query_scalar(
        "SELECT sequencename::text FROM pg_sequences WHERE schemaname = 'public' \
         ORDER BY sequencename",
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut sql = String::new();
    for seq in &sequences {
        validate_table_name(seq)?;
        let (last_value, is_called): (i64, bool) =
            sqlx::query_as(&format!("SELECT last_value, is_called FROM \"{seq}\""))
                .fetch_one(&mut *tx)
                .await?;
        sql.push_str(&format!(
            "SELECT setval('{seq}', {last_value}, {is_called});\n"
        ));
    }
    std::fs::write(out_dir.join(SEQUENCES_FILE), &sql)?;
    report.sequences = sequences.len();
    // 正文段：同一个 REPEATABLE READ 快照里读，与那些引用它的表行是同一刻的样子。
    let lo_dir = out_dir.join(LARGE_OBJECTS_DIR);
    // `oid` 这一列的类型是 OID，不是 INT8：sqlx 不会把它解成 `i64`（真库上
    // `mismatched types ... INT8 vs OID`，2026-11-24 实测），所以在 SQL 里转一次。
    let oids: Vec<i64> =
        sqlx::query_scalar("SELECT oid::bigint FROM pg_largeobject_metadata ORDER BY oid")
            .fetch_all(&mut *tx)
            .await?;
    if !oids.is_empty() {
        std::fs::create_dir_all(&lo_dir)?;
    }
    for oid in oids {
        let oid = oid as u32;
        let path = lo_dir.join(format!("{oid}.bin"));
        let mut file = std::fs::File::create(&path)?;
        let mut offset: i64 = 0;
        loop {
            let chunk: Vec<u8> = sqlx::query_scalar(
                "SELECT COALESCE(substring(lo_get($1::oid, $2::bigint, $3::int) from 1), ''::bytea)",
            )
            .bind(oid as i64)
            .bind(offset)
            .bind(BODY_EXPORT_CHUNK)
            .fetch_one(&mut *tx)
            .await?;
            if chunk.is_empty() {
                break;
            }
            use std::io::Write;
            file.write_all(&chunk)?;
            offset += chunk.len() as i64;
            cog_core::progress::beat(DATA_PROGRESS_TASK);
        }
        report.large_objects.push(LargeObjectReport {
            oid,
            bytes: offset as u64,
        });
    }
    // 出错时 tx 在 drop 时回滚；成功路径显式提交，把快照释放掉。
    tx.commit().await?;
    Ok(report)
}

/// 恢复做了什么。
///
/// `tables` 是装回去的表；`recomputed` 是包里有值、装载时却由目标自己算回来的
/// 列，记作 `表.列`；`tables_without_a_home` 是包里有、当前 schema 已经没有的
/// 表。后两者都不进成败判决——生成列的值由同一行的其它列算出，不搬不丢数据；
/// 被迁移删掉的表在新结构里没有任何读者——但都必须被写下来：生成表达式一旦改动，
/// 旧包会被装成「当时不曾有过」的值，而表数、行数、源库比对三项全都照旧是全绿；
/// 被跳过的表同理，若不留名字，一次删表会让旧包读起来像「完整恢复了」。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub tables: Vec<String>,
    pub recomputed: Vec<String>,
    pub tables_without_a_home: Vec<String>,
    /// 包里的 `setval` 指向、而目标结构已经没有的序列。它们与被跳过的表是同一件事
    /// 的两种落点：表没了，它的序列也一起被迁移删掉；包里的 `sequences.sql` 却还
    /// 按旧导出点名它。跳过它必须留名字——静默跳过会让「装回去的序列数」看起来与
    /// 清单一致，而实际上少的那一条正是被删表的自增计数器。
    pub sequences_without_a_home: Vec<String>,
    /// 装回去的正文段。空 = 包里这一段本来就没有（旧包），不是「装失败了」。
    pub large_objects: Vec<LargeObjectReport>,
}

/// PG 恢复：整包表一次性 TRUNCATE ... RESTART IDENTITY CASCADE，
/// 同一事务内逐表 COPY FROM，最后序列归位。
/// 目标必须是跑完迁移的库（fresh install 天然是）。
///
/// 装载顺序与外键检查有两种走法，按**连接的角色**选，不按部署形态选：
///
/// * 角色有超级用户位（`session_replication_role` 只有它能改）：关掉触发器（含
///   外键）一次装完。这是快的那条，与装载顺序无关，代价是它要求调用方手里有一个
///   超权连接——恢复与演练因此过去都只能用实例超级用户跑。
/// * 角色没有超级用户位：外键检查开着，**按依赖顺序装**（被引用的表先装），
///   同层按名字排。慢一点，但一个只拿了「建库 + 建表」权限的角色就能把整包装回去
///   ——演练与换机恢复于是不必再借那个位。
///
/// 两条走法装出来的数据一样：顺序只决定外键检查能不能过，不决定装进去什么。
pub async fn restore_postgres(
    pool: &PgPool,
    pkg_pg_dir: &Path,
) -> Result<RestoreReport, Box<dyn std::error::Error>> {
    let mut tables = Vec::new();
    let mut recomputed = Vec::new();
    // 正文段先建回去：表行里存的就是这些 oid，先有字节再有引用，中途失败时不会
    // 留下「行指着一段不存在的正文」的半成品。
    let large_objects = restore_large_objects(pool, &pkg_pg_dir.join(LARGE_OBJECTS_DIR)).await?;
    for entry in std::fs::read_dir(pkg_pg_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix("public.") {
            if let Some(table) = rest.strip_suffix(".csv") {
                validate_table_name(table)?;
                tables.push(table.to_string());
            }
        }
    }
    tables.sort_unstable();

    // 包里这批表在当前 schema 里还剩几张：一次删表的迁移会把保留窗口里的旧包
    // 推到「装不回去」的那一侧，而它丢掉的只是已经没人读的那张表。整包拒绝等于
    // 让那一次迁移顺手作废整个窗口，所以按名字跳过并带回去记账；名字是必须的，
    // 否则跳过之后表数与行数会与清单完全一致，读起来像一份完整的恢复。
    let current_tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c \
         JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname = ANY($1)",
    )
    .bind(&tables)
    .fetch_all(pool)
    .await?;
    let tables_without_a_home: Vec<String> = tables_without_a_home(&tables, &current_tables)
        .into_iter()
        .cloned()
        .collect();
    if !tables_without_a_home.is_empty() {
        tracing::warn!(
            tables = %tables_without_a_home.join(","),
            "restore: package carries tables the current schema no longer has; their rows are not restored"
        );
        tables.retain(|table| !tables_without_a_home.contains(table));
    }

    if !tables.is_empty() {
        // 这一趟怎么装由**这条连接的角色**决定，与配置里写的是哪种部署形态无关：
        // 同一个 DSN 换一个角色，走的就是另一条路。
        let is_superuser: bool = sqlx::query_scalar("SELECT current_setting('is_superuser')::bool")
            .fetch_one(pool)
            .await?;
        let mut load = tables.clone();
        let mut tx = pool.begin().await?;
        let mut disabled_triggers: Vec<(String, String)> = Vec::new();
        // 同导出：`COPY … FROM STDIN` 在最后等服务端把这一张表收完，那一段我们这侧
        // 没有一块数据可搬，只有对面那条后端仍然 active 这一条证据。
        let _peer = backend_pid(&mut tx).await.map(|pid| watch_peer(pool, pid));
        if is_superuser {
            sqlx::query("SET LOCAL session_replication_role = 'replica'")
                .execute(&mut *tx)
                .await?;
        } else {
            let edges = foreign_key_edges(pool, &tables).await?;
            load = load_order(&tables, &edges).map_err(|cycle| {
                format!(
                    "恢复用的角色没有超级用户位，只能按依赖顺序装载，而外键在 {} 上成环：\
                     环上任何一种顺序都会被外键挡住；换一个能改 session_replication_role 的角色跑这一趟",
                    cycle.join("、")
                )
            })?;
            // 非超权角色不能 SET session_replication_role，但迁移建出来的表属于
            // 当前角色时，表上的用户触发器可以在这一笔事务里临时关掉再开回来：
            // 触发器是写端每行同步维护派生表/账本缓存的，逐行跑在整库灌数据上
            // 会把一次恢复拖成几十分钟，中途任何一次主库切换都会把它打断。
            // 权限不够（表不归当前角色）时退回逐表触发的老路，不把恢复判失败。
            let triggers: Vec<(String, String)> = sqlx::query_as(
                "SELECT c.relname::text, t.tgname::text \
                   FROM pg_trigger t \
                   JOIN pg_class c ON c.oid = t.tgrelid \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                  WHERE NOT t.tgisinternal \
                    AND n.nspname = 'public' \
                    AND c.relowner = (SELECT oid FROM pg_roles WHERE rolname = current_user) \
                  ORDER BY c.relname, t.tgname",
            )
            .fetch_all(&mut *tx)
            .await?;
            for (table, trigger) in triggers {
                let quote = |name: &str| name.replace('"', "\"\"");
                let stmt = format!(
                    "ALTER TABLE public.\"{}\" DISABLE TRIGGER \"{}\"",
                    quote(&table),
                    quote(&trigger)
                );
                sqlx::query(&stmt).execute(&mut *tx).await?;
                disabled_triggers.push((table, trigger));
            }
            tracing::info!(
                tables = load.len(),
                disabled_triggers = disabled_triggers.len(),
                "restore: 连接的角色没有超级用户位，按依赖顺序装载，外键检查开着；用户触发器在装载期关闭"
            );
        }
        // NOT VALID 约束是「旧数据里可能有不合新规则的，只对新写入收口」的明示：
        // 生产库上它今天确实放着不合规的历史行。整库恢复装的是同一批历史行，
        // 装载时若照常强制这条约束，旧包会永远装不回去（演练就是这样红的）。
        // 装载期间把这类约束摘下来，读完原样按 NOT VALID 装回去：历史行照旧
        // 放行，之后的新写入仍受约束管。
        let not_valid_constraints: Vec<(String, String, String)> = if is_superuser {
            sqlx::query_as(
                "SELECT c.relname::text, con.conname::text, pg_get_constraintdef(con.oid) \
                   FROM pg_constraint con \
                   JOIN pg_class c ON c.oid = con.conrelid \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                  WHERE NOT con.convalidated \
                    AND con.contype IN ('c', 'f') \
                    AND n.nspname = 'public' \
                  ORDER BY c.relname, con.conname",
            )
            .fetch_all(&mut *tx)
            .await?
        } else {
            sqlx::query_as(
                "SELECT c.relname::text, con.conname::text, pg_get_constraintdef(con.oid) \
                   FROM pg_constraint con \
                   JOIN pg_class c ON c.oid = con.conrelid \
                   JOIN pg_namespace n ON n.oid = c.relnamespace \
                  WHERE NOT con.convalidated \
                    AND con.contype IN ('c', 'f') \
                    AND n.nspname = 'public' \
                    AND c.relowner = (SELECT oid FROM pg_roles WHERE rolname = current_user) \
                  ORDER BY c.relname, con.conname",
            )
            .fetch_all(&mut *tx)
            .await?
        };
        for (table, name, _definition) in &not_valid_constraints {
            let quote = |name: &str| name.replace('"', "\"\"");
            let stmt = format!(
                "ALTER TABLE public.\"{}\" DROP CONSTRAINT \"{}\"",
                quote(table),
                quote(name)
            );
            sqlx::query(&stmt).execute(&mut *tx).await?;
        }
        if !not_valid_constraints.is_empty() {
            tracing::info!(
                constraints = not_valid_constraints.len(),
                "restore: NOT VALID constraints are detached during the load and re-added NOT VALID after"
            );
        }
        sqlx::query(&truncate_statement(&tables))
            .execute(&mut *tx)
            .await?;
        // 装的是 `load` 不是 `tables`：超权那条路两者相同，受限角色那条路里面是
        // 排好依赖的顺序。报告里仍然给 `tables`（包里有哪几张），顺序不是它的答案。
        for table in &load {
            // 分块流式灌入：整表读进内存会在大表上把容器打 OOM
            // （metrics 类表 CSV 可达数百 MB 并随时间增长）。
            let path = pkg_pg_dir.join(format!("public.{table}.csv"));
            let columns = csv_columns(&{
                use std::io::BufRead;
                let mut header = String::new();
                std::io::BufReader::new(std::fs::File::open(&path)?).read_line(&mut header)?;
                header
            })?;
            let current: Vec<String> = sqlx::query_scalar(
                "SELECT column_name::text FROM information_schema.columns \
                 WHERE table_schema = 'public' AND table_name = $1",
            )
            .bind(table)
            .fetch_all(&mut *tx)
            .await?;
            let vanished = columns_without_a_home(&columns, &current);
            if !vanished.is_empty() {
                return Err(format!(
                    "package for {table} carries columns the current schema no longer has: {}",
                    vanished
                        .iter()
                        .map(|c| c.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
                .into());
            }
            // 生成列在包里有、在目标表里也有，`columns_without_a_home` 因此判它
            // 「有家」；但它的家不接受外人：`COPY FROM` 一点名就整表失败。包是旧
            // 导出写的（那时导出还带 `SELECT *`），而这类列的值由同行其它列算出，
            // 不搬并不丢数据：把包按原样灌进一张 `LIKE` 目标表的临时表（`LIKE`
            // 默认不复制生成表达式，生成列在那里退化成普通列），再把非生成列搬进
            // 目标表。直接 COPY 会少一遍写入，但那份 CSV 的行里夹着生成列的值，
            // 按块直送的形状改不动它——拒绝整包则等于让保留窗口里的每一份旧包都
            // 不可恢复。
            let computed: Vec<String> = sqlx::query_scalar(GENERATED_COLUMNS_SQL)
                .bind(table)
                .fetch_all(&mut *tx)
                .await?;
            let writable = writable_columns(&columns, &computed);
            if writable.len() == columns.len() {
                copy_package_table_into(&mut tx, table, &path, &columns).await?;
            } else {
                recomputed.extend(
                    computed
                        .iter()
                        .filter(|column| columns.iter().any(|c| c == *column))
                        .map(|column| format!("{table}.{column}")),
                );
                // 临时表固定名字足够：逐表用、用完即丢，同一时刻只有一张。
                const STAGING: &str = "_drill_stage";
                sqlx::query(&format!(
                    "CREATE TEMP TABLE \"{STAGING}\" (LIKE public.\"{table}\")"
                ))
                .execute(&mut *tx)
                .await?;
                copy_package_table_into(&mut tx, STAGING, &path, &columns).await?;
                let list: Vec<String> = writable.iter().map(|c| format!("\"{c}\"")).collect();
                // `OVERRIDING SYSTEM VALUE` 保住 identity 列的包内取值；没有
                // identity 的表上它也合法。
                sqlx::query(&format!(
                    "INSERT INTO public.\"{table}\" ({list}) OVERRIDING SYSTEM VALUE \
                     SELECT {list} FROM \"{STAGING}\"",
                    list = list.join(", ")
                ))
                .execute(&mut *tx)
                .await?;
                sqlx::query(&format!("DROP TABLE \"{STAGING}\""))
                    .execute(&mut *tx)
                    .await?;
            }
        }
        for (table, name, definition) in not_valid_constraints.into_iter() {
            let quote = |name: &str| name.replace('"', "\"\"");
            let suffix = if definition
                .trim_end()
                .to_ascii_uppercase()
                .ends_with("NOT VALID")
            {
                ""
            } else {
                " NOT VALID"
            };
            let stmt = format!(
                "ALTER TABLE public.\"{}\" ADD CONSTRAINT \"{}\" {}{}",
                quote(&table),
                quote(&name),
                definition,
                suffix
            );
            sqlx::query(&stmt).execute(&mut *tx).await?;
        }
        for (table, trigger) in disabled_triggers.into_iter().rev() {
            let quote = |name: &str| name.replace('"', "\"\"");
            let stmt = format!(
                "ALTER TABLE public.\"{}\" ENABLE TRIGGER \"{}\"",
                quote(&table),
                quote(&trigger)
            );
            sqlx::query(&stmt).execute(&mut *tx).await?;
        }
        tx.commit().await?;
    }

    let seq_path = pkg_pg_dir.join(SEQUENCES_FILE);
    let mut sequences_without_a_home = Vec::new();
    if seq_path.exists() {
        let sql = std::fs::read_to_string(seq_path)?;
        // 序列跟着表一起被迁移删掉，而 `sequences.sql` 是按出包那一刻的
        // `pg_sequences` 写的：里面还留着已删表的自增计数器。整句执行会在
        // 「关系不存在」上失败，把整个包判成不可恢复——它丢掉的只是一条已经没有
        // 列在用的计数器。所以先问目标哪些序列还在，再只跑活着的那些。
        let mut names = Vec::new();
        for line in sql.lines().filter(|l| !l.trim().is_empty()) {
            if let Some(name) = sequence_named_in_setval(line) {
                names.push(name.to_string());
            }
        }
        let living: Vec<String> = if names.is_empty() {
            Vec::new()
        } else {
            sqlx::query_scalar(
                "SELECT c.relname::text FROM pg_class c \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = 'public' AND c.relkind = 'S' AND c.relname = ANY($1)",
            )
            .bind(&names)
            .fetch_all(pool)
            .await?
        };
        for line in sql.lines().filter(|l| !l.trim().is_empty()) {
            match sequence_named_in_setval(line) {
                Some(name) if !living.iter().any(|l| l == name) => {
                    sequences_without_a_home.push(name.to_string());
                }
                _ => {
                    sqlx::query(line).execute(pool).await?;
                }
            }
        }
        if !sequences_without_a_home.is_empty() {
            tracing::warn!(
                sequences = %sequences_without_a_home.join(","),
                "restore: package carries sequences the current schema no longer has; their values are not restored"
            );
        }
    }
    Ok(RestoreReport {
        tables,
        recomputed,
        tables_without_a_home,
        sequences_without_a_home,
        large_objects,
    })
}

/// 把包里的正文段按原 oid 建回目标库。
///
/// 先丢后建：目标里若已经有同一个 oid，`lo_create(oid)` 会失败，而这一趟的语义
/// 是「把目标做成包里那一刻的样子」——同名的那一段本来就该被包里那份取代。
///
/// 包里有 `pg/largeobjects/` 而这一段读不出来，就是错：正文不是可以悄悄少掉的
/// 装饰，少了它的表行还指着那个 oid，读的人拿到的是「有引用、没有字节」。
pub async fn restore_large_objects(
    pool: &PgPool,
    dir: &Path,
) -> Result<Vec<LargeObjectReport>, Box<dyn std::error::Error>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut oids: Vec<u32> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(oid) = name
            .strip_suffix(".bin")
            .and_then(|s| s.parse::<u32>().ok())
        {
            oids.push(oid);
        }
    }
    oids.sort_unstable();
    let mut out = Vec::with_capacity(oids.len());
    for oid in oids {
        let bytes = std::fs::read(dir.join(format!("{oid}.bin")))?;
        let mut tx = pool.begin().await?;
        sqlx::query("SELECT lo_unlink($1) FROM pg_largeobject_metadata WHERE oid = $1::oid")
            .bind(oid as i64)
            .execute(&mut *tx)
            .await?;
        let created: i64 = sqlx::query_scalar("SELECT lo_create($1::oid)::bigint")
            .bind(oid as i64)
            .fetch_one(&mut *tx)
            .await?;
        if created as u32 != oid {
            return Err(
                format!("asked for oid {oid} and got {created}: the rows point at {oid}").into(),
            );
        }
        let mut offset = 0usize;
        for chunk in bytes.chunks(BODY_EXPORT_CHUNK as usize) {
            sqlx::query("SELECT lo_put($1::oid, $2::bigint, $3)")
                .bind(oid as i64)
                .bind(offset as i64)
                .bind(chunk)
                .execute(&mut *tx)
                .await?;
            offset += chunk.len();
            cog_core::progress::beat(DATA_PROGRESS_TASK);
        }
        tx.commit().await?;
        out.push(LargeObjectReport {
            oid,
            bytes: offset as u64,
        });
    }
    Ok(out)
}

/// Read the bare repository's published mirror lag reading. A missing or
/// malformed file is "not measured", never zero; an unreadable or malformed
/// existing file leaves a warning so it is not mistaken for never measured.
fn read_git_mirror_lag(git_remote_dir: Option<&Path>) -> Option<GitMirrorLagReport> {
    let path = git_remote_dir?.join("mirror-lag");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "git mirror lag file is unreadable");
            return None;
        }
    };
    let field = |name: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == name)
                .then(|| value.trim().parse::<u64>().ok())
                .flatten()
        })
    };
    let Some(lag) = field("mirror_lag_seconds") else {
        tracing::warn!(path = %path.display(), "git mirror lag file has no readable mirror_lag_seconds");
        return None;
    };
    let mirrored_at = field("mirrored_at");
    if mirrored_at.is_none()
        && text.lines().any(|line| {
            line.split_once('=')
                .is_some_and(|(key, _)| key.trim() == "mirrored_at")
        })
    {
        tracing::warn!(path = %path.display(), "git mirror lag file has an unreadable mirrored_at");
    }
    Some(GitMirrorLagReport {
        mirror_lag_seconds: lag,
        mirrored_at,
    })
}

/// Copy the newest etcd snapshot into the package.
///
/// k3s writes snapshots under the server's data directory on its own schedule;
/// there is no hook and no manifest of them, so the newest file by mtime is the
/// recovery point this package can carry. An absent or empty directory is not
/// zero bytes of etcd -- it is "this package does not carry one", and the
/// caller records that as a lossy surface instead of a number.
fn copy_etcd_snapshot(
    dir: Option<&Path>,
    into: &Path,
) -> Result<Option<EtcdSnapshotReport>, Box<dyn std::error::Error>> {
    let Some(dir) = dir else {
        return Ok(None);
    };
    let mut newest: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        if !meta.is_file() {
            continue;
        }
        let modified = match meta.modified() {
            Ok(modified) => modified,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "etcd 快照修改时间读不出来，跳过这一份"
                );
                continue;
            }
        };
        let better = match &newest {
            None => true,
            Some((m, previous)) => modified > *m || (modified == *m && path < *previous),
        };
        if better {
            newest = Some((modified, path));
        }
    }
    let Some((_, source)) = newest else {
        return Ok(None);
    };
    std::fs::create_dir_all(into)?;
    let name = source
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .ok_or("etcd snapshot has no file name")?;
    let target = into.join(&name);
    std::fs::copy(&source, &target)?;
    let bytes = std::fs::metadata(&target)?.len();
    let digest = package_digest(&target)?;
    tracing::info!(snapshot = %name, bytes, "etcd snapshot copied into the package");
    Ok(Some(EtcdSnapshotReport {
        name,
        bytes,
        digest,
    }))
}

/// 递归复制目录树，返回（文件数， 总字节）。源不存在时记 0——新装实例
/// 可能还没有任何 raw 对象，这不是错误。
pub fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<(u64, u64)> {
    if !src.exists() {
        return Ok((0, 0));
    }
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![(src.to_path_buf(), dst.to_path_buf())];
    while let Some((from, to)) = stack.pop() {
        std::fs::create_dir_all(&to)?;
        for entry in std::fs::read_dir(&from)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            let target = to.join(entry.file_name());
            if ty.is_dir() {
                stack.push((entry.path(), target));
            } else if ty.is_file() {
                bytes += entry.metadata()?.len();
                std::fs::copy(entry.path(), target)?;
                files += 1;
                // 一个文件是一段工作量。对象层与工作区可以有很多小文件，也可以有
                // 几个很大的：两种都按「搬过一个」记拍，静默才只表示没人搬。
                cog_core::progress::beat(DATA_PROGRESS_TASK);
            } else if ty.is_symlink() {
                tracing::warn!(
                    path = %entry.path().display(),
                    "copy_tree: symlink skipped; only regular files are copied"
                );
            }
        }
    }
    Ok((files, bytes))
}

struct QdrantHttp {
    client: reqwest::Client,
    base: String,
}

impl QdrantHttp {
    /// 出站设置读一次 `http_client` 段：代理、连接池、user-agent、连接超时都在那里，
    /// 不再从这里自己造一份的设置里来。
    ///
    /// 走流式那条而不是 `build_client`：整卷快照的上传与下载是一段可能跑几分钟的传输，
    /// `timeout_secs` 那条总截止期会在半路上切断一份大集合的快照，而
    /// `build_streaming_client` 恰好只丢这一个、别的设置都在。
    fn new(base: &str) -> Result<Self, Box<dyn std::error::Error>> {
        let config = cog_net::HttpClientConfig::load().unwrap_or_else(|e| {
            tracing::warn!(error = %e, "http_client 段读不到，Qdrant 快照用内置默认");
            cog_net::HttpClientConfig::default()
        });
        Ok(Self {
            client: cog_net::build_streaming_client(&config)?,
            base: base.trim().trim_end_matches('/').to_string(),
        })
    }

    async fn get_json(&self, path: &str) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let resp = self
            .client
            .get(format!("{}{path}", self.base))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(format!("qdrant GET {path} -> {}", resp.status()).into());
        }
        Ok(resp.json().await?)
    }

    /// 列出要快照的集合。
    ///
    /// 两种「没读到」都不折成空表：答了 200 却没有 `result.collections`，是这份
    /// 清单坏了，不是这个部署没有向量数据；一个没有 `name` 的条目也一样——丢掉
    /// 它，包就会从它的实体层里少一整个集合，而清单上写着这份包覆盖了什么。
    /// 空数组仍然是合法的：一个真的没有集合的部署，没有什么可快照的。
    async fn collection_names(&self) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let body = self.get_json("/collections").await?;
        let entries = body["result"]["collections"]
            .as_array()
            .ok_or_else(|| format!("qdrant /collections has no result.collections: {body}"))?;
        let mut names = Vec::with_capacity(entries.len());
        for entry in entries {
            let name = entry["name"]
                .as_str()
                .ok_or_else(|| format!("qdrant /collections entry has no name: {entry}"))?;
            names.push(name.to_string());
        }
        Ok(names)
    }

    async fn points_count(&self, collection: &str) -> Result<u64, Box<dyn std::error::Error>> {
        let body = self.get_json(&format!("/collections/{collection}")).await?;
        // 少了这一格是「没读到」，不是「0 个点」：把两者折在一起，清单就会替一个
        // 数不出来的集合作证说它是空的。
        body["result"]["points_count"].as_u64().ok_or_else(|| {
            format!("qdrant collection {collection} info has no result.points_count: {body}").into()
        })
    }

    /// 服务端一致性快照：创建（wait=true 阻塞到落盘）→ 下载 → 删服务端副本
    /// （快照累积占磁盘，下载成功后服务端那份没有保留价值）。
    async fn snapshot_collection(
        &self,
        collection: &str,
        out_dir: &Path,
    ) -> Result<CollectionReport, Box<dyn std::error::Error>> {
        if !valid_qdrant_collection_name(collection) {
            return Err(format!(
                "qdrant collection name {collection:?} is not a safe path segment"
            )
            .into());
        }
        let resp = self
            .client
            .post(format!(
                "{}/collections/{collection}/snapshots?wait=true",
                self.base
            ))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(format!("qdrant snapshot {collection} -> {}", resp.status()).into());
        }
        let body: serde_json::Value = resp.json().await?;
        let snap_name = body["result"]["name"]
            .as_str()
            .ok_or("qdrant snapshot response missing result.name")?
            .to_string();
        if !valid_qdrant_segment(&snap_name) {
            return Err(
                format!("qdrant snapshot name {snap_name:?} is not a safe path segment").into(),
            );
        }

        let mut resp = self
            .client
            .get(format!(
                "{}/collections/{collection}/snapshots/{snap_name}",
                self.base
            ))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(format!("qdrant download {snap_name} -> {}", resp.status()).into());
        }
        // 一个集合的快照可以有几百 MB，整段读进 `bytes()` 是一次没有中间的等待：外面
        // 看得见的就是「这一跑很久没动了」，而它其实一直在收字节。按块落盘、按块记拍，
        // 下载多久只要还在进数据，就不是停住。
        let path = out_dir.join(format!("{collection}.snapshot"));
        let partial = out_dir.join(format!(".{collection}.snapshot.partial"));
        let mut file = std::fs::File::create(&partial)?;
        {
            use std::io::Write;
            loop {
                let chunk = match resp.chunk().await {
                    Ok(Some(chunk)) => chunk,
                    Ok(None) => break,
                    Err(error) => {
                        drop(file);
                        cog_core::ignore_lost!(std::fs::remove_file(&partial));
                        return Err(error.into());
                    }
                };
                if let Err(error) = file.write_all(&chunk) {
                    drop(file);
                    cog_core::ignore_lost!(std::fs::remove_file(&partial));
                    return Err(error.into());
                }
                cog_core::progress::beat(DATA_PROGRESS_TASK);
            }
            if let Err(error) = file.flush() {
                drop(file);
                cog_core::ignore_lost!(std::fs::remove_file(&partial));
                return Err(error.into());
            }
        }
        drop(file);
        if let Err(error) = std::fs::rename(&partial, &path) {
            cog_core::ignore_lost!(std::fs::remove_file(&partial));
            return Err(error.into());
        }

        let resp = self
            .client
            .delete(format!(
                "{}/collections/{collection}/snapshots/{snap_name}",
                self.base
            ))
            .send()
            .await?;
        if !resp.status().is_success() {
            tracing::warn!(
                collection,
                snap_name,
                status = %resp.status(),
                "qdrant server-side snapshot cleanup failed"
            );
        }

        let points = match self.points_count(collection).await {
            Ok(points) => Some(points),
            Err(error) => {
                tracing::warn!(
                    collection,
                    error = %error,
                    "快照已经下下来了，但这个集合的点数没读到：清单里这一格记作「数不出来」，不记 0——0 读作「这个集合是空的」"
                );
                None
            }
        };
        Ok(CollectionReport {
            name: collection.to_string(),
            snapshot: snap_name,
            points,
        })
    }

    async fn upload_snapshot(
        &self,
        collection: &str,
        file: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let length = std::fs::metadata(file)?.len();
        let initial = tokio::fs::File::open(file).await?;
        let stream = futures::stream::try_unfold(initial, |mut file| async move {
            let mut chunk = vec![0u8; SNAPSHOT_UPLOAD_CHUNK_BYTES];
            let read = tokio::io::AsyncReadExt::read(&mut file, &mut chunk).await?;
            if read == 0 {
                Ok::<Option<(Vec<u8>, tokio::fs::File)>, std::io::Error>(None)
            } else {
                chunk.truncate(read);
                Ok(Some((chunk, file)))
            }
        });
        let part = reqwest::multipart::Part::stream_with_length(
            reqwest::Body::wrap_stream(stream),
            length,
        )
        .file_name(format!("{collection}.snapshot"));
        let form = reqwest::multipart::Form::new().part("snapshot", part);
        let resp = self
            .client
            .post(format!(
                "{}/collections/{collection}/snapshots/upload?priority=snapshot",
                self.base
            ))
            .multipart(form)
            .send()
            .await?;
        if !resp.status().is_success() {
            let status = resp.status();
            let body = cog_core::logged_default!(resp.text().await);
            return Err(format!("qdrant upload {collection} -> {status}: {body}").into());
        }
        Ok(())
    }
}

/// 目录里现存的备份包，按包名排序即按时间排序。
///
/// 单独一个函数是因为它有两个读者：保留策略要按它裁，账要按它报「留下了几个、
/// 最老的那个是哪一刻」。两处各自 `read_dir` 一遍会走出两个目录快照，而它们
/// 说的是同一件事。
///
/// 列不出来就抛错，不折成空表：空表说的是「看过了，一个包都没有」，而它与
/// 「这一趟没看过」在每一个读者那里都得出相反的结论——保留策略会把「数不出
/// 存量」读成「没有存量」，账会把「没量到」写成「留了 0 个」，卷外补缺会把
/// 每一份都当成缺的。目录不存在是另一件事：那是这个安装还没有这个落点，按
/// 空表算。逐条读一半失败同样抛错，半张表比没有更坏——它看起来是完整的。
pub fn packages_in(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut packages: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with(PACKAGE_PREFIX) && n.ends_with(PACKAGE_SUFFIX))
        {
            packages.push(path);
        }
    }
    packages.sort();
    Ok(packages)
}

/// 一个装着凭证材料的目录，有多少条权限违例。
///
/// 判据只有两条，都取「恰为」而不是「至少」：目录必须恰为 0700，顶层的
/// `*.tar.zst` 必须恰为 0600。多一位组或其他人的权限，就意味着一份装着整库
/// 内容的包能被别的账号读走——那不是修饰差异，那是没有钥匙也读得到。
///
/// 计数按条目数：目录本身不合记一条，每个不合的包文件各记一条。子目录不递归，
/// 旧包里的 tar 条目不打开——这条读数量的是落盘的现场，不是包里的历史。
///
/// 返回 `None` 是四件不同的事：目录不存在（这个安装没有这个落点）、不是目录、
/// 列不出来、或者里面有一条读不出来。四种都不该印成 0——0 说的是「看了，干净」。
fn credential_violations_in(dir: &Path) -> Option<i32> {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!(path = %dir.display(), error = %e, "凭证目录 stat 不出来，这一类按没量过记");
            return None;
        }
    };
    use std::os::unix::fs::PermissionsExt;
    if !meta.is_dir() {
        tracing::warn!(path = %dir.display(), "凭证目录的位置上不是目录，这一类按没量过记");
        return None;
    }

    let base = i32::from(meta.permissions().mode() & 0o777 != SECRET_DIR_MODE);
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            tracing::warn!(path = %dir.display(), error = %e, "凭证目录列不出来，这一类按没量过记");
            return None;
        }
    };
    match credential_violations_from(base, entries) {
        Some(violations) => Some(violations),
        None => {
            tracing::warn!(path = %dir.display(), "凭证目录里有一条读不出来，这一类按没量过记");
            None
        }
    }
}

/// 一条条目的判词：`Ok(None)` 不是要看的包，`Ok(Some(true/false))` 是判过的包，
/// `Err` 是这一条量不出来。
fn package_violation(entry: std::io::Result<std::fs::DirEntry>) -> std::io::Result<Option<bool>> {
    use std::os::unix::fs::PermissionsExt;
    let entry = entry?;
    let name_is_package = entry
        .file_name()
        .to_str()
        .is_some_and(|n| n.ends_with(PACKAGE_SUFFIX));
    if !name_is_package {
        return Ok(None);
    }
    let file_meta = entry.metadata()?;
    if !file_meta.is_file() {
        return Ok(None);
    }
    Ok(Some(
        file_meta.permissions().mode() & 0o777 != SECRET_FILE_MODE,
    ))
}

/// 计数本身：`None` 是「这一格没量全」。
///
/// 读不出来的一条与「目录列不出来」是同一类：跳过它，这一格就从「没量过」滑成
/// 「看了，干净」——而这一格唯一要回答的正是「有没有别人读得到」。
fn credential_violations_from(
    base: i32,
    entries: impl Iterator<Item = std::io::Result<std::fs::DirEntry>>,
) -> Option<i32> {
    let mut violations = base;
    for entry in entries {
        match package_violation(entry) {
            Ok(Some(open)) => violations += i32::from(open),
            Ok(None) => {}
            Err(_) => return None,
        }
    }
    Some(violations)
}

/// 卷上这些包里，有多少份在卷外目录里没有同名的那一份。
///
/// 「卷外那份是不是最新」只问一份文件，副本可以完全跟得上而窗口只覆盖了一半：
/// 复制是在更早的几份写出来之后才打开的，那些包从头到尾只有一份。这里数的是
/// 窗口而不是一份，两个读数的读者与修法都不同。
fn missing_from_window(volume: &[PathBuf], copies: &[PathBuf]) -> i32 {
    let names: std::collections::HashSet<&str> = copies
        .iter()
        .filter_map(|p| p.file_name().and_then(|n| n.to_str()))
        .collect();
    volume
        .iter()
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_none_or(|n| !names.contains(n))
        })
        .count() as i32
}

/// 包名里的时刻。保留策略靠「名字字典序即时间序」，账上要判「最老的包有多老」
/// 也只能从这个时刻来：mtime 会被拷贝、rsync、恢复 drill 改写，而包名就是产生
/// 它的那次运行写在行上的 `started_at` 的来源——两边同一个钟读出来的数才可比。
pub fn package_instant(name: &str) -> Option<chrono::DateTime<Utc>> {
    let stem = name
        .strip_prefix(PACKAGE_PREFIX)?
        .strip_suffix(PACKAGE_SUFFIX)?;
    chrono::NaiveDateTime::parse_from_str(stem, TIMESTAMP_FORMAT)
        .ok()
        .map(|naive| naive.and_utc())
}

/// 备份卷的容量字节数，或 `None` 当文件系统答不出来。
///
/// 容量而不是剩余：包是按定义要占满这块卷的东西，剩余空间里已经算进了「要删的
/// 那些包」，拿它当预算会让保留数取决于上一次删到哪一步。
#[cfg(unix)]
#[allow(clippy::useless_conversion)]
fn volume_capacity_bytes(dir: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `path` 以 NUL 结尾并在调用期间一直有效，`stats` 是可写且由调用填满的结构。
    let stats = unsafe {
        let mut stats: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(path.as_ptr(), &mut stats) == 0).then_some(stats)
    }?;
    let unit = if stats.f_frsize > 0 {
        stats.f_frsize
    } else {
        stats.f_bsize
    };
    volume_capacity_from_blocks(u64::from(stats.f_blocks), u64::from(unit))
}

fn volume_capacity_from_blocks(blocks: u64, unit: u64) -> Option<u64> {
    blocks.checked_mul(unit)
}

#[cfg(not(unix))]
fn volume_capacity_bytes(_dir: &Path) -> Option<u64> {
    None
}

/// 保留几个包：卷容量除以实测包大小；量不到时部署声明顶着。
///
/// 实测的是卷上**现存**包的大小——本趟的包还没写出来，但它的量级由上一趟刚写的
/// 那个给出，而保留裁的是同一批文件。一个包都还没有、或者卷答不出容量时，没有
/// 可除的数，声明的数生效。
pub fn keep_count_for_volume(capacity: Option<u64>, sizes: &[u64], seed: usize) -> usize {
    match capacity {
        Some(bytes) if !sizes.is_empty() => {
            cog_core::retention::items_that_fit(bytes, sizes).max(1) as usize
        }
        _ => seed,
    }
}

/// How many packages cover the RPO window plus one older point for a restore
/// drill. `mtimes` are sorted here; an empty or one-package set has no interval
/// to measure and returns `None`.
pub fn keep_count_for_rpo(mtimes: &[std::time::SystemTime], rpo_seconds: u64) -> Option<usize> {
    if rpo_seconds == 0 || mtimes.len() < 2 {
        return None;
    }
    let mut times = mtimes.to_vec();
    times.sort();
    let newest = *times.last()?;
    let window = std::time::Duration::from_secs(rpo_seconds);
    let within = times
        .iter()
        .filter(|time| newest.duration_since(**time).unwrap_or_default() <= window)
        .count();
    let extra_older = usize::from(within < times.len());
    Some((within + extra_older).max(1))
}

/// 本趟生效的保留数：从备份卷的容量和卷上现存包的大小现算；有 RPO 读数时
/// 取 RPO 窗口（含一个更老的演练点）与卷容量的较小者。
fn effective_keep_count(dir: &Path, seed: usize, rpo_seconds: u64) -> usize {
    let packages = match packages_in(dir) {
        Ok(packages) => packages,
        Err(e) => {
            // 列不出来不是「一个包都没有」：这一趟按声明的数留，并在日志里点明
            // 这个数是声明而不是量出来的。
            tracing::warn!(
                dir = %dir.display(),
                error = %e,
                "备份卷列不出来，这一趟的保留数用声明值"
            );
            return seed;
        }
    };
    let mut sizes = Vec::with_capacity(packages.len());
    let mut mtimes = Vec::with_capacity(packages.len());
    for path in &packages {
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "备份包元数据读不出来，这一趟的保留数用声明值"
                );
                return seed;
            }
        };
        let modified = match metadata.modified() {
            Ok(modified) => modified,
            Err(e) => {
                tracing::warn!(
                    path = %path.display(),
                    error = %e,
                    "备份包修改时间读不出来，这一趟的保留数用声明值"
                );
                return seed;
            }
        };
        sizes.push(metadata.len());
        mtimes.push(modified);
    }
    let seed = seed.max(1);
    let volume_keep = keep_count_for_volume(volume_capacity_bytes(dir), &sizes, seed);
    match keep_count_for_rpo(&mtimes, rpo_seconds) {
        Some(rpo_keep) => volume_keep.min(rpo_keep),
        None => volume_keep,
    }
}

/// 保留策略：包名时间戳字典序即新旧序，留最新 N 份。删除旧包失败只告警——
/// 保留失败绝不能反过来弄丢新包。
pub fn enforce_retention(dir: &Path, keep: usize) -> Vec<PathBuf> {
    let keep = keep.max(1);
    let mut packages = match packages_in(dir) {
        Ok(packages) => packages,
        Err(e) => {
            // 删除不可逆：列不出来就一份也不裁，把决定留给下一趟能看见卷的跑。
            tracing::warn!(
                dir = %dir.display(),
                error = %e,
                "备份卷列不出来，这一趟不裁任何包"
            );
            return Vec::new();
        }
    };
    let mut deleted = Vec::new();
    while packages.len() > keep {
        let victim = packages.remove(0);
        match std::fs::remove_file(&victim) {
            Ok(()) => deleted.push(victim),
            Err(e) => {
                tracing::warn!(path = %victim.display(), error = %e, "retention delete failed");
                break;
            }
        }
    }
    deleted
}

/// 备份包与暂存树装着整份权威数据面，从落盘那一刻起就只对属主可见：
/// 默认 umask 给的是 0644，宿主机上任何用户都能把整份数据读走，事后再补加密
/// 也补不回这一次泄漏；旧版曾把 Secret 清单打进包，载体身份更不能放宽。
#[cfg(unix)]
fn restrict_to_owner(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// 打包主体。口令从参数进来而不是在函数里读环境变量：同一趟里「凭证要不要进包」
/// 与「包是不是密文」必须由同一个答案决定，而两次读环境变量之间插进来的差异，会让
/// 凭证躺进一个明文包里；测试也才能在不改进程环境的前提下同时验证两条路。
fn tar_package_with_key(
    staging: &Path,
    staging_name: &str,
    out: &Path,
    key: Option<&crate::backup_crypto::PackageKey>,
) -> std::io::Result<()> {
    let tmp = out.with_extension("tmp");
    let write_result = (|| -> std::io::Result<()> {
        // 打包是一段读整棵 staging、写整份包的长活：每写出一块记一拍，卡住与「包很大」
        // 才分得开。
        let file = BeatsOnIo::new(std::fs::File::create(&tmp)?);
        // 临时名也可能从上一趟没清掉的残留来，所以不放宽成「只在新建时设」。
        restrict_to_owner(&tmp, SECRET_FILE_MODE)?;
        match key {
            Some(key) => {
                // 链条：tar → zstd → 加密帧 → 文件。加密放在压缩之后，压缩率不受影响；
                // 放在 zstd 之前会让密文不可压，包会大出一大截。
                let sealing = key.seal(file)?;
                let mut encoder = zstd::Encoder::new(sealing, 3)?;
                encoder.include_checksum(true)?;
                let mut builder = tar::Builder::new(encoder);
                builder.append_dir_all(staging_name, staging)?;
                let encoder = builder.into_inner()?;
                let sealing = encoder.finish()?;
                sealing.finish()?;
            }
            None => {
                let mut encoder = zstd::Encoder::new(file, 3)?;
                // zstd 默认不写内容校验和（frame header 的 `Content_Checksum_flag` 为 0），
                // 于是 `zstd -t` 只解不校，一个位数翻转的文件仍会被判通过。打开它，让
                // 压缩帧自带的 xxhash 在校验时被真正算到——只对**这行之后**打出来的包生效，
                // 已经落盘的旧包没有校验和，改变不了，也不该假装它们有。
                encoder.include_checksum(true)?;
                let mut builder = tar::Builder::new(encoder);
                builder.append_dir_all(staging_name, staging)?;
                let encoder = builder.into_inner()?;
                encoder.finish()?;
            }
        }
        Ok(())
    })();
    if let Err(error) = write_result {
        cog_core::ignore_lost!(std::fs::remove_file(&tmp));
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&tmp, out) {
        cog_core::ignore_lost!(std::fs::remove_file(&tmp));
        return Err(error);
    }
    Ok(())
}

fn untar_package(pkg: &Path, dest: &Path) -> std::io::Result<PathBuf> {
    let key = crate::backup_crypto::PackageKey::from_env();
    untar_package_with_key(pkg, dest, key.as_ref())
}

/// 解包主体。新旧两种包靠文件头分辨：加密包必须有钥匙，旧包在轮换窗口里照常能解。
/// 「分不出来就当旧包」不成立——那会把一个解密失败伪装成 zstd 损坏。
fn untar_package_with_key(
    pkg: &Path,
    dest: &Path,
    key: Option<&crate::backup_crypto::PackageKey>,
) -> std::io::Result<PathBuf> {
    let encrypted = crate::backup_crypto::package_is_encrypted(pkg)?;
    let file = std::fs::File::open(pkg)?;
    let reader: Box<dyn std::io::Read> = if encrypted {
        let key = key.ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "{} 是加密包，但没有 {}：没有口令解不开",
                    pkg.display(),
                    crate::backup_crypto::KEY_ENV
                ),
            )
        })?;
        Box::new(key.open(file)?)
    } else {
        Box::new(file)
    };
    // 解包读的是整份包：每读一块记一拍，解一份大包与解不动在读数面上才分得开。
    let decoder = zstd::Decoder::new(BeatsOnIo::new(reader))?;
    let mut archive = tar::Archive::new(decoder);
    std::fs::create_dir_all(dest)?;
    // 解出来的树里有 Secret 清单，包内的条目权限沿用了打包时的 0644；
    // 把根目录收成 0700，让别人连往下走的路径都没有。
    restrict_to_owner(dest, SECRET_DIR_MODE)?;
    archive.unpack(dest)?;
    let name = pkg
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(PACKAGE_SUFFIX))
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("package name must end with {PACKAGE_SUFFIX}"),
            )
        })?;
    Ok(dest.join(name))
}

/// 一次运行收尾时留下的东西，就是要记进账的那几列。它们一起算、一起交出去，
/// 免得「留下了几个」和「最老的是哪一刻」分别去读两次目录。
struct LeftBehind {
    package: PathBuf,
    bytes: Option<i64>,
    checksum: Option<String>,
    coverage: String,
    kept_after: Option<i32>,
    oldest_kept_at: Option<chrono::DateTime<Utc>>,
}

/// 这一次运行跑完之后，目录里还剩什么。两个数出自同一次枚举。
fn retained_state(dir: &Path) -> (Option<i32>, Option<chrono::DateTime<Utc>>) {
    let packages = match packages_in(dir) {
        Ok(packages) => packages,
        Err(e) => {
            // 两个数都记「没量到」。`Some(0)` 会被读成「这一趟跑完卷上一个包都不
            // 剩」，而那是一次没有发生过的删除——账上的这种 0 不会自己消失。
            tracing::warn!(
                dir = %dir.display(),
                error = %e,
                "备份目录列不出来，这一趟的留存数记作没量到"
            );
            return (None, None);
        }
    };
    let oldest = packages
        .first()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .and_then(package_instant);
    (Some(packages.len() as i32), oldest)
}

/// 账本库的连接。连不上就返回 None，**绝不因此判备份失败**。
///
/// 理由是不对称的：一次已经跑完的备份，被「记录写不进去」判失败，等于拿被保护
/// 的东西换了那张说明事情的纸。所以这一路的每个失败都只留一条 warn，而 warn 是
/// 有声音的——账上少一行这件事必须在日志里看得见，否则「没写」和「没跑」同形。
async fn open_run_store(cfg: &BackupConfig) -> Option<PostgresBackupRunStore> {
    match PgPool::connect(&cfg.database_url).await {
        Ok(pool) => Some(PostgresBackupRunStore::new(pool)),
        Err(e) => {
            tracing::warn!(
                error = %e,
                "备份：账本库连不上，这一次运行不会在账上留痕（备份本身继续）"
            );
            None
        }
    }
}

/// 落库前把错误文本洗干净：常见的密钥形态交给公共脱敏，连接串里的口令另外按
/// 值整段换掉——错误多半来自 PG 客户端，而它会把整条 URL 连同口令一起抄进
/// 错误消息里，行一旦落库，口令就跟着备份包走到恢复端去了。
fn recordable_error(err: &dyn std::error::Error, cfg: &BackupConfig) -> String {
    scrub_error(&err.to_string(), &cfg.database_url)
}

/// 连接串里的口令，取「scheme://user:password@host」的这一段。取不到就没有要
/// 换的东西——那也说明这条 URL 里本来就没有口令。
fn url_password(url: &str) -> Option<String> {
    let authority = url.split_once("://")?.1.split(['/', '?']).next()?;
    let userinfo = authority.rsplit_once('@')?.0;
    let password = userinfo.split_once(':')?.1;
    (!password.is_empty()).then(|| password.to_string())
}

/// 把开口与收尾都记进账，然后按结局返回。
///
/// 开口在任何工作之前写：这个进程可能活不到收尾（OOM／驱逐／被 kill），而那一行
/// 的开口就是它来过的唯一见证——只记终局的表恰恰在最需要它的时候是空的。
async fn record_run(
    store: Option<&PostgresBackupRunStore>,
    run_id: &str,
    closing: BackupRunClosing,
) {
    let Some(store) = store else {
        return;
    };
    match store.close_run(run_id, &closing).await {
        Ok(true) => {}
        Ok(false) => tracing::warn!(
            run = %run_id,
            "备份：账上没有这一笔还开着的运行，收尾没写进去（开工那行要么没落，要么已经结过）"
        ),
        Err(e) => tracing::warn!(error = %e, run = %run_id, "备份：收尾那一行没写进去"),
    }
}

/// 上一次演练量到的凭证面是否已经拦得住下一份备份。
///
/// 这条判据是**读者侧的**：读数由演练写进账本，写者在这里读它，读到开放权限
/// 就拒绝再往这个面上写一份新包。理由不是「演练说这份包装不回去」——那是另一
/// 个结论——而是：一个别人读得到的目录里再落一份装着整库内容的包，等于把暴露
/// 面继续做大。修复方式在返回的话里写清楚：收紧权限，跑一次演练让读数归零，
/// 下一晚的备份照常。
///
/// `None`（没有演练行、或三列都为空）不拦：没有量过不是量到干净，但也不能拿
/// 「没量过」当「有违例」去停掉备份——拦的依据必须是量到的数。
fn credential_surface_refusal(drill: Option<&cog_core::BackupDrillRecord>) -> Option<String> {
    let drill = drill?;
    let counts = [
        ("备份卷", drill.credential_violations_backup_pvc),
        ("卷外副本", drill.credential_violations_offsite),
        ("状态目录", drill.credential_violations_state_dir),
    ];
    let open: Vec<(&str, i32)> = counts
        .into_iter()
        .filter_map(|(name, count)| match count {
            Some(count) if count > 0 => Some((name, count)),
            _ => None,
        })
        .collect();
    if open.is_empty() {
        return None;
    }
    let detail = open
        .iter()
        .map(|(name, count)| format!("{name} {count} 条"))
        .collect::<Vec<_>>()
        .join("，");
    Some(format!(
        "凭证面有开放权限（上一次演练 {} 量到：{detail}），拒绝再写一份包：先用 0700 收紧目录、\
         用 0600 收紧顶层 *.tar.zst，再跑一次 backup-drill 让读数归零，下一晚的备份会照常进行",
        drill.drill_id
    ))
}

/// 把这一趟自己看得见的凭证面收紧到判据线上：目录恰为 0700，顶层 `*.tar.zst`
/// 恰为 0600，收完再量一遍——判据按量到的数，不按「我试过了」。
///
/// 写者原来只会拒绝，而那条拒绝没有出路：上一次演练量到的开放权限里，只要是
/// **旧包**上的那几条，写者这一侧永远不会把它们修掉——收紧只发生在新字节落盘的
/// 那一刻，而旧包是更早的某一趟写出来的。于是每一晚的运行都读到同一行读数、拒绝、
/// 不产包，卷上的包一晚上比一晚上旧（备份包过旧那条告警正是这么一直响着的），
/// 而演练下一趟量到的还是那几份旧包，读数一个字节都不变。写者有手能改权限，却只
/// 把它写进一句「请先用 0700 收紧」的判词里，等于把一个自己能闭上的环留给一个不在
/// 环上的人。
///
/// `Err` 只说一件事：这个面收完之后**仍然**有别人读得到的条目，或者收不动。那时
/// 才该拒绝——拒绝的依据是「这个面上还能不能被别人读到」。落点不存在（这个安装
/// 没有这一处）与演练那一侧「没量过」同一个口径，不拿去拦住下一份包。
fn tighten_credential_surface(cfg: &BackupConfig) -> Result<(), String> {
    let mut surfaces: Vec<&Path> = vec![cfg.backup_dir.as_path()];
    if let Some(dir) = &cfg.offsite_dir {
        surfaces.push(dir.as_path());
    }
    let mut still_open: Vec<String> = Vec::new();
    for dir in surfaces {
        if let Err(e) = tighten_one_surface(dir) {
            still_open.push(format!("{}：{e}", dir.display()));
            continue;
        }
        match credential_violations_in(dir) {
            Some(0) => {}
            Some(count) => {
                still_open.push(format!("{}：收紧之后仍量到 {count} 条", dir.display()));
            }
            None => {}
        }
    }
    if still_open.is_empty() {
        Ok(())
    } else {
        Err(still_open.join("；"))
    }
}

/// 一处凭证面的收紧：目录 0700，顶层 `*.tar.zst` 0600。别的文件不动——判据不看
/// 它们，动它们只是无端改动别人放在那里的东西。落点不在就什么都不做。
fn tighten_one_surface(dir: &Path) -> std::io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    restrict_to_owner(dir, SECRET_DIR_MODE)?;
    tighten_entries(std::fs::read_dir(dir)?)
}

/// 收紧列出来的条目；一条读不出来就整面报错。
///
/// 跳过它而答 `Ok`，这一趟就宣称收紧过一个其实没碰到的条目——下一趟演练再从 0
/// 之外读到它时，没有人知道上一趟根本没看它。
fn tighten_entries(
    entries: impl Iterator<Item = std::io::Result<std::fs::DirEntry>>,
) -> std::io::Result<()> {
    for entry in entries {
        let entry = entry?;
        let is_package = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.ends_with(PACKAGE_SUFFIX));
        if !is_package {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            restrict_to_owner(&path, SECRET_FILE_MODE)?;
        }
    }
    Ok(())
}

/// 收掉被杀的上一趟留下的暂存目录，返回收掉几个。
///
/// 暂存目录与包同名，但没有 `.tar.zst` 后缀：`packages_in` 只认包，保留窗口也
/// 只数包，于是这些目录在每一面的读数上都不存在，却在盘上一直占着整份明文。
/// 判据是「比这一趟自己申报的期限还老」——被杀的那一趟正是过了自己的期限还没
/// 收尾的那种；年轻于期限的可能是另一趟正在写，不动。
fn sweep_abandoned_staging(dir: &Path, older_than_secs: u64) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = std::time::SystemTime::now();
    let mut swept = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with(PACKAGE_PREFIX) {
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        let age = now.duration_since(modified).unwrap_or_default();
        if age.as_secs() <= older_than_secs {
            continue;
        }
        // keep: 收的是上一趟被杀留下的暂存目录（未改名的半成品）；包本体改名后才算数，删掉它不会丢已发布的包
        match std::fs::remove_dir_all(&path) {
            Ok(()) => swept += 1,
            Err(e) => tracing::warn!(
                dir = %path.display(),
                error = %e,
                "备份：上一趟被杀留下的暂存目录收不掉"
            ),
        }
    }
    swept
}

pub async fn run_backup(cfg: &BackupConfig) -> Result<PathBuf, Box<dyn std::error::Error>> {
    // 开工先记一拍：容器外的存活探针从这一刻起就有东西可读，这一跑在导出、快照这些
    // 不印日志的段里也一直「在动」。
    cog_core::progress::beat(BACKUP_PROGRESS_TASK);
    std::fs::create_dir_all(&cfg.backup_dir)?;
    // 被杀掉的那一趟不会自己收尾：它的暂存目录留在卷上，是打包之前的明文树，
    // 里面还有 Secret 清单。2026-11-27 现场：11 个 abandoned 的暂存目录在备份卷上
    // 躺了约 250 GB、把宿主盘推到 90%（这是那一台备份卷的实测，不是软件的容量界）。
    // 判据是**这一趟自己申报的期限**：比它更老的
    // 暂存目录，说明那一趟早已过了它自己的期限，不会再有进程在写它；比它年轻的
    // 可能是另一趟正在跑，不动。
    let swept = sweep_abandoned_staging(&cfg.backup_dir, cfg.run_deadline_seconds.max(0) as u64);
    if swept > 0 {
        tracing::warn!(
            swept,
            "备份：收掉了上一趟被杀后留下的暂存目录（它们不是包，保留窗口里看不见它们）"
        );
    }
    // 保留数是一趟一算，不是一个部署一写：卷上现存的包和卷容量都是这一趟看得到
    // 的现场。开工时算出的数同时写进账本那一行，于是「这一趟按几个包裁」在账上
    // 和盘上是同一句话。
    let keep_count = effective_keep_count(&cfg.backup_dir, cfg.keep_count, cfg.rpo_seconds);
    let now = Utc::now();
    let staging_name = package_name(now)
        .trim_end_matches(PACKAGE_SUFFIX)
        .to_string();
    let staging = cfg.backup_dir.join(&staging_name);
    std::fs::create_dir_all(&staging)?;
    // staging 是**打包之前**的明文树，里面有 Secret 清单；一趟跑被中途杀掉时
    // 它不会被清理，会一直躺在卷上。收成 0700 让外人连目录都进不去。
    restrict_to_owner(&staging, SECRET_DIR_MODE)?;

    let run_store = open_run_store(cfg).await;
    if let Some(store) = &run_store {
        match store
            .open_run(&BackupRunOpening {
                run_id: staging_name.clone(),
                started_at: now,
                keep_target: keep_count as i32,
                run_deadline_seconds: cfg.run_deadline_seconds,
            })
            .await
        {
            Ok(true) => {}
            Ok(false) => tracing::warn!(
                run = %staging_name,
                "备份：这个标识已经在账上了，开工的行保持原样——同一个标识不会开两次"
            ),
            Err(e) => tracing::warn!(error = %e, "备份：开工那一行没写进去"),
        }

        // 读者侧的执行点：上一次演练量到的凭证面有开放权限，这一趟不写。
        // 读不出来（库不可达）不拦：那一趟本来就会在开工行上失败，拿一个读不
        // 到的读数去停备份，是把「不知道」当成了「有违例」。
        let refusal = match store.read_latest_drill().await {
            Ok(latest) => credential_surface_refusal(latest.as_ref()),
            Err(e) => {
                tracing::warn!(error = %e, "备份：上一次演练的读数读不出来，权限这一面这一趟不拦");
                None
            }
        };
        if let Some(reason) = refusal {
            // 拒绝之前先自己动手：能改的权限这一趟就改掉，再按改完的现场问一次。
            // 这一步是「备份包过旧」那条告警的出口，见 [`tighten_credential_surface`]：
            // 上一次演练的读数说的是那一刻的现场，而这一趟已经把现场改了。
            match tighten_credential_surface(cfg) {
                Ok(()) => tracing::warn!(
                    run = %staging_name,
                    reason = %reason,
                    "备份：凭证面由这一趟自己收紧到 0700/0600，照常出包"
                ),
                Err(detail) => {
                    let reason = format!("{reason}；这一趟自己收紧之后仍然收不住：{detail}");
                    tracing::error!(run = %staging_name, reason = %reason, "备份被凭证面拦住");
                    cog_core::ignore_lost!(std::fs::remove_dir_all(&staging));
                    record_run(
                        run_store.as_ref(),
                        &staging_name,
                        BackupRunClosing {
                            outcome: BackupOutcome::Failed,
                            finished_at: Utc::now(),
                            package: None,
                            bytes: None,
                            package_checksum: None,
                            package_coverage: None,
                            kept_after: None,
                            oldest_kept_at: None,
                            error: Some(reason.clone()),
                        },
                    )
                    .await;
                    return Err(reason.into());
                }
            }
        }
    }

    let result = match finish_backup(cfg, keep_count, now, &staging, &staging_name).await {
        Ok(left) => {
            record_run(
                run_store.as_ref(),
                &staging_name,
                BackupRunClosing {
                    outcome: BackupOutcome::Ok,
                    // 收尾的时刻在包写完、保留裁完之后取：先取的钟会让「结」早于
                    // 「产」，而这两列的差就是这次运行花了多久。
                    finished_at: Utc::now(),
                    package: left
                        .package
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map(str::to_string),
                    bytes: left.bytes,
                    package_checksum: left.checksum,
                    package_coverage: Some(left.coverage),
                    kept_after: left.kept_after,
                    oldest_kept_at: left.oldest_kept_at,
                    error: None,
                },
            )
            .await;
            Ok(left.package)
        }
        Err(e) => {
            record_run(
                run_store.as_ref(),
                &staging_name,
                BackupRunClosing {
                    outcome: BackupOutcome::Failed,
                    finished_at: Utc::now(),
                    package: None,
                    bytes: None,
                    package_checksum: None,
                    package_coverage: None,
                    kept_after: None,
                    oldest_kept_at: None,
                    error: Some(recordable_error(e.as_ref(), cfg)),
                },
            )
            .await;
            Err(e)
        }
    };
    result
}

/// 把刚打好的包再复制一份到卷外，并按同样的份数裁掉旧的。
///
/// 复制走临时名再改名：演练是**遍历目录**找最新包的，一个写到一半的包出现在
/// 目录里会被它读成「最新那份」，于是下一次演练证明的是半份文件。临时名的后缀
/// 不匹配包名形状，遍历看不到它。
///
/// 复制失败只留日志，不改这次运行的结局：卷上那份是完整的，第二份没落成是第二
/// 份自己的事——它由演练那一跑的读数报出来，不让它把一次成功的备份改判成失败。
fn copy_offsite(dir: &Path, package: &Path, keep: usize) {
    let Some(name) = package.file_name() else {
        tracing::warn!(package = %package.display(), "offsite: 包没有文件名，无法复制");
        return;
    };
    if let Err(e) = std::fs::create_dir_all(dir) {
        tracing::warn!(dir = %dir.display(), error = %e, "offsite: 落点建不出来，第二份没写");
        return;
    }
    let dest = dir.join(name);
    let partial = dir.join(format!("{}.partial", name.to_string_lossy()));
    let copied = std::fs::copy(package, &partial).and_then(|bytes| {
        // 卷外这一份离开 PVC 之后照样装着 Secret 清单：复制件也必须只对属主可见，
        // 不能指望源文件的权限被原样带过来。
        restrict_to_owner(&partial, SECRET_FILE_MODE)?;
        let want = std::fs::metadata(package)?.len();
        if bytes != want {
            return Err(std::io::Error::other(format!(
                "复制了 {bytes} 字节，源是 {want} 字节"
            )));
        }
        std::fs::rename(&partial, &dest)
    });
    match copied {
        Ok(()) => {}
        Err(e) => {
            cog_core::ignore_lost!(std::fs::remove_file(&partial));
            tracing::warn!(
                package = %package.display(),
                dir = %dir.display(),
                error = %e,
                "offsite: 第二份没写进去"
            );
            return;
        }
    }
    let pruned = enforce_retention(dir, keep);
    tracing::info!(
        package = %dest.display(),
        pruned = pruned.len(),
        "offsite copy complete"
    );
}

/// 把保留窗口里缺的卷外副本补上，返回补成了几份。
///
/// 上面那份只复制「这一跑刚打出来的包」，于是写的那一刻没落成的那份以后就没有机会
/// 补：盘满、卷外挂载不在、或者在复制打开之前就已经写下的包。演练的
/// `offsite_missing_packages` 会在整个保留窗口里一直读到那个缺口，而窗口一过，源也没有
/// 了——缺口就永久留在账上，只有人能去宿主上手工补。所以每一跑都顺手把缺口补掉：
/// 判据与演练是同一个（按名字比窗口里的包），补的就是演练会数的那几份。
///
/// 从新往旧补：补到一半没空间时，落下的必须是最近的那几份。补没补成看落点，不看
/// 返回值——`copy_offsite` 把失败写成日志而不改这一跑的结局，那份日志不该被这里
/// 读成「补好了」。
fn backfill_offsite(volume: &Path, dir: &Path, keep: usize) -> usize {
    // 两张表都要：卷上那份读不出来就没有源，卷外那份读不出来就分不清「缺的」
    // 与「已经有了的」，两种都会让这一趟把整卷重抄一遍或一份都不补。
    let volume_packages = match packages_in(volume) {
        Ok(packages) => packages,
        Err(e) => {
            tracing::warn!(
                dir = %volume.display(),
                error = %e,
                "备份卷列不出来，这一趟不补卷外副本"
            );
            return 0;
        }
    };
    if let Err(e) = packages_in(dir) {
        tracing::warn!(
            dir = %dir.display(),
            error = %e,
            "卷外目录列不出来，这一趟不补卷外副本"
        );
        return 0;
    }
    let mut copied = 0;
    for package in volume_packages.into_iter().rev() {
        let Some(name) = package.file_name().map(|n| n.to_os_string()) else {
            continue;
        };
        let dest = dir.join(&name);
        if same_file(&package, &dest) {
            continue;
        }
        copy_offsite(dir, &package, keep);
        if dest.exists() {
            copied += 1;
        }
    }
    copied
}

/// Copy the finished package where the party that asked for it can fetch it.
///
/// A failure here fails the run. The package already exists in the backup
/// directory, so nothing is lost -- but the run was asked for by somebody
/// waiting on this file, and a package left only there is pruned by the backup
/// directory's own retention, on a schedule that belongs to the nightly job.
/// "It went somewhere" and "it went where it was asked to go" are different
/// facts and only one of them is the one that was requested.
///
/// The copy is written under a dot-name and renamed into place: a download
/// that starts while this runs must not see half a package, and the listing
/// must not offer one either.
fn publish_package(dir: &Path, package: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let name = package
        .file_name()
        .ok_or("发布：包没有文件名，不知道该复制成什么")?;
    let target = dir.join(name);
    let size = package.metadata()?.len();
    // 同一份包被要了两次是同一份文件，不是两份；长度相同还不够，内容也要是同一份。
    if target.exists() {
        if target.metadata()?.len() == size && package_digest(&target)? == package_digest(package)?
        {
            return Ok(target);
        }
        std::fs::remove_file(&target)?;
    }
    let partial = dir.join(format!(".{}.partial", name.to_string_lossy()));
    cog_core::ignore_lost!(std::fs::remove_file(&partial));
    let copied = (|| -> std::io::Result<()> {
        std::fs::copy(package, &partial)?;
        restrict_to_owner(&partial, SECRET_FILE_MODE)?;
        std::fs::rename(&partial, &target)
    })();
    if let Err(error) = copied {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    tracing::info!(
        package = %target.display(),
        bytes = size,
        "backup package published for download"
    );
    Ok(target)
}

/// 真正跑一次备份并收尾：导出、写清单、打包、清 staging、裁保留。
async fn finish_backup(
    cfg: &BackupConfig,
    keep_count: usize,
    now: chrono::DateTime<Utc>,
    staging: &Path,
    staging_name: &str,
) -> Result<LeftBehind, Box<dyn std::error::Error>> {
    // 口令只决定包是明文还是密文；凭证永远不进包，所以这里一次读取只回答一个问题。
    let key = crate::backup_crypto::PackageKey::from_env();
    match run_backup_into(cfg, staging).await {
        Ok(manifest) => {
            cog_core::progress::beat(BACKUP_PROGRESS_TASK);
            // 覆盖清单在打包之前算：它说的是「这个包**该有**什么」，而清单是包内
            // 唯一那份声明。打包之后就算不出来了——staging 已经删掉。
            let coverage = package_coverage(&manifest);
            let manifest_json = serde_json::to_string_pretty(&manifest)?;
            std::fs::write(staging.join(MANIFEST_FILE), format!("{manifest_json}\n"))?;
            let package = cfg.backup_dir.join(package_name(now));
            cog_core::progress::beat(BACKUP_PROGRESS_TASK);
            tar_package_with_key(staging, staging_name, &package, key.as_ref())?;
            std::fs::remove_dir_all(staging)?;
            cog_core::progress::beat(BACKUP_PROGRESS_TASK);
            let deleted = enforce_retention(&cfg.backup_dir, keep_count);
            if let Some(dir) = &cfg.offsite_dir {
                copy_offsite(dir, &package, keep_count);
                let backfilled = backfill_offsite(&cfg.backup_dir, dir, keep_count);
                if backfilled > 0 {
                    tracing::info!(
                        dir = %dir.display(),
                        backfilled,
                        "offsite backfill caught up on packages written before the copy existed"
                    );
                }
            }
            if let Some(prefix) = &cfg.object_prefix {
                let uploaded: Result<(), Box<dyn std::error::Error>> = async {
                    let config = crate::config_loader::load();
                    let backend = crate::object_store::backend(&config)?;
                    crate::pg_wal_archive::upload_backup_package(&backend, prefix, &package)
                        .await?;
                    Ok(())
                }
                .await;
                if let Err(e) = uploaded {
                    tracing::warn!(
                        error = %e,
                        "备份：包上传对象存储失败，worker 站点本地副本这一跑不会更新"
                    );
                }
            }
            if let Some(dir) = &cfg.publish_dir {
                publish_package(dir, &package)?;
            }
            let (kept_after, oldest_kept_at) = retained_state(&cfg.backup_dir);
            tracing::info!(
                package = %package.display(),
                kept = keep_count,
                pruned = deleted.len(),
                "backup package complete"
            );
            let bytes = std::fs::metadata(&package).ok().map(|m| m.len() as i64);
            // 摘要读失败不判这一趟失败：包已经落地了，拿「算不出摘要」把它判成没有备份，
            // 是拿被保护的东西换那张说明它的纸。留一条 warn，因为「没记」和「记了又对上」
            // 在账上是两种不同的缺席，而只有日志能说出这一趟属于哪种。
            let checksum = match package_digest(&package) {
                Ok(digest) => Some(digest),
                Err(e) => {
                    tracing::warn!(
                        package = %package.display(),
                        error = %e,
                        "备份：包写完了，但摘要算不出来，这一趟在账上不会有校验和"
                    );
                    None
                }
            };
            Ok(LeftBehind {
                package,
                bytes,
                checksum,
                coverage,
                kept_after,
                oldest_kept_at,
            })
        }
        Err(e) => {
            // 半成品 staging 必须清掉：留在原地会被当成可恢复包误用。
            cog_core::ignore_lost!(std::fs::remove_dir_all(staging));
            Err(e)
        }
    }
}

#[derive(Debug, Default)]
struct WalArchiverStats {
    current_wal_file: Option<String>,
    last_archived_wal: Option<String>,
    last_archived_time: Option<String>,
    failed_count: Option<i64>,
}

/// Read the primary's view of WAL archiving without failing the backup when the
/// role cannot see the statistics view: the package still carries whatever WAL
/// files the object store listed.
async fn wal_archiver_stats(pool: &PgPool) -> WalArchiverStats {
    let row = sqlx::query(
        "SELECT pg_walfile_name(pg_current_wal_lsn())::text AS current_wal_file, \
                (SELECT last_archived_wal FROM pg_stat_archiver) AS last_archived_wal, \
                (SELECT last_archived_time::text FROM pg_stat_archiver) AS last_archived_time, \
                (SELECT failed_count FROM pg_stat_archiver) AS failed_count",
    )
    .fetch_optional(pool)
    .await;
    match row {
        Ok(Some(row)) => {
            use sqlx::Row;
            WalArchiverStats {
                current_wal_file: row.try_get("current_wal_file").ok().flatten(),
                last_archived_wal: row.try_get("last_archived_wal").ok().flatten(),
                last_archived_time: row.try_get("last_archived_time").ok().flatten(),
                failed_count: row.try_get("failed_count").ok().flatten(),
            }
        }
        Ok(None) => WalArchiverStats::default(),
        Err(e) => {
            tracing::warn!(error = %e, "备份：pg_stat_archiver 读数读不出来，清单只留 WAL 文件计数");
            WalArchiverStats::default()
        }
    }
}

async fn run_backup_into(
    cfg: &BackupConfig,
    staging: &Path,
) -> Result<BackupManifest, Box<dyn std::error::Error>> {
    // 每一段取完就盖一个时刻。写在每段之后而不是统一在开头取：要量的是「这段
    // 数据是什么时候被取走的」，不是「这一跑什么时候开始」。
    let mut segments = Vec::new();
    let pool = PgPool::connect(&cfg.database_url).await?;
    cog_core::progress::beat(BACKUP_PROGRESS_TASK);
    let postgres = backup_postgres(&pool, &staging.join(PACKAGE_PG_DIR)).await?;
    segments.push(segment_stamp("postgres"));

    // WAL 归档：Patroni 主的 archive_command 经旁边车道上到对象存储，这里按同一个
    // 前缀取回进包。没配前缀、归档为空或对象存储不可读时清单不带这一段，由
    // `lossy_surfaces` 点名，不让「没归档」安静地读成「不需要」。
    // Both PG object-store legs (WAL segments and the physical base) need the
    // same backend; build it once and let a construction failure turn both
    // into named lossy surfaces instead of failing the whole backup.
    let object_backend: Option<std::sync::Arc<dyn cog_core::ObjectBackend>> = if cfg
        .wal_archive_prefix
        .is_some()
        || cfg.pg_basebackup_prefix.is_some()
        || cfg.seaweedfs_object_store
    {
        let config = crate::config_loader::load();
        match crate::object_store::backend(&config) {
            Ok(backend) => Some(backend),
            Err(e) => {
                tracing::warn!(error = %e, "备份：对象存储后端建不出来，WAL 与物理基线都按有损面点名");
                None
            }
        }
    } else {
        None
    };
    let postgres_wal = match (cfg.wal_archive_prefix.as_deref(), object_backend.as_ref()) {
        (Some(prefix), Some(backend)) => {
            let collected: Result<Option<WalArchiveReport>, Box<dyn std::error::Error>> = async {
                let tree = crate::pg_wal_archive::copy_archived_wal(
                    backend,
                    prefix,
                    &staging.join(PG_WAL_DIR),
                )
                .await?;
                if tree.files == 0 {
                    return Ok(None);
                }
                let newest_segment = tree.newest_segment.ok_or(
                    "WAL archive lists files but no 24-hex WAL segment: the package cannot pick a latest segment",
                )?;
                let stats = wal_archiver_stats(&pool).await;
                Ok(Some(WalArchiveReport {
                    files: tree.files,
                    bytes: tree.bytes,
                    newest_segment,
                    current_wal_file: stats.current_wal_file,
                    last_archived_wal: stats.last_archived_wal,
                    last_archived_time: stats.last_archived_time,
                    failed_count: stats.failed_count,
                }))
            }
            .await;
            match collected {
                Ok(found) => found,
                Err(e) => {
                    tracing::warn!(error = %e, "备份：WAL 归档取不进包，这一格按有损面点名");
                    None
                }
            }
        }
        _ => None,
    };
    if postgres_wal.is_some() {
        segments.push(segment_stamp("postgres-wal"));
    }
    let postgres_basebackup = match (cfg.pg_basebackup_prefix.as_deref(), object_backend.as_ref()) {
        (Some(prefix), Some(backend)) => {
            match crate::pg_wal_archive::fetch_basebackup(
                backend,
                prefix,
                &staging.join(PG_BASEBACKUP_DIR),
            )
            .await
            {
                Ok(Some(index)) => Some(PgBasebackupReport {
                    bytes: index.bytes,
                    sha256: index.sha256,
                    generated_at: index.generated_at,
                }),
                Ok(None) => None,
                Err(e) => {
                    tracing::warn!(error = %e, "备份：物理基线取不进包，这一格按有损面点名");
                    None
                }
            }
        }
        _ => None,
    };
    if postgres_basebackup.is_some() {
        segments.push(segment_stamp("postgres-basebackup"));
    }

    cog_core::progress::beat(BACKUP_PROGRESS_TASK);
    let qdrant = QdrantHttp::new(&cfg.qdrant_http_url)?;
    let qdrant_dir = staging.join(QDRANT_DIR);
    std::fs::create_dir_all(&qdrant_dir)?;
    let mut collections = Vec::new();
    for name in qdrant.collection_names().await? {
        collections.push(qdrant.snapshot_collection(&name, &qdrant_dir).await?);
    }
    segments.push(segment_stamp("qdrant"));
    cog_core::progress::beat(BACKUP_PROGRESS_TASK);

    // 对象层：备份进程只拿到 `data_dir`，读不到 `providers.storage.options.base_path`，
    // 所以按约定找 `<data_dir>/storage`。约定之外的部署——chart 默认的 seaweedfs 把对象
    // 放在它自己的卷里——这一棵根本不存在，而 `copy_tree` 对不存在的源返回 `(0, 0)`：
    // 「一个对象都没带」与「本来就没有对象」在清单上同形。所以缺席要落进
    // `lossy_surfaces` 点名，不能安静地记成 0 个文件。
    let objects_dir = local_objects_dir(&cfg.data_dir);
    let (files, bytes) = match &objects_dir {
        Some(src) => copy_tree(src, &staging.join(PACKAGE_OBJECTS_DIR).join(OBJECTS_SUBDIR))?,
        None => (0, 0),
    };
    segments.push(segment_stamp("objects"));
    cog_core::progress::beat(BACKUP_PROGRESS_TASK);
    // 独立 SeaweedFS 卷：对象元数据与旧对象不在 data_dir/storage 时，整树进包。
    // 目录声明了却读不到是损失，由 lossy_surfaces 点名，不静默记成 0。
    let seaweedfs = if cfg.seaweedfs_object_store {
        match object_backend.as_ref() {
            Some(backend) => {
                match copy_object_store_objects(backend, &staging.join(SEAWEEDFS_DIR)).await {
                    Ok(report) => {
                        segments.push(segment_stamp("seaweedfs"));
                        Some(report)
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "备份：SeaweedFS 对象走 S3 取不进包，这一格按有损面点名");
                        None
                    }
                }
            }
            None => None,
        }
    } else {
        match cfg.seaweedfs_dir.as_deref() {
            Some(src) if src.is_dir() => {
                let (files, bytes) = copy_tree(src, &staging.join(SEAWEEDFS_DIR))?;
                segments.push(segment_stamp("seaweedfs"));
                Some(ObjectsReport { files, bytes })
            }
            _ => None,
        }
    };
    cog_core::progress::beat(BACKUP_PROGRESS_TASK);
    let artifacts = collect_artifacts(cfg, staging, Some(&pool)).await?;
    segments.push(segment_stamp("artifacts"));
    cog_core::progress::beat(BACKUP_PROGRESS_TASK);

    // 进化 bare 仓：它不在数据根里，是独立的一卷，所以单独打成 git bundle。
    // 打包失败不让整次备份失败——没有 bundle 的包仍然救得回其余全部状态，而
    // 这一格的损失会在 manifest 的 `lossy_surfaces` 里被点名。相反，成功就必须
    // 在 manifest 里留下读数，恢复端才知道该把哪一份种回去。
    let evolution_bundle = match bundle_evolution(
        cfg.git_remote_dir.as_deref(),
        &staging.join(GIT_DIR),
    ) {
        Ok(report) => report,
        Err(e) => {
            tracing::warn!(error = %e, "备份：进化 bare 仓打不成 git bundle，这一格按有损面点名");
            None
        }
    };
    if evolution_bundle.is_some() {
        segments.push(segment_stamp("git-bundle"));
    }
    // etcd 快照不在任何数据根里：k3s server 把它写在自己的数据目录下，备份 Pod
    // 只读挂进来。取最新的一份进包；目录没配、不存在或为空，是「这份包没带」，
    // 由 lossy_surfaces 点名——不记成 0 字节，也不让出包失败（其余状态照旧救得回）。
    let etcd_snapshot =
        match copy_etcd_snapshot(cfg.etcd_snapshot_dir.as_deref(), &staging.join(ETCD_DIR)) {
            Ok(report) => report,
            Err(e) => {
                tracing::warn!(error = %e, "备份：etcd 快照拷不进包，这一格按有损面点名");
                None
            }
        };
    if etcd_snapshot.is_some() {
        segments.push(segment_stamp("etcd"));
    }
    // 渲染清单是控制面恢复所需的声明物：同一套渲染器在同一次备份里产出，
    // 失败时由有损面点名，而不是把一份旧清单冒充恢复输入。
    let rendered_manifests = match crate::render_manifests::render_yaml_for_backup() {
        Ok(yaml) => {
            let dir = staging.join(RENDER_DIR);
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(RENDER_MANIFESTS_FILE);
            std::fs::write(&path, yaml.as_bytes())?;
            let digest = package_digest(&path)?;
            let sha256 = digest
                .strip_prefix("sha256:")
                .unwrap_or(&digest)
                .to_string();
            segments.push(segment_stamp("rendered-manifests"));
            Some(RenderedManifestReport {
                bytes: yaml.len() as u64,
                sha256,
            })
        }
        Err(error) => {
            tracing::warn!(%error, "备份：渲染清单不能在备份进程内生成，这一格按有损面点名");
            None
        }
    };
    let git_mirror_lag = read_git_mirror_lag(cfg.git_remote_dir.as_deref());
    let bound = segment_skew_bound(cfg.run_deadline_seconds);
    if let Ok((first, last, skew)) = segment_span(&segments) {
        if skew > bound as i64 {
            // 包照打：一份偏差超界的包仍然比没有包强（PG 那一段本身是自洽的），
            // 而恢复端会拒绝它。这一行是给看日志的人的第一句信号。
            tracing::warn!(
                skew_seconds = skew,
                bound,
                first = %first,
                last = %last,
                "备份：几段数据相隔超过声明的界，恢复端会拒绝这个包"
            );
        }
    }

    // 实例身份不是凭证：从注入的身份环境变量取，不挂整片凭据卷。
    let fingerprint = std::env::var(cog_core::env::INSTANCE_FINGERPRINT)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());

    let seaweedfs_absent = seaweedfs.is_none();
    let mut surfaces = lossy_surfaces(
        evolution_bundle.is_some(),
        objects_dir.is_none(),
        etcd_snapshot.is_some(),
        seaweedfs_absent,
    );
    if postgres_wal.is_none() {
        surfaces.push(LossySurface {
            name: "postgres_wal".to_string(),
            lost: "PostgreSQL 连续 WAL 归档（这个包没有带 WAL 段）".to_string(),
            acceptable_because: "备份 Pod 没有配置 WAL 归档前缀，或对象存储里没有可读的 WAL 段；这时 PG 恢复点只剩包里的逻辑导出，RPO 退化为一个备份周期。点名它是为了不把「没有连续 WAL」读成「本来就无须 WAL」"
                .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    if postgres_basebackup.is_none() {
        surfaces.push(LossySurface {
            name: "postgres_basebackup".to_string(),
            lost: "PostgreSQL 物理基线备份（这个包没有带 base.tar.gz）".to_string(),
            acceptable_because: "备份 Pod 没有配置物理基线前缀，或对象存储里还没有上传过的基线与索引；此时 WAL 段没有可重放的物理起点，点名它是为了不把「没有物理基线」读成「不需要它」"
                .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    if rendered_manifests.is_none() {
        surfaces.push(LossySurface {
            name: "rendered-manifests".to_string(),
            lost: "渲染后的交付清单（这个包没有带 render/manifests.yaml）".to_string(),
            acceptable_because: "备份 Pod 没有拿到渲染输入，或渲染器拒绝生成；控制面仍可按 revision 重新渲染，但这张包本身不能证明恢复时的对象集与原包一致"
                .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    Ok(BackupManifest {
        version: env!("CARGO_PKG_VERSION").to_string(),
        revision: crate::build_info::GIT_REVISION.to_string(),
        instance_fingerprint: fingerprint,
        namespace: cfg.namespace.clone(),
        created_at: now_rfc3339(),
        // 凭证永不进包；保留字段只为读旧包时的形状兼容。
        secrets_keys: Vec::new(),
        postgres,
        qdrant: collections,
        objects: ObjectsReport { files, bytes },
        seaweedfs,
        artifacts,
        image: std::env::var(IMAGE_REF_ENV).unwrap_or_default(),
        schema_version: current_schema_version(),
        lossy_surfaces: surfaces,
        segments,
        max_segment_skew_seconds: bound,
        evolution_bundle,
        etcd_snapshot,
        postgres_wal,
        postgres_basebackup,
        control_plane: Some(ControlPlaneReport {
            rebuild_rev: crate::build_info::GIT_REVISION.to_string(),
            image_ref: std::env::var(IMAGE_REF_ENV).unwrap_or_default(),
            basis: "repository revision + deployment render inputs".to_string(),
        }),
        rendered_manifests,
        git_mirror_lag,
    })
}

/// 备份包的目录布局。出包、核包、恢复与演练各读一遍这些名字；各写一份字面量时，
/// 改名只会让其中一侧找不到东西，而「找不到」在几处读起来就是「这个包没有这一段」。
const MANIFEST_FILE: &str = "manifest.json";
const SECRETS_DIR: &str = "secrets";
const QDRANT_DIR: &str = "qdrant";
// cap: fixed — streaming multipart upload chunk size; bounds memory while the bytes sent stay identical
const SNAPSHOT_UPLOAD_CHUNK_BYTES: usize = 64 * 1024;

fn valid_qdrant_collection_name(name: &str) -> bool {
    valid_qdrant_segment(name)
}

fn valid_qdrant_segment(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}
const ARTIFACTS_DIR: &str = "artifacts";
const GIT_DIR: &str = "git";
const EVOLUTION_BUNDLE_FILE: &str = "evolution.bundle";

/// 包里的 PG 段：一份 `pg_dump` 与全部序列的 `setval` 语句。
const PACKAGE_PG_DIR: &str = "pg";
const ETCD_DIR: &str = "etcd";
const RENDER_DIR: &str = "render";
const RENDER_MANIFESTS_FILE: &str = "manifests.yaml";
/// Optional directory where restore places the package's rendered delivery
/// manifests for the control-plane leg; absent means leave them in the package.
const RESTORE_RENDER_DIR_ENV: &str = "COGNEVA_RESTORE_RENDER_DIR";
/// Package directory carrying the archived PostgreSQL WAL files.
const PG_WAL_DIR: &str = "postgres-wal";
/// Package directory carrying the physical PG basebackup tar.
const PG_BASEBACKUP_DIR: &str = "postgres-basebackup";

/// PG 段里那串序列语句的文件名。写包的一侧拼它，核包与恢复的一侧再拼一遍。
const SEQUENCES_FILE: &str = "sequences.sql";

/// 包里正文段：一段一个文件，名字是它的 oid。
///
/// 表行只存 oid，字节在 `pg_largeobject` 里。只导表不导大对象，恢复之后每一段
/// 正文都还是「有引用、没有字节」，而清单逐表逐行对得上——这是最坏的一种绿。
const LARGE_OBJECTS_DIR: &str = "largeobjects";

/// 读一段正文时一次取多少字节。
///
/// 一次数据库往返的载荷（`lo_get` 返回一个 `bytea`），与正文大小无关：正文多大
/// 由上游说了算，这个数只决定进程内存跟着走多远。
// cap: fixed — 一次 lo_get 往返的载荷（单值 bytea），与正文大小无关
// keep: 删掉后回到「一次 lo_get 往返的载荷（单值 bytea），与正文大小无关」所描述的情形；由这条约定兜住
const BODY_EXPORT_CHUNK: i32 = 1_048_576;

/// 数据根下装对象的那一级。
pub const OBJECTS_SUBDIR: &str = "storage";

/// 包里对象层的那一层。与 [`OBJECTS_SUBDIR`] 同名同构：恢复端按同一个相对布局
/// 把整棵抄回去，两边各写一份字面量只会在改名之后让恢复把对象放到别处——那边
/// 没有读者会报错，只是从此读不到对象。
pub(crate) const PACKAGE_OBJECTS_DIR: &str = "objects";

// cap: fixed — POSIX owner-only permission for files carrying secret material.
const SECRET_FILE_MODE: u32 = 0o600;
// cap: fixed — POSIX owner-only permission for credential directories.
const SECRET_DIR_MODE: u32 = 0o700;
/// 包里的独立 SeaweedFS 卷段（与数据根的 `objects` 段分开，恢复落点不同）。
const SEAWEEDFS_DIR: &str = "seaweedfs";

/// 对象层的本地子树，**只有它真在盘上**才算这个包该带走的东西。
///
/// 备份进程只拿得到数据根，读不到 `providers.storage.options.base_path`，所以按
/// 约定找 `<data_dir>/storage`。约定之外的部署里这一棵不存在，而 `copy_tree` 对
/// 不存在的源返回 `(0, 0)`——「一个对象都没带」与「本来就没有对象」在清单上同形，
/// 所以缺席要进 `lossy_surfaces`，不在这里安静地返回一个空结果。
fn local_objects_dir(data_dir: &Path) -> Option<PathBuf> {
    let dir = data_dir.join(OBJECTS_SUBDIR);
    dir.is_dir().then_some(dir)
}

/// 数据根下一级子目录在「换机」这件事上的待遇。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubdirClass {
    /// 包必须带走。带不走是这次备份的缺陷，不是可以接受的损失。
    Authoritative,
    /// 包不带，且换机后不重建也行——行则行在 `why` 上，不写在别处。
    Discardable,
}

/// 数据根下一级子目录的一条判词。
///
/// `name` 是子目录名本身，不是给人看的标题：判断面（`crates/cogneva/tests/
/// data_root_subdirs.rs`）拿它跟普查面逐字比对。`roots` 是它会出现的那些数据根
/// （主根、进化根）——同一个名字在两块卷上都出现时两边都得算。
///
/// `why` 回答的是「换机后少了它，为什么可以不补」。`Discardable` 的行没有 `why`
/// 就是一张「谁都没想过」的空分类，测试判红。
#[derive(Debug)]
pub struct DataRootSubdir {
    pub name: &'static str,
    pub roots: &'static [&'static str],
    pub class: SubdirClass,
    pub what: &'static str,
    pub why: &'static str,
}

/// 数据根下每一个一级子目录的判词，**闭集**。
///
/// 这张表存在的理由不是「给人查阅」，而是：数据根是「换机有没有丢东西」的实际
/// 边界，而它此前没有任何一处列过——新增一个子目录时，备份 Job 照旧绿、恢复演练
/// 照旧绿，包里就是少了一棵树。`warehouse/` 就是这么进来的：它是学习数仓的导出
/// 面，代码里写 `{data_dir}/warehouse`，在它出现之前没有任何一份清单提过它。
///
/// 所以判词的判据不是这张表自己：普查面从代码、应用配置、渲染清单三条来源把
/// 子目录**数出来**，再回这里找判词；找不着就是「有人新开了一个子目录而没人说
/// 过它换机怎么办」，红。反过来，表里有一行而普查面没有（`git-workdir`、
/// `pending-changes` 这类只在运行期出现、代码里由变量拼出来的），只是提示，不是红。
///
/// 这张表同时是 `lossy_surfaces()` 里「数据根下丢了什么」那一族的来源：
/// `Discardable` 的行会进包的损失清单，理由取这一行的 `why`。
pub const DATA_ROOT_SUBDIRS: &[DataRootSubdir] = &[
    DataRootSubdir {
        name: OBJECTS_SUBDIR,
        roots: &["main"],
        class: SubdirClass::Authoritative,
        what: "对象层（providers.storage.options.base_path）",
        why: "包里的 objects 段逐文件带走并计数",
    },
    DataRootSubdir {
        name: "policies",
        roots: &["main", "evolution"],
        class: SubdirClass::Authoritative,
        what: "策略库版本文件与 ACTIVE",
        why: "包里的 artifacts 段按「数据根 + 库名」逐库带走",
    },
    DataRootSubdir {
        name: "meta_learning",
        roots: &["main", "evolution"],
        class: SubdirClass::Authoritative,
        what: "决策统计快照",
        why: "包里的 artifacts 段带走，运行时正本是 PG 表，二者按格取大",
    },
    DataRootSubdir {
        name: "git-remote",
        roots: &["evolution"],
        class: SubdirClass::Authoritative,
        what: "进化的 bare 仓库",
        why: "整仓打成 git bundle 进包（`git/evolution.bundle`，恢复时种回）；\
              出包时打不成才退回 lossy_surfaces 点名",
    },
    DataRootSubdir {
        name: "git-mirror",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "worker 站宿主上的 release 仓库 bare 镜像",
        why: "mirror-git-remote 定时从公开远端重取；evolution standby 和工作区重建从它\n              取得源码，镜像丢失后重跑一次 timer 即重建",
    },
    DataRootSubdir {
        name: "workspace",
        roots: &["main"],
        class: SubdirClass::Authoritative,
        what: "WebUI 编辑器的用户工作区（{data_dir}/workspace/<user uuid>）",
        why: "包里的 artifacts/<root>/workspace 段整树带走，恢复端按文件数与字节数\
              核对后换回原位；用户在里面新建的文件没有第二个副本",
    },
    DataRootSubdir {
        name: "raw-logs",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "原始来源归档（raw_logger.base_dir）",
        why: "抽取结果已落 PG 的权威面；重抽取要从上游重抓，代价是时间不是数据",
    },
    DataRootSubdir {
        name: "warehouse",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "学习数仓的 JSONL 导出（{data_dir}/warehouse）",
        why: "它是 PG 与策略库的导出面，不是权威面；数据在来源与 PG 里",
    },
    DataRootSubdir {
        name: "landing",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "落地通道的每次落地记录与工作副本",
        why: "落地的结果以 git 提交与服务状态为准；这些文件是过程记录",
    },
    DataRootSubdir {
        name: "git-workdir",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "落地通道的共享 git 工作副本",
        why: "它是一次克隆的工作区，从远端仓库重新克隆即得",
    },
    DataRootSubdir {
        name: "pending-changes",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "还没投递出去的已生成变更（数据根下 pending-changes/，每条一个 json）",
        why: "已投递的以 change_ledger 与 git 上的提交为准；没投递的那次生成换机后\
              重跑一遍生成，代价是一次生成而不是系统缺一块",
    },
    DataRootSubdir {
        name: "eval",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "评测数据集（{data_dir}/eval/datasets）",
        why: "`deploy/scripts/fetch-benchmark-data.sh` 可从公开来源重取",
    },
    DataRootSubdir {
        name: "context-spill",
        roots: &["main"],
        class: SubdirClass::Discardable,
        what: "地板压进窗口时被截掉的那段任务正文（内容寻址，一条正文一个文件）",
        why: "原文就在任务行上，这里只是它的副本；换机后下一次同样的超界地板\
              写回同一个路径（文件名是正文的哈希）",
    },
];

/// 按子目录名取判词。
pub fn subdir_policy(name: &str) -> Option<&'static DataRootSubdir> {
    DATA_ROOT_SUBDIRS.iter().find(|row| row.name == name)
}

/// 本二进制带的最新 PG 迁移号。读不出来记 0（没声明），不让备份失败：
/// 迁移目录缺席是打包问题，应当由别处的门去红，不是让这一晚没有备份。
fn current_schema_version() -> i64 {
    let app_dir = cog_core::paths::app_dir();
    let dir = cog_storage::migrate::migrations_dir(&app_dir);
    match cog_storage::migrate::discover_up_migrations(&dir, cog_storage::migrate::Driver::Postgres)
    {
        Ok(migrations) => migrations.iter().map(|m| m.version).max().unwrap_or(0),
        Err(e) => {
            tracing::warn!(dir = %dir.display(), error = %e, "迁移目录读不出来，schema_version 记 0");
            0
        }
    }
}

/// 跨段偏差的界**就是这一趟运行自己的期限**，不是另一个人挑的数。
///
/// 段时刻是打包过程中逐段写下的，所以同一趟里首段与末段相距不可能超过这一趟跑了多久；
/// 而这一趟的期限（`run_deadline_seconds`，随运行行落进账本）正是它被允许跑多久的声明。
/// 于是界与期限是同一个数：换期限它跟着换，不需要一个「大对象层慢就调大」的旋钮——
/// 机器慢到段间隔超过期限时，该调的是期限本身，界自动跟上。
///
/// 超过它的含义也因此是确定的：这个包不是一趟运行能产出的东西（至少有一段来自别的
/// 一趟），或者那一趟跑过了它自己声明的期限。两种都不该被恢复端当成一份完整包。
///
/// 期限没有声明（<=0）时界也是 0：恢复端把「声明了分段却没有界」读作拒收，而不是
/// 拿一个编出来的数替它下判。
fn segment_skew_bound(run_deadline_seconds: i32) -> u64 {
    run_deadline_seconds.max(0) as u64
}

fn segment_stamp(name: &str) -> SegmentStamp {
    SegmentStamp {
        name: name.to_string(),
        at: now_rfc3339(),
    }
}

/// 首段、末段的段名与两者相距多少秒。段表为空时返回 None（旧格式）；时刻读不
/// 出来时返回 Err——一条读不出来的声明等于没声明，不能当成「没有偏差」。
fn segment_span(segments: &[SegmentStamp]) -> Result<(String, String, i64), String> {
    let mut first: Option<(String, DateTime<Utc>)> = None;
    let mut last: Option<(String, DateTime<Utc>)> = None;
    for s in segments {
        let at = DateTime::parse_from_rfc3339(&s.at)
            .map_err(|e| format!("分段 {} 的时刻读不出来：{e}", s.name))?
            .with_timezone(&Utc);
        if first.as_ref().is_none_or(|(_, t)| at < *t) {
            first = Some((s.name.clone(), at));
        }
        if last.as_ref().is_none_or(|(_, t)| at > *t) {
            last = Some((s.name.clone(), at));
        }
    }
    match (first, last) {
        (Some((fname, ft)), Some((lname, lt))) => Ok((fname, lname, (lt - ft).num_seconds())),
        _ => Err("分段表是空的".into()),
    }
}

/// 恢复前判跨段偏差。包是几段在不同时刻取的东西拼起来的，恢复端拿包自己声明的
/// 界去判：超过界就拒绝，而不是把不同时刻的段拼成一个「成功」。
///
/// 三条边界：旧包没有分段表（不判，留一条日志）；声明了分段却没声明界（拒绝——
/// 成对的声明只出现一半，读不出该按什么判）；时刻读不出来（拒绝）。
fn check_segment_skew(manifest: &BackupManifest) -> Result<(), String> {
    if manifest.segments.is_empty() {
        tracing::info!("包没有分段时刻声明（旧格式）：跨段偏差无从判");
        return Ok(());
    }
    if manifest.max_segment_skew_seconds == 0 {
        return Err("包声明了分段时刻却没有声明允许的跨段偏差".into());
    }
    let (first, last, skew) = segment_span(&manifest.segments)?;
    if skew > manifest.max_segment_skew_seconds as i64 {
        return Err(format!(
            "包的几段数据相隔 {skew}s，超过声明的界 {}s（{first} → {last}）",
            manifest.max_segment_skew_seconds
        ));
    }
    tracing::info!(
        skew_seconds = skew,
        bound = manifest.max_segment_skew_seconds,
        "跨段偏差在界内"
    );
    Ok(())
}

/// 这份包**没有**带走的东西。清单外的一律不许「默认可丢」。
///
/// 每一条都要能回答「换机后少了什么、为什么能接受」。加了新的外部依赖而这里
/// 没有对应的行，换机后那个面就是静默消失的——所以这里是一张按依赖来源写的
/// 闭集，不是一份事后的说明。
///
/// `bundle_present` 是包里到底有没有那份进化 bare 仓的 git bundle：带了就不该
/// 再把它列成损失，没带才是。这一格由出包时实测决定，不由这张表自己声称。
///
/// 凭证不在闭集里：内部密钥与带外凭证由各自的归属方在恢复时重新生成或签发，
/// 包内从不出现它们，所以这里没有 `credentials` 这一行。
/// 不可重建的权威面在 `lossy_surfaces` 里出现即表示这一段没有进包。
/// 它们是 A23 的拒绝面；`postgres_wal` / `postgres_basebackup` 属于恢复点
/// 机制而不是状态本身，缺了降低 RPO 但不让逻辑导出失真，由收尾提示跟进。
pub const AUTHORITATIVE_LOSSY_SURFACES: &[&str] = &[
    "objects",
    "seaweedfs",
    "etcd-snapshot",
    "rendered-manifests",
    "evolution-bare-repo",
];

/// 一个可重建面的重建路径与验证方式。`lossy_surfaces` 里所有
/// `SelfRebuilding` 的名字都必须能在这张表里找到，否则「可重建」只是
/// 一句没人能执行的声明。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebuildableSurface {
    pub name: &'static str,
    pub rebuild_path: &'static str,
    pub verification: &'static str,
}

pub const REBUILDABLE_SURFACES: &[RebuildableSurface] = &[
    RebuildableSurface {
        name: "nats",
        rebuild_path: "restart NATS; consumers reconnect and replay state from PG/object layer",
        verification: "NATS stream ready and consumers connected",
    },
    RebuildableSurface {
        name: "redis",
        rebuild_path: "restart Redis/Sentinel; leases, caches and counters are re-derived",
        verification: "Sentinel quorum and clients connected",
    },
    RebuildableSurface {
        name: "meilisearch",
        rebuild_path: "rebuild wiki text index from canonical object store on startup",
        verification: "Meilisearch healthy and index pages mirror canonical wiki objects",
    },
    RebuildableSurface {
        name: "cluster-registry",
        rebuild_path: "re-pull or rebuild images by digest/rev from public source",
        verification: "workload images pull and deployments reach ready",
    },
    RebuildableSurface {
        name: "git-mirror",
        rebuild_path: "mirror-git-remote timer refetches the public remote",
        verification: "bare mirror reachable and refs match remote",
    },
    RebuildableSurface {
        name: "raw-logs",
        rebuild_path: "re-extract from upstream; authoritative extraction is already in PG",
        verification: "re-extraction succeeds on demand",
    },
    RebuildableSurface {
        name: "warehouse",
        rebuild_path: "derive JSONL export from PG and policy stores",
        verification: "export rebuilds from authoritative sources",
    },
    RebuildableSurface {
        name: "landing",
        rebuild_path: "rebuild landing workspace from git commits and service state",
        verification: "landing records reconstruct from git/service state",
    },
    RebuildableSurface {
        name: "git-workdir",
        rebuild_path: "re-clone shared working copy from remote",
        verification: "working copy clones cleanly",
    },
    RebuildableSurface {
        name: "pending-changes",
        rebuild_path: "regenerate undelivered changes from task/source state",
        verification: "regeneration completes on demand",
    },
    RebuildableSurface {
        name: "eval",
        rebuild_path: "deploy/scripts/fetch-benchmark-data.sh refetches public datasets",
        verification: "evaluation Job reads the dataset",
    },
    RebuildableSurface {
        name: "context-spill",
        rebuild_path: "original text remains in the PG task row and is written back on next spill",
        verification: "task row exposes the original text",
    },
];

/// 严格无损恢复的门：返回缺失的不可重建面。空表才允许无覆盖恢复。
pub fn authoritative_surface_gaps(manifest: &BackupManifest) -> Vec<String> {
    let mut gaps: Vec<String> = Vec::new();
    let mut push_gap = |label: &str, detail: String| {
        if !gaps.iter().any(|g| g == label) {
            gaps.push(label.to_string());
            tracing::debug!(surface = label, %detail, "authoritative surface missing");
        }
    };
    if manifest.instance_fingerprint.trim().is_empty() || manifest.instance_fingerprint == "unknown"
    {
        push_gap(
            "instance-identity",
            "instance fingerprint is empty/unknown".into(),
        );
    }
    if manifest.postgres.tables.is_empty()
        && manifest.postgres.sequences == 0
        && manifest.postgres.large_objects.is_empty()
    {
        push_gap("postgres", "no PostgreSQL table/sequence exported".into());
    }
    if manifest.qdrant.is_empty() {
        push_gap("qdrant", "no Qdrant collection snapshot in package".into());
    }
    let objects_present = manifest.objects.files > 0
        || manifest
            .seaweedfs
            .as_ref()
            .is_some_and(|report| report.files > 0);
    if !objects_present {
        push_gap(
            "objects",
            "no application object storage (wiki/objects) in package".into(),
        );
    }
    if manifest.artifacts.is_empty() {
        push_gap(
            "artifacts",
            "no data-root artifact report in package".into(),
        );
    }
    if !manifest.artifacts.iter().any(|root| root.workspace_checked) {
        push_gap(
            "workspace",
            "workspace was not checked/recorded by this package".into(),
        );
    }
    if manifest.evolution_bundle.is_none() {
        push_gap(
            "evolution-bare-repo",
            "evolution bare repo git bundle absent".into(),
        );
    }
    if manifest.etcd_snapshot.is_none() {
        push_gap("etcd-snapshot", "etcd snapshot absent".into());
    }
    if manifest.rendered_manifests.is_none() {
        push_gap(
            "rendered-manifests",
            "rendered delivery manifests absent".into(),
        );
    }
    for surface in &manifest.lossy_surfaces {
        if AUTHORITATIVE_LOSSY_SURFACES.contains(&surface.name.as_str()) {
            push_gap(&surface.name, surface.lost.clone());
        }
    }
    gaps
}

/// 恢复默认拒绝：只要权威面缺失就退非零，点名缺了哪些；`allow_lossy`
/// 是显式覆盖，仍把缺失逐条写进日志，绝不静默。
pub fn lossless_restore_refusal(manifest: &BackupManifest, allow_lossy: bool) -> Option<String> {
    let gaps = authoritative_surface_gaps(manifest);
    if gaps.is_empty() || allow_lossy {
        return None;
    }
    Some(format!(
        "refusing lossy restore: package is missing authoritative surface(s): {}. \
         Restore only complete packages; pass --allow-lossy (or COGNEVA_RESTORE_ALLOW_LOSSY=1) \
         to explicitly accept data loss",
        gaps.join(", ")
    ))
}

/// 把 manifest 里的 SelfRebuilding 面映射为真实重建步骤；任何没有重建路径
/// 的 SelfRebuilding 声明直接报错，避免恢复看起来成功而没有人负责重建。
pub fn self_rebuilding_surface_plan(manifest: &BackupManifest) -> Result<Vec<String>, String> {
    let mut plan = Vec::new();
    for surface in &manifest.lossy_surfaces {
        if surface.recovery != SurfaceRecovery::SelfRebuilding {
            continue;
        }
        let Some(spec) = REBUILDABLE_SURFACES
            .iter()
            .find(|spec| spec.name == surface.name.as_str())
        else {
            return Err(format!(
                "surface {:?} is marked SelfRebuilding but has no rebuild path/verification",
                surface.name
            ));
        };
        plan.push(format!(
            "{}: rebuild via {}; verify {}",
            spec.name, spec.rebuild_path, spec.verification
        ));
    }
    Ok(plan)
}

fn lossy_surfaces(
    bundle_present: bool,
    objects_absent: bool,
    etcd_snapshot_present: bool,
    seaweedfs_absent: bool,
) -> Vec<LossySurface> {
    let mut surfaces: Vec<LossySurface> = [
        (
            "nats",
            "在途事件与 JetStream 里尚未被消费的消息",
            "事件是通知面，权威状态在 PG 与对象层；消费者重连后从权威状态重建",
            SurfaceRecovery::SelfRebuilding,
        ),
        (
            "redis",
            "缓存、租约与去重计数",
            "全部是可重建的派生状态；租约在重启后按既有规则重新竞争",
            SurfaceRecovery::SelfRebuilding,
        ),
        (
            "meilisearch",
            "搜索索引",
            "索引由权威数据重建，恢复后按索引任务重跑",
            SurfaceRecovery::SelfRebuilding,
        ),
        (
            "cluster-registry",
            "containerd 里已拉取的镜像层",
            "镜像是构建产物，不是权威面；由源码 rev 重建或从 release 重新拉取",
            SurfaceRecovery::SelfRebuilding,
        ),
    ]
    .into_iter()
    .map(|(name, lost, why, recovery)| LossySurface {
        name: name.to_string(),
        lost: lost.to_string(),
        acceptable_because: why.to_string(),
        recovery,
    })
    .collect();
    // 数据根下不带走的子目录，判词本来就和 `DATA_ROOT_SUBDIRS` 里那一行是同一句话。
    // 两处各写一份的结果已经出现过一次：同一条损失在两份清单里措辞不同，读者没法
    // 判断它们是同一件事还是两件。这里只取表里的那一行。
    for subdir in DATA_ROOT_SUBDIRS
        .iter()
        .filter(|row| row.class == SubdirClass::Discardable)
    {
        surfaces.push(LossySurface {
            name: subdir.name.to_string(),
            lost: subdir.what.to_string(),
            acceptable_because: subdir.why.to_string(),
            recovery: SurfaceRecovery::SelfRebuilding,
        });
    }
    if !bundle_present {
        surfaces.push(LossySurface {
            name: "evolution-bare-repo".to_string(),
            lost: "未推送到远端的进化 rev（这个包没有带 git bundle）".to_string(),
            acceptable_because:
                "已推的 rev 可从公开远端重取；未推的那部分确实是损失——出包时仓库还没 seed \
                 或 bundle 没打成，出包日志里有那一行告警"
                    .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    if objects_absent {
        surfaces.push(LossySurface {
            name: "objects".to_string(),
            lost: "对象层的全部对象（数据根下没有 `storage/` 这一棵子树）".to_string(),
            acceptable_because:
                "备份进程只拿到数据根，读不到 `providers.storage.options.base_path`，所以它按\
                 约定找 `<data_dir>/storage`。部署把对象放在别处时（例如独立 SeaweedFS\
                 卷），这一份 data 根下就没有 `storage/`；那份卷另由 `seaweedfs` 段带走。\
                 两处都读不到时，这里点名是为了不让「一份都没带」读成「本来就一个对象都没有」"
                    .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    if seaweedfs_absent {
        surfaces.push(LossySurface {
            name: "seaweedfs".to_string(),
            lost: "SeaweedFS 卷上的对象元数据与旧对象（这个包没有带独立海洋卷）".to_string(),
            acceptable_because: "备份 Pod 没挂到独立的 seaweedfs 数据卷时无法带走这份卷；挂到后按 \
                 seaweedfs 段整树进包并由恢复端核对文件数与字节数。点名它是为了不把\
                 「一份都没带」读成「本来就没有对象」"
                .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    if !etcd_snapshot_present {
        surfaces.push(LossySurface {
            name: "etcd-snapshot".to_string(),
            lost: "控制面 etcd 的最新快照（这个包没有带）".to_string(),
            acceptable_because:
                "出包宿主上有一个只读挂载的 k3s 快照目录；目录没配、为空或挂载失败时包里\
                 就不带它。站点级故障从快照重建控制面，所以这一格缺席要在恢复之前点名；\
                 宿主的 DR timer 另存了一份时，快照仍然拿得到"
                    .to_string(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
    }
    surfaces
}

/// 把进化 bare 仓的完整历史打成一个 git bundle 放进 staging。
///
/// `None` 有三种正当来源：部署里没有进化、仓库还没 seed、仓库还没有提交。三种
/// 都让 manifest 不带这一格，`lossy_surfaces` 会据此点名损失，恢复端也就知道
/// 包里没有可种的东西。打包失败走 `Err`，调用方记一条告警后按「没带」处理——
/// 没有 bundle 的包仍然救得回其余全部状态，让整晚的备份因此失败反而更糟。
fn bundle_evolution(
    dir: Option<&Path>,
    out_dir: &Path,
) -> Result<Option<EvolutionBundleReport>, Box<dyn std::error::Error>> {
    let Some(dir) = dir else {
        return Ok(None);
    };
    if !dir.join("HEAD").is_file() {
        tracing::info!(dir = %dir.display(), "进化 bare 仓还没 seed（没有 HEAD），这个包不带它");
        return Ok(None);
    }
    // 空仓（init 过但还没有提交）没有可打包的历史；`rev-parse --verify HEAD` 会
    // 非零退出，那不是错误，只是「还没有东西可带」。
    if !git_run(dir, &["rev-parse", "--verify", "HEAD"])?
        .status
        .success()
    {
        tracing::info!(dir = %dir.display(), "进化 bare 仓还没有提交，这个包不带它");
        return Ok(None);
    }
    std::fs::create_dir_all(out_dir)?;
    let bundle = out_dir.join(EVOLUTION_BUNDLE_FILE);
    let partial = out_dir.join("evolution.bundle.partial");
    cog_core::ignore_lost!(std::fs::remove_file(&partial));
    let partial_s = partial
        .to_str()
        .ok_or("bundle 路径不是 UTF-8，git 命令行给不出来")?;
    let bundle_s = bundle
        .to_str()
        .ok_or("bundle 路径不是 UTF-8，git 命令行给不出来")?;

    let built = (|| -> Result<EvolutionBundleReport, Box<dyn std::error::Error>> {
        git_ok(dir, &["bundle", "create", partial_s, "--all"])?;
        // 自己先验一遍：一个恢复端打不开的 bundle 比没有更坏——manifest 会说自己带了。
        git_ok(dir, &["bundle", "verify", partial_s])?;
        std::fs::rename(&partial, &bundle)?;

        let heads = git_ok(dir, &["bundle", "list-heads", bundle_s])?;
        let refs = heads
            .lines()
            .filter_map(|line| line.split_whitespace().nth(1))
            .filter(|refname| *refname != "HEAD")
            .count() as u64;
        let head = git_ok(dir, &["symbolic-ref", "-q", "HEAD"])
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        let commit = git_ok(dir, &["rev-parse", "HEAD"])?.trim().to_string();
        let bytes = std::fs::metadata(&bundle)?.len();
        Ok(EvolutionBundleReport {
            bytes,
            refs,
            head,
            commit,
        })
    })();
    let report = match built {
        Ok(report) => report,
        Err(error) => {
            cog_core::ignore_lost!(std::fs::remove_file(&partial));
            cog_core::ignore_lost!(std::fs::remove_file(&bundle));
            return Err(error);
        }
    };
    tracing::info!(
        dir = %dir.display(),
        bytes = report.bytes,
        refs = report.refs,
        head = %report.head,
        commit = %report.commit,
        "进化 bare 仓已打成 git bundle"
    );
    Ok(Some(report))
}

fn git_run(dir: &Path, args: &[&str]) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    Ok(std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()?)
}

fn git_ok(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let output = git_run(dir, args)?;
    if !output.status.success() {
        return Err(format!(
            "git {} 失败（{}）：{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// 把每个数据根的产物层抄进包，并留下逐库读数。
///
/// 抄 `policies/`、`meta_learning/decision_stats.json` 与 `workspace/`。写点已经是
/// tmp+fsync+rename，读者要么看到旧文件要么看到新文件；版本文件与 ACTIVE 之间
/// 仍可能隔一拍，清单因此把 head 与 active 分开记，恢复端按「active 指向的版本
/// 存在且 hash 对得上」判，不按「active 必须等于 head」。
async fn collect_artifacts(
    cfg: &BackupConfig,
    staging: &Path,
    pool: Option<&PgPool>,
) -> Result<Vec<ArtifactRootReport>, Box<dyn std::error::Error>> {
    let mut reports = Vec::new();
    for (root, dir) in cfg.data_roots() {
        let mut report = collect_artifact_root(&root, &dir, staging).await?;
        // 决策统计的运行时作者是库里的表；主数据根上的那份文件只是导出面。
        // 进包前由表重写一遍，停机期间停在卷上的旧文件才不会冒充当前证据。
        if root == "app" {
            if let Some(pool) = pool {
                export_decision_stats(pool, staging, &mut report).await;
            }
        }
        reports.push(report);
    }
    Ok(reports)
}

/// 用表里的行重写包内那份 `decision_stats.json`，并把读数换成本次写出的文件。
///
/// 卷上可能也有一份（没有库的进程写的，或者换成表之前留下的）。两边按
/// 「同一格取较大计数」合并，而不是二选一：计数只增不减，较大的一侧就是看得更多
/// 的那条历史，丢哪一边都等于把已经记下的证据删掉。
///
/// 表读不出来只告警、不判这次备份失败——同一个不对称：一份已经跑完的包不该
/// 因为它的一个说明面读不到而被扔掉。代价写在日志里：这时包内那份是卷上的文件，
/// 比表旧。
async fn export_decision_stats(pool: &PgPool, staging: &Path, report: &mut ArtifactRootReport) {
    use cog_core::DecisionStatsStore;

    let store = PostgresDecisionStatsStore::new(pool.clone());
    let cells = match store.load_all().await {
        Ok(cells) => cells,
        Err(e) => {
            tracing::warn!(
                error = %e,
                "备份：决策统计表读不出来，包内那份沿用卷上的文件（可能比表旧）"
            );
            return;
        }
    };

    let staged = staging
        .join(ARTIFACTS_DIR)
        .join("app")
        .join(cog_reflection::DATA_SUBDIR)
        .join(cog_reflection::DECISION_STATS_FILE);
    let file = std::fs::read_to_string(&staged).ok();
    let from_file = file.as_deref().map(file_group_count).unwrap_or(0);
    let Some(body) = merge_decision_stats(file.as_deref(), &cells) else {
        // 表和卷上都没有任何一格：包里不带这份文件，清单也不记它。
        return;
    };

    if let Some(parent) = staged.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            tracing::warn!(error = %e, path = %parent.display(), "备份：决策统计导出目录建不出来");
            return;
        }
    }
    if let Err(e) = std::fs::write(&staged, body.as_bytes()) {
        tracing::warn!(error = %e, path = %staged.display(), "备份：决策统计导出写不进去");
        return;
    }
    match decision_stats_counts(&body) {
        Ok((groups, trials)) => {
            report.decision_stats = Some(DecisionStatsReport {
                groups,
                trials,
                bytes: body.len() as u64,
            });
            tracing::info!(
                groups,
                trials,
                table_cells = cells.len(),
                file_groups = from_file,
                "备份：包内决策统计由表导出"
            );
        }
        Err(e) => tracing::warn!(error = %e, "备份：导出的决策统计读不回来"),
    }
}

/// (category, group) -> decision -> (attempts, successes)，按字符串有序：同一份
/// 证据必须导出同一个文件，否则排障时会把「什么都没变」读成「状态变了」。
type StatsTree = BTreeMap<String, BTreeMap<String, BTreeMap<String, (i64, i64)>>>;

/// 把卷上的旧文件与表里的行合成一份导出，空则回答 `None`。
///
/// 两边按「同一格取较大计数」合并，而不是二选一或相加：计数只增不减，较大的
/// 一侧就是看得更多的那条历史；相加则会在表与文件本来描述同一段历史时把它们
/// 数两遍。任何一边解析不了的格被跳过，不让一格坏数据带走整份导出。
fn merge_decision_stats(
    file: Option<&str>,
    cells: &[cog_core::DecisionStatCell],
) -> Option<String> {
    let mut merged: StatsTree = BTreeMap::new();
    if let Some(text) = file {
        if let Ok(doc) = serde_json::from_str::<serde_json::Value>(text) {
            if let Some(groups) = doc.get("groups").and_then(|g| g.as_array()) {
                for group in groups {
                    let Some(category) = group.get("category").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(key) = group.get("key").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(counts) = group.get("counts").and_then(|c| c.as_object()) else {
                        continue;
                    };
                    for (decision, pair) in counts {
                        let Some((a, s)) = pair
                            .as_array()
                            .and_then(|p| Some((p.first()?.as_i64()?, p.get(1)?.as_i64()?)))
                        else {
                            continue;
                        };
                        raise_cell(&mut merged, category, key, decision, a, s);
                    }
                }
            }
        }
    }
    for cell in cells {
        raise_cell(
            &mut merged,
            &cell.category,
            &cell.group_key,
            &cell.decision,
            cell.attempts,
            cell.successes,
        );
    }
    if merged.is_empty() {
        return None;
    }
    let groups: Vec<serde_json::Value> = merged
        .iter()
        .flat_map(|(category, by_key)| {
            by_key.iter().map(move |(key, decisions)| {
                let counts: serde_json::Map<String, serde_json::Value> = decisions
                    .iter()
                    .map(|(d, (a, s))| (d.clone(), serde_json::json!([a, s])))
                    .collect();
                serde_json::json!({"category": category, "key": key, "counts": counts})
            })
        })
        .collect();
    Some(serde_json::json!({"version": 1, "groups": groups}).to_string())
}

/// 文件里有几组。只用于日志里对照「表带来了几格、文件原来有几组」。
fn file_group_count(text: &str) -> usize {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|doc| doc.get("groups").and_then(|g| g.as_array().map(Vec::len)))
        .unwrap_or(0)
}

fn raise_cell(
    merged: &mut StatsTree,
    category: &str,
    key: &str,
    decision: &str,
    attempts: i64,
    successes: i64,
) {
    let entry = merged
        .entry(category.to_string())
        .or_default()
        .entry(key.to_string())
        .or_default()
        .entry(decision.to_string())
        .or_insert((attempts, successes));
    entry.0 = entry.0.max(attempts);
    entry.1 = entry.1.max(successes);
}

async fn collect_artifact_root(
    root: &str,
    dir: &Path,
    staging: &Path,
) -> Result<ArtifactRootReport, Box<dyn std::error::Error>> {
    let mut report = ArtifactRootReport {
        root: root.to_string(),
        data_dir: dir.display().to_string(),
        ..Default::default()
    };

    let policies_src = cog_reflection::policies_path(dir);
    if policies_src.is_dir() {
        report.policies_present = true;
        let dst = staging
            .join(ARTIFACTS_DIR)
            .join(root)
            .join(cog_reflection::POLICIES_SUBDIR);
        copy_policy_tree(&policies_src, &dst)?;
        report.policy_stores = describe_policy_stores(&policies_src).await?;
    }

    let stats_src = cog_reflection::decision_stats_path(dir);
    if stats_src.is_file() {
        let dst = staging
            .join(ARTIFACTS_DIR)
            .join(root)
            .join(cog_reflection::DATA_SUBDIR);
        std::fs::create_dir_all(&dst)?;
        std::fs::copy(&stats_src, dst.join(cog_reflection::DECISION_STATS_FILE))?;
        let bytes = std::fs::metadata(&stats_src)?.len();
        let text = std::fs::read_to_string(&stats_src)?;
        let (groups, trials) = decision_stats_counts(&text)?;
        report.decision_stats = Some(DecisionStatsReport {
            groups,
            trials,
            bytes,
        });
    }

    // 编辑器工作区整树进包。它不像策略库那样有「从哪重建」的第二条路：用户在
    // 里面新建的文件只有这一份，而机器换掉时数据根就是全部。逐文件复制，清单记
    // 下文件数与字节数，恢复端据此判「抄过去的这一份是不是当年那一份」。
    let workspace_src = cog_gateway::ide::workspace_root(dir);
    if workspace_src.is_dir() {
        let dst = staging
            .join(ARTIFACTS_DIR)
            .join(root)
            .join(cog_gateway::ide::WORKSPACE_SUBDIR);
        let (files, bytes) = copy_tree(&workspace_src, &dst)?;
        report.workspace = Some(WorkspaceReport { files, bytes });
    }
    report.workspace_checked = true;

    Ok(report)
}

/// 只抄策略库里的持久件：`ACTIVE` 与 `*.json`。`*.tmp` 是写到一半的临时文件，
/// 打进包里既没有读者，还会让恢复端把一次崩溃的残骸当成一个版本。
fn copy_policy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    for store in std::fs::read_dir(src)? {
        let store = store?;
        if !store.file_type()?.is_dir() {
            continue;
        }
        let to = dst.join(store.file_name());
        std::fs::create_dir_all(&to)?;
        for file in std::fs::read_dir(store.path())? {
            let file = file?;
            if !file.file_type()?.is_file() {
                continue;
            }
            let name = file.file_name();
            let name_str = name.to_string_lossy();
            if name_str == "ACTIVE" || name_str.ends_with(".json") {
                std::fs::copy(file.path(), to.join(&name))?;
            }
        }
    }
    Ok(())
}

/// 逐库读出「有几个版本、链头是谁、ACTIVE 是谁」。读不出来的原因进 `problem`，
/// 让备份照样完成、把破损留在清单里；演练会拿这份声明去包里复核，破损在那一跑
/// 变成红，而不是在这里静默丢掉。
async fn describe_policy_stores(
    policies_dir: &Path,
) -> Result<Vec<PolicyStoreReport>, Box<dyn std::error::Error>> {
    let store = cog_reflection::PolicyStore::new(policies_dir);
    let mut names = Vec::new();
    for entry in std::fs::read_dir(policies_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            if let Some(name) = entry.file_name().to_str() {
                names.push(name.to_string());
            }
        }
    }
    names.sort();

    let mut reports = Vec::new();
    for name in names {
        let versions = store.list_versions(&name).await?;
        let mut row = PolicyStoreReport {
            name: name.clone(),
            versions: versions.len() as u64,
            ..Default::default()
        };
        match versions.last().copied() {
            Some(head) => match store.load_version(&name, head).await? {
                Some(artifact) => {
                    row.head_version = head;
                    row.head_hash = artifact.hash;
                }
                None => row.problem = Some(format!("链头版本 {head:06} 读不出来")),
            },
            None => row.problem = Some("策略库里没有任何版本文件".into()),
        }
        let active_path = policies_dir.join(&name).join("ACTIVE");
        match std::fs::read_to_string(&active_path) {
            Ok(text) => match text.trim().parse::<u64>() {
                Ok(version) => {
                    row.active_version = version;
                    match store.load_version(&name, version).await? {
                        Some(artifact) => row.active_hash = artifact.hash,
                        None => {
                            row.problem =
                                Some(format!("ACTIVE 指向版本 {version:06}，但包里没有这个版本"))
                        }
                    }
                }
                Err(e) => row.problem = Some(format!("ACTIVE 不是版本号: {e}")),
            },
            Err(e) => row.problem = Some(format!("ACTIVE 读不出来: {e}")),
        }
        reports.push(row);
    }
    Ok(reports)
}

/// `decision_stats.json` 的形状：`{version, groups:[{category,key,counts:{"x":[attempts, successes]}}]}`。
/// 试验数取每条计数的第一格之和；第二格是成功数，不在这里用。
fn decision_stats_counts(text: &str) -> Result<(u64, u64), Box<dyn std::error::Error>> {
    let doc: serde_json::Value = serde_json::from_str(text)?;
    let groups = doc
        .get("groups")
        .and_then(|g| g.as_array())
        .ok_or("decision_stats.json 没有 groups 数组")?;
    let mut trials = 0u64;
    for group in groups {
        let counts = group
            .get("counts")
            .and_then(|c| c.as_object())
            .ok_or("decision_stats.json 的 group 缺 counts 对象")?;
        for pair in counts.values() {
            let first = pair
                .as_array()
                .and_then(|p| p.first())
                .and_then(serde_json::Value::as_u64)
                .ok_or("decision_stats.json 的 counts 必须是 [attempts, successes] 整数对")?;
            trials = trials.saturating_add(first);
        }
    }
    Ok((groups.len() as u64, trials))
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// 只数不搬：与 `copy_tree` 同一套口径（只算普通文件、只累加 `metadata().len()`），
/// 用在核包时量包内实测的 objects 段。
fn measure_tree(dir: &Path) -> std::io::Result<(u64, u64)> {
    if !dir.exists() {
        return Ok((0, 0));
    }
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(from) = stack.pop() {
        for entry in std::fs::read_dir(&from)? {
            let entry = entry?;
            let ty = entry.file_type()?;
            if ty.is_dir() {
                stack.push(entry.path());
            } else if ty.is_file() {
                bytes += entry.metadata()?.len();
                files += 1;
                cog_core::progress::beat(DATA_PROGRESS_TASK);
            } else if ty.is_symlink() {
                tracing::warn!(
                    path = %entry.path().display(),
                    "measure_tree: symlink skipped; only regular files are counted"
                );
            }
        }
    }
    Ok((files, bytes))
}

/// 数一个 `COPY ... WITH (FORMAT csv, HEADER true)` 导出文件里有几**条数据行**
/// （表头那一条不算）。
///
/// 不能直接数换行：CSV 字段里可以嵌换行（文本列里带 `\n` 很常见），Postgres 会
/// 把这种字段整体加上引号，于是「文件里的换行数」比「记录数」多，拿它当行数会
/// 在一批合法包上误报。这里按 RFC4180 的状态机走一遍：引号里的换行不算记录界，
/// 引号里成对的 `""` 是一个转义引号。流式读，因为 metrics 表的 CSV 可达数百 MB。
fn count_csv_rows(path: &Path) -> std::io::Result<i64> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut in_quotes = false;
    // 引号里刚读到一个 `"`，它到底是「转义引号的前半个」还是「字段结束」要看
    // 下一个字节，跨缓冲区也不能丢，所以它是持久的。
    let mut saw_quote = false;
    let mut newlines: i64 = 0;
    let mut last_byte = None;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        // 数一张大表的行要整份读过去：每读一块记一拍，演练的存活探针才看得见
        // 「还在数」，而不是把一条正常的逐表对数读成静默卡死。
        cog_core::progress::beat(DATA_PROGRESS_TASK);
        for &b in &buf[..n] {
            last_byte = Some(b);
            if in_quotes {
                if saw_quote {
                    saw_quote = false;
                    if b == b'"' {
                        continue; // "" → 一个转义引号，仍在引号里
                    }
                    in_quotes = false; // 字段在这里收尾，这一字节按引号外处理
                } else if b == b'"' {
                    saw_quote = true;
                    continue;
                } else {
                    continue;
                }
            }
            if b == b'"' {
                in_quotes = true;
            } else if b == b'\n' {
                newlines += 1;
            }
        }
    }
    if in_quotes {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "CSV ends inside a quoted field",
        ));
    }
    if last_byte.is_some() && last_byte != Some(b'\n') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "CSV does not end with a newline",
        ));
    }
    // 表头也占一行；COPY TO STDOUT 每行都以换行收尾，故数据行 = 换行数 - 1。
    Ok((newlines - 1).max(0))
}

/// 核包：把包里**实测**到的东西与 manifest **声明**的逐段比。不一致就退非零，
/// 恢复一个内容与清单对不上的包比拒绝它更危险——`restore_postgres` 第一步是
/// `TRUNCATE`，被删掉的是当前库；而一份截断的 CSV 会让一张表只灌回一半。
///
/// 只核 manifest 声明到的段；某段在 manifest 里是空的（旧格式整段没写），按
/// 「当年没声明这一段」跳过——缺段不是错。声明了却不符才是错。
fn verify_package_against_manifest(
    pkg_dir: &Path,
    manifest: &BackupManifest,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut problems: Vec<String> = Vec::new();

    let mut seen_tables = std::collections::BTreeSet::new();
    for table in &manifest.postgres.tables {
        if let Err(error) = validate_table_name(&table.name) {
            problems.push(format!("pg: {error}"));
            continue;
        }
        if !seen_tables.insert(table.name.as_str()) {
            problems.push(format!(
                "pg: table {:?} is declared more than once in the manifest",
                table.name
            ));
        }
    }
    let mut seen_artifact_roots = std::collections::BTreeSet::new();
    for root in &manifest.artifacts {
        if !is_plain_file_name(&root.root) {
            problems.push(format!(
                "artifacts: root name {:?} is not a plain path segment",
                root.root
            ));
        } else if !seen_artifact_roots.insert(root.root.as_str()) {
            problems.push(format!(
                "artifacts: root {:?} is declared more than once",
                root.root
            ));
        }
    }

    // postgres：声明的表集与包内 `pg/public.<表>.csv` 集相等，且每张表的行数与
    // 声明一致；`sequences.sql` 的语句数等于声明的序列数。
    if !manifest.postgres.tables.is_empty()
        || manifest.postgres.sequences > 0
        || !manifest.postgres.large_objects.is_empty()
    {
        let pg_dir = pkg_dir.join(PACKAGE_PG_DIR);
        let declared: BTreeMap<&str, i64> = manifest
            .postgres
            .tables
            .iter()
            .map(|t| (t.name.as_str(), t.rows))
            .collect();
        let mut found: BTreeMap<String, i64> = BTreeMap::new();
        if pg_dir.is_dir() {
            for entry in std::fs::read_dir(&pg_dir)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(table) = name
                    .strip_prefix("public.")
                    .and_then(|rest| rest.strip_suffix(".csv"))
                {
                    let rows = count_csv_rows(&pg_dir.join(&name))?;
                    found.insert(table.to_string(), rows);
                }
            }
        }
        for (table, rows) in &declared {
            match found.get(*table) {
                None => problems.push(format!(
                    "pg: declared table {table:?} is not in the package"
                )),
                Some(f) if f != rows => problems.push(format!(
                    "pg: table {table:?} declared {rows} row(s), package holds {f}"
                )),
                Some(_) => {}
            }
        }
        for table in found.keys() {
            if !declared.contains_key(table.as_str()) {
                problems.push(format!(
                    "pg: package table {table:?} is not in the manifest"
                ));
            }
        }
        let seq_path = pg_dir.join(SEQUENCES_FILE);
        let seqs = if seq_path.exists() {
            std::fs::read_to_string(&seq_path)?
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        } else {
            0
        };
        if seqs != manifest.postgres.sequences {
            problems.push(format!(
                "pg: manifest declares {} sequence(s), sequences.sql holds {seqs}",
                manifest.postgres.sequences
            ));
        }
        // 正文段：声明的 oid 集与包内文件集相等，每段字节数相等。只核表行的那一版
        // 让一份「表全、正文全丢」的包读起来是完整的——行在，字节没了。
        if !manifest.postgres.large_objects.is_empty() {
            let lo_dir = pg_dir.join(LARGE_OBJECTS_DIR);
            let mut found: BTreeMap<u32, u64> = BTreeMap::new();
            if lo_dir.is_dir() {
                for entry in std::fs::read_dir(&lo_dir)? {
                    let entry = entry?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if let Some(oid) = name
                        .strip_suffix(".bin")
                        .and_then(|s| s.parse::<u32>().ok())
                    {
                        found.insert(oid, entry.metadata()?.len());
                    }
                }
            }
            let mut seen_oids = std::collections::BTreeSet::new();
            for declared in &manifest.postgres.large_objects {
                if !seen_oids.insert(declared.oid) {
                    problems.push(format!(
                        "pg: large object {} is declared more than once",
                        declared.oid
                    ));
                    continue;
                }
                match found.get(&declared.oid) {
                    None => problems.push(format!(
                        "pg: declared body {} is not in the package",
                        declared.oid
                    )),
                    Some(len) if *len != declared.bytes => problems.push(format!(
                        "pg: body {} declared {} byte(s), package holds {len}",
                        declared.oid, declared.bytes
                    )),
                    Some(_) => {}
                }
            }
            for oid in found.keys() {
                if !manifest
                    .postgres
                    .large_objects
                    .iter()
                    .any(|d| d.oid == *oid)
                {
                    problems.push(format!("pg: package body {oid} is not in the manifest"));
                }
            }
        }
    }

    // qdrant：声明的集合集与包内 `qdrant/<集合>.snapshot` 集相等。快照的
    // 服务端名字（`snapshot`）落进文件后无从复算，只核文件在不在。
    if !manifest.qdrant.is_empty() {
        let qdrant_dir = pkg_dir.join(QDRANT_DIR);
        let mut found: BTreeMap<String, ()> = BTreeMap::new();
        if qdrant_dir.is_dir() {
            for entry in std::fs::read_dir(&qdrant_dir)? {
                let entry = entry?;
                if !entry.file_type()?.is_file() {
                    continue;
                }
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(collection) = name.strip_suffix(".snapshot") {
                    found.insert(collection.to_string(), ());
                }
            }
        }
        let mut seen_qdrant = std::collections::BTreeSet::new();
        for report in &manifest.qdrant {
            if !seen_qdrant.insert(report.name.as_str()) {
                problems.push(format!(
                    "qdrant: collection {:?} is declared more than once",
                    report.name
                ));
                continue;
            }
            if !valid_qdrant_collection_name(&report.name) {
                problems.push(format!(
                    "qdrant: collection name {:?} is not a safe path segment",
                    report.name
                ));
                continue;
            }
            if !found.contains_key(&report.name) {
                problems.push(format!(
                    "qdrant: declared collection {:?} has no {}.snapshot in the package",
                    report.name, report.name
                ));
            }
        }
        for collection in found.keys() {
            if !manifest.qdrant.iter().any(|r| &r.name == collection) {
                problems.push(format!(
                    "qdrant: package holds a {collection}.snapshot the manifest does not declare"
                ));
            }
        }
    }

    // objects：声明的文件数与字节数与包内实测一致。两个数都为 0 视作没有这一段
    // （旧格式），跳过——不然一个真有对象的包会拿默认值去撞一次误报。
    if manifest.objects.files != 0 || manifest.objects.bytes != 0 {
        let (files, bytes) = measure_tree(&pkg_dir.join(PACKAGE_OBJECTS_DIR).join(OBJECTS_SUBDIR))?;
        if files != manifest.objects.files || bytes != manifest.objects.bytes {
            problems.push(format!(
                "objects: manifest declares {} file(s)/{} byte(s), package holds {files}/{bytes}",
                manifest.objects.files, manifest.objects.bytes
            ));
        }
    }

    if let Some(report) = &manifest.seaweedfs {
        let (files, bytes) = measure_tree(&pkg_dir.join(SEAWEEDFS_DIR))?;
        if files != report.files || bytes != report.bytes {
            problems.push(format!(
                "seaweedfs: manifest declares {} file(s)/{} byte(s), package holds {files}/{bytes}",
                report.files, report.bytes
            ));
        }
    }

    if let Some(report) = &manifest.postgres_wal {
        let (files, bytes) = measure_tree(&pkg_dir.join(PG_WAL_DIR))?;
        if files != report.files || bytes != report.bytes {
            problems.push(format!(
                "postgres_wal: manifest declares {} file(s)/{} byte(s), package holds {files}/{bytes}",
                report.files, report.bytes
            ));
        }
        if !report.newest_segment.is_empty() {
            if !is_plain_file_name(&report.newest_segment) {
                problems.push(format!(
                    "postgres_wal: newest segment {:?} is not a plain file name",
                    report.newest_segment
                ));
            } else if !pkg_dir
                .join(PG_WAL_DIR)
                .join(&report.newest_segment)
                .is_file()
            {
                problems.push(format!(
                    "postgres_wal: newest segment {:?} is not in the package",
                    report.newest_segment
                ));
            }
        }
    }

    if let Some(report) = &manifest.postgres_basebackup {
        let path = pkg_dir
            .join(PG_BASEBACKUP_DIR)
            .join(crate::pg_wal_archive::PG_BASEBACKUP_TAR);
        match std::fs::metadata(&path) {
            Err(_) => problems.push(
                "postgres_basebackup: manifest declares a base backup but the package does not hold base.tar.gz"
                    .to_string(),
            ),
            Ok(meta) if meta.len() != report.bytes => problems.push(format!(
                "postgres_basebackup: declared {} byte(s), package holds {}",
                report.bytes,
                meta.len()
            )),
            Ok(_) => {
                let digest = package_digest(&path)?;
                if digest != format!("sha256:{}", report.sha256) {
                    problems.push(format!(
                        "postgres_basebackup: digest {digest} does not match the declared {}",
                        report.sha256
                    ));
                }
            }
        }
    }

    // etcd：声明的快照必须在包里，字节数与摘要都要对得上——一份被截断的快照
    // 在文件系统上「在」，在恢复那一刻却不是一个能读的恢复点。
    if let Some(report) = &manifest.etcd_snapshot {
        if !is_plain_file_name(&report.name) {
            problems.push(format!(
                "etcd: snapshot name {:?} is not a plain file name",
                report.name
            ));
        } else {
            let path = pkg_dir.join(ETCD_DIR).join(&report.name);
            match std::fs::symlink_metadata(&path) {
                Err(_) => problems.push(format!(
                    "etcd: manifest declares snapshot {:?} but the package does not hold it",
                    report.name
                )),
                Ok(meta) if !meta.file_type().is_file() => problems.push(format!(
                    "etcd: snapshot {:?} is not a regular file",
                    report.name
                )),
                Ok(meta) if meta.len() != report.bytes => problems.push(format!(
                    "etcd: snapshot {:?} declared {} byte(s), package holds {}",
                    report.name,
                    report.bytes,
                    meta.len()
                )),
                Ok(_) => {
                    let digest = package_digest(&path)?;
                    if digest != report.digest {
                        problems.push(format!(
                            "etcd: snapshot {:?} digest {} does not match the declared {}",
                            report.name, digest, report.digest
                        ));
                    }
                }
            }
        }
    }

    if let Some(report) = &manifest.rendered_manifests {
        let path = pkg_dir.join(RENDER_DIR).join(RENDER_MANIFESTS_FILE);
        match std::fs::symlink_metadata(&path) {
            Err(_) => problems.push(
                "rendered_manifests: manifest declares rendered manifests but the package does not hold render/manifests.yaml"
                    .to_string(),
            ),
            Ok(meta) if !meta.file_type().is_file() => problems.push(
                "rendered_manifests: render/manifests.yaml is not a regular file".to_string(),
            ),
            Ok(meta) if meta.len() != report.bytes => problems.push(format!(
                "rendered_manifests: declared {} byte(s), package holds {}",
                report.bytes,
                meta.len()
            )),
            Ok(_) => {
                let digest = package_digest(&path)?;
                if digest != format!("sha256:{}", report.sha256) {
                    problems.push(format!(
                        "rendered_manifests: digest {digest} does not match the declared {}",
                        report.sha256
                    ));
                }
            }
        }
    }

    // secrets：声明里每个键都属于某个对象，包内该对象的 `<对象名>.yaml` 必须在。
    // 只核对象粒度——键的内容是 base64，写进 manifest 的只有键名清单。
    if !manifest.secrets_keys.is_empty() {
        let secrets_dir = pkg_dir.join(SECRETS_DIR);
        let mut declared_objects: BTreeMap<String, ()> = BTreeMap::new();
        for key in &manifest.secrets_keys {
            if let Some((object, _)) = key.split_once('/') {
                declared_objects.insert(object.to_string(), ());
            }
        }
        for object in declared_objects.keys() {
            if !secrets_dir.join(format!("{object}.yaml")).is_file() {
                problems.push(format!(
                    "secrets: manifest lists keys of object {object:?} but the package has no {object}.yaml"
                ));
            }
        }
    }

    // 进化 bare 仓的 bundle：清单说带了，包里就必须是那一份；字节数对不上
    // 与「文件不在」是两种不同的坏，分开说。内容能不能打开由种子那一步用
    // `git bundle verify` 判——那是唯一会真正消费它的地方。
    if let Some(bundle) = &manifest.evolution_bundle {
        let path = pkg_dir.join(GIT_DIR).join(EVOLUTION_BUNDLE_FILE);
        match std::fs::metadata(&path) {
            Ok(meta) if meta.len() == bundle.bytes => {}
            Ok(meta) => problems.push(format!(
                "git: manifest declares {} byte(s) for evolution.bundle, package holds {}",
                bundle.bytes,
                meta.len()
            )),
            Err(_) => problems.push(
                "git: manifest reports an evolution bundle but the package has no \
                 git/evolution.bundle"
                    .to_string(),
            ),
        }
    }

    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "package does not match its manifest ({}):\n  - {}",
            pkg_dir.display(),
            problems.join("\n  - ")
        )
        .into())
    }
}

/// 恢复收尾的那一句。
///
/// `restore complete` 对两份完全不同的包是同一句话：一份把该带的都带回来了，另一份
/// 按清单就没带对象层、没带凭证。清单里的 `lossy_surfaces` 恰恰是出包那一刻对「这个
/// 包不带走什么」的声明，而恢复端此前从不读它——于是换机之后要单独补的那几样，只能
/// 靠操作者自己去翻包里的 manifest.json 才看得见。所以收尾把要人动手的面跟在后面。
///
/// 只点 [`SurfaceRecovery::NeedsFollowUp`] 那些：nats / redis / meilisearch 每次恢复
/// 都缺席，把它们也列上会让这句话每次都亮，读的人很快就不再读它。
fn restore_summary(manifest: &BackupManifest) -> String {
    let follow_up: Vec<&str> = manifest
        .lossy_surfaces
        .iter()
        .filter(|s| s.recovery == SurfaceRecovery::NeedsFollowUp)
        .map(|s| s.name.as_str())
        .collect();
    if follow_up.is_empty() {
        return "restore complete".to_string();
    }
    format!(
        "restore complete, but these surfaces still need someone to act: {} (the reasons were logged per surface before the restore started)",
        follow_up.join(", ")
    )
}

/// 恢复入口：`pkg` 可为 .tar.zst 或已解包目录。逐段恢复存在的部分，
/// 缺段记日志不判负——包可能来自只备份了部分段的旧版本。
///
/// 动手恢复之前先拿 manifest 逐段核包（`verify_package_against_manifest`）：
/// 内容与清单对不上就退非零，绝不带着分歧走到 `TRUNCATE` 那一步。
/// 包里会落到哪些表、这些表在这个库此刻各有多少行。
async fn existing_rows_for_package(
    pool: &PgPool,
    pkg_pg_dir: &Path,
) -> Result<Vec<(String, i64)>, Box<dyn std::error::Error>> {
    let mut tables = Vec::new();
    for entry in std::fs::read_dir(pkg_pg_dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix("public.") {
            if let Some(table) = rest.strip_suffix(".csv") {
                validate_table_name(table)?;
                tables.push(table.to_string());
            }
        }
    }
    tables.sort_unstable();
    let mut counts = Vec::new();
    for table in tables {
        // 关系行数的唯一一把尺子：与面板、备份读数读的是同一句 SQL。
        let sql = cog_core::sql::relation_rows_sql(&table);
        match sqlx::query_scalar::<_, i64>(&sql).fetch_one(pool).await {
            Ok(rows) => counts.push((table, rows)),
            // 表在这个库不存在：包里的行不会覆盖任何东西。
            Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("42P01") => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(counts)
}

/// 覆盖判据：非空且没有显式接受时，把将被覆盖的表与行数点名。
fn overwrite_refusal(counts: &[(String, i64)], overwrite: bool) -> Option<String> {
    if overwrite {
        return None;
    }
    let filled: Vec<String> = counts
        .iter()
        .filter(|(_, rows)| *rows > 0)
        .map(|(table, rows)| format!("{table} ({rows})"))
        .collect();
    if filled.is_empty() {
        return None;
    }
    Some(format!(
        "restore would overwrite rows that are already in this database ({}). \
         Nothing has been loaded. Pass --overwrite if replacing them is intended",
        filled.join(", ")
    ))
}

pub async fn run_restore(pkg: &Path, overwrite: bool) -> Result<(), Box<dyn std::error::Error>> {
    run_restore_with_options(pkg, overwrite, false).await
}

pub async fn run_restore_with_options(
    pkg: &Path,
    overwrite: bool,
    allow_lossy: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let database_url = std::env::var(cog_core::env::DATABASE_URL)
        .map_err(|_| "COGNEVA_DATABASE_URL is required for restore")?;
    let data_dir = PathBuf::from(cog_core::paths::data_dir());

    let extract_root = if pkg.is_dir() {
        None
    } else {
        let root = std::env::temp_dir().join(format!("cogneva-restore-{}", uuid::Uuid::new_v4()));
        Some((root.clone(), untar_package(pkg, &root)?))
    };
    let pkg_dir = match &extract_root {
        Some((_, dir)) => dir.clone(),
        None => pkg.to_path_buf(),
    };

    let manifest_path = pkg_dir.join(MANIFEST_FILE);
    if !manifest_path.exists() {
        return Err(format!("{} missing manifest.json", pkg_dir.display()).into());
    }
    let manifest: BackupManifest = serde_json::from_str(&std::fs::read_to_string(&manifest_path)?)?;
    tracing::info!(
        version = %manifest.version,
        revision = %manifest.revision,
        instance = %manifest.instance_fingerprint,
        created_at = %manifest.created_at,
        "restoring package"
    );
    // 清单说这个包里有什么，此刻盘上是事实——两者对不上就停在这里。
    verify_package_against_manifest(&pkg_dir, &manifest)?;
    // 再判代次：包里的字节装得下，不代表本二进制认得它们。
    check_provenance(&manifest)?;
    check_segment_skew(&manifest)?;
    // 不可重建面缺失：默认拒绝，只有显式 allow_lossy 才继续并留下警告。
    let gaps = authoritative_surface_gaps(&manifest);
    if let Some(refusal) = lossless_restore_refusal(&manifest, allow_lossy) {
        return Err(refusal.into());
    }
    if !gaps.is_empty() && allow_lossy {
        tracing::warn!(
            surfaces = %gaps.join(", "),
            "restoring a package with missing authoritative surfaces because allow_lossy was explicitly set"
        );
    }
    // 所有 SelfRebuilding 声明必须有可执行的重建路径与验证方式。
    let rebuild_plan = self_rebuilding_surface_plan(&manifest)
        .map_err(|e| format!("rebuildable surfaces are not executable: {e}"))?;
    // 清单点名过的损失，在动手之前逐条说清。恢复完再报就晚了：那几样是换机之后
    // 要另外补的东西，操作者得在恢复还没开始时就看见。
    for surface in &manifest.lossy_surfaces {
        tracing::warn!(
            surface = %surface.name,
            lost = %surface.lost,
            acceptable_because = %surface.acceptable_because,
            recovery = ?surface.recovery,
            "this package did not carry this surface"
        );
    }
    for line in &rebuild_plan {
        tracing::info!(plan = %line, "rebuildable surface plan");
    }

    // Control plane first: rendered manifests and the etcd snapshot are laid
    // down before the data plane so a failure later cannot leave app state
    // restored onto a control plane that was never put back.
    restore_rendered_manifests(&pkg_dir, &manifest)?;
    restore_etcd_snapshot(&pkg_dir, &manifest)?;

    let pg_dir = pkg_dir.join(PACKAGE_PG_DIR);
    if pg_dir.exists() {
        let pool = PgPool::connect(&database_url).await?;
        // 动作之前先判一次会不会永久失去什么：恢复是往**这个库**里装，目标表里
        // 已有的行会被覆盖。装了哪些、覆盖了多少，动手之前点名；没有显式接受就
        // 停在这里——演练恢复进的是空库，因此照常通过。
        let counts = existing_rows_for_package(&pool, &pg_dir).await?;
        if let Some(refusal) = overwrite_refusal(&counts, overwrite) {
            return Err(refusal.into());
        }
        let report = restore_postgres(&pool, &pg_dir).await?;
        tracing::info!(
            tables = report.tables.len(),
            recomputed = report.recomputed.len(),
            "postgres restored"
        );
        if !report.tables_without_a_home.is_empty() {
            // 恢复进程的日志是操作者唯一的现场：这些表的数据没有回来，说清是哪几张。
            tracing::warn!(
                tables = %report.tables_without_a_home.join(","),
                "these package tables no longer exist in this schema and their rows were not restored"
            );
        }
    }

    let qdrant_dir = pkg_dir.join(QDRANT_DIR);
    if qdrant_dir.exists() {
        let qdrant_http_url = std::env::var(QDRANT_HTTP_URL_ENV)
            .map_err(|_| "package has qdrant snapshots but COGNEVA_QDRANT_HTTP_URL is unset")?;
        let qdrant = QdrantHttp::new(&qdrant_http_url)?;
        for entry in std::fs::read_dir(&qdrant_dir)? {
            let entry = entry?;
            if !entry.file_type()?.is_file() {
                continue;
            }
            let path = entry.path();
            if let Some(name) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".snapshot"))
            {
                if !valid_qdrant_collection_name(name) {
                    return Err(format!(
                        "qdrant snapshot file name {name:?} is not a safe collection name"
                    )
                    .into());
                }
                qdrant.upload_snapshot(name, &path).await?;
                tracing::info!(collection = name, "qdrant collection restored");
            }
        }
    }

    restore_application_objects(&pkg_dir, &data_dir, &manifest)?;
    restore_seaweedfs(&pkg_dir, &manifest).await?;

    // 产物层最后恢复，恢复不了就让整次恢复失败：包里的策略库与决策统计是
    // 进化状态的权威面，缺了它们「恢复成功」只是一句结论。
    let artifact_readings = restore_artifacts(&pkg_dir, &manifest, &data_dir).await?;
    for reading in &artifact_readings {
        tracing::info!(reading = %reading, "artifact restored");
    }

    // 进化 bare 仓的未推 rev 只在这个包里有：种回去必须发生在部署器重新启动之前
    // （恢复脚本此刻正把写者停在 0 副本上），否则它先从一个只有公开 rev 的基线
    // 起步，而那之后没有任何读数会说少过东西。
    seed_evolution_bundle(&pkg_dir, &manifest)?;

    if let Some((root, _)) = &extract_root {
        cog_core::ignore_lost!(std::fs::remove_dir_all(root));
    }
    tracing::info!("{}", restore_summary(&manifest));
    Ok(())
}

/// Restore the rendered delivery manifests before the data plane. The control
/// plane is rebuilt from the package's etcd snapshot and these manifests, so
/// they belong to the same early recovery stage as secrets and etcd rather than
/// after PG/Qdrant.
fn restore_rendered_manifests(
    pkg_dir: &Path,
    manifest: &BackupManifest,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(report) = &manifest.rendered_manifests else {
        return Ok(());
    };
    let src = pkg_dir.join(RENDER_DIR).join(RENDER_MANIFESTS_FILE);
    if !std::fs::symlink_metadata(&src)?.file_type().is_file() {
        return Err("rendered_manifests: render/manifests.yaml is not a regular file".into());
    }
    let digest = package_digest(&src)?;
    if digest != format!("sha256:{}", report.sha256) {
        return Err(format!(
            "rendered_manifests: digest {digest} does not match the manifest's {}",
            report.sha256
        )
        .into());
    }
    let dir = std::env::var(RESTORE_RENDER_DIR_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let Some(dir) = dir else {
        tracing::info!(
            path = %src.display(),
            "rendered manifests stay in the package; name COGNEVA_RESTORE_RENDER_DIR to place them"
        );
        return Ok(());
    };
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir)?;
    let target = dir.join(RENDER_MANIFESTS_FILE);
    let partial = dir.join(format!("{RENDER_MANIFESTS_FILE}.partial"));
    if let Err(error) = std::fs::copy(&src, &partial) {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    if let Err(error) = restrict_to_owner(&partial, SECRET_FILE_MODE) {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    let copied = match package_digest(&partial) {
        Ok(digest) => digest,
        Err(error) => {
            cog_core::ignore_lost!(std::fs::remove_file(&partial));
            return Err(error.into());
        }
    };
    if copied != digest {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(format!(
            "rendered_manifests: restored digest {copied} does not match the package digest {digest}"
        )
        .into());
    }
    if let Err(error) = std::fs::rename(&partial, &target) {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    tracing::info!(
        path = %target.display(),
        bytes = report.bytes,
        "rendered manifests restored"
    );
    Ok(())
}

/// Put the package's etcd snapshot back where a server can pick it up.
///
/// The control plane is rebuilt from the snapshot by the host, not by this
/// process; what this leg owns is "the bytes the package carried are now at the
/// path the operator named, with the digest the manifest recorded". No target
/// named = not a failure: the package still restores everything else, and the
/// operator is told which file to place. A package with a declared snapshot
/// whose bytes do not match would already have been refused by verification.
fn restore_etcd_snapshot(
    pkg_dir: &Path,
    manifest: &BackupManifest,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(report) = &manifest.etcd_snapshot else {
        return Ok(());
    };
    if !is_plain_file_name(&report.name) {
        return Err(format!(
            "etcd snapshot name {:?} is not a plain file name",
            report.name
        )
        .into());
    }
    let source = pkg_dir.join(ETCD_DIR).join(&report.name);
    if !std::fs::symlink_metadata(&source)?.file_type().is_file() {
        return Err(format!("etcd: snapshot {:?} is not a regular file", report.name).into());
    }
    let Some(target_dir) = std::env::var(RESTORE_ETCD_SNAPSHOT_DIR_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
    else {
        tracing::warn!(
            snapshot = %report.name,
            bytes = report.bytes,
            "package carries an etcd snapshot but no restore directory was named; place it by hand"
        );
        return Ok(());
    };
    std::fs::create_dir_all(&target_dir)?;
    let target = target_dir.join(&report.name);
    let partial = target_dir.join(format!("{}.partial", report.name));
    if let Err(error) = std::fs::copy(&source, &partial) {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    if let Err(error) = restrict_to_owner(&partial, SECRET_FILE_MODE) {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    let digest = match package_digest(&partial) {
        Ok(digest) => digest,
        Err(error) => {
            cog_core::ignore_lost!(std::fs::remove_file(&partial));
            return Err(error.into());
        }
    };
    if digest != report.digest {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(format!(
            "etcd: restored snapshot digest {digest} does not match the manifest's {}",
            report.digest
        )
        .into());
    }
    if let Err(error) = std::fs::rename(&partial, &target) {
        cog_core::ignore_lost!(std::fs::remove_file(&partial));
        return Err(error.into());
    }
    tracing::info!(snapshot = %target.display(), bytes = report.bytes, "etcd snapshot restored");
    Ok(())
}

/// Copy the application object namespace from the shared object store into
/// the staging directory. Reserved backup namespaces are skipped so a backup
/// never captures earlier backup packages or WAL/basebackup objects.
async fn copy_object_store_objects(
    backend: &std::sync::Arc<dyn cog_core::ObjectBackend>,
    dest: &Path,
) -> Result<ObjectsReport, Box<dyn std::error::Error>> {
    backend.ensure_ready().await?;
    let mut keys = backend.list(None).await?;
    keys.sort();
    let mut files = 0u64;
    let mut bytes = 0u64;
    for key in keys {
        if key.is_empty()
            || key.ends_with('/')
            || OBJECT_STORE_INTERNAL_PREFIXES
                .iter()
                .any(|prefix| key.starts_with(prefix))
        {
            continue;
        }
        let mut rel = PathBuf::new();
        for part in key.split('/') {
            if part.is_empty() || part == "." || part == ".." {
                return Err(format!("object store key has an unsafe path segment: {key:?}").into());
            }
            rel.push(part);
        }
        let path = dest.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let (n, _) = crate::pg_wal_archive::download_object_to_file(backend, &key, &path).await?;
        files += 1;
        bytes += n;
    }
    Ok(ObjectsReport { files, bytes })
}

/// Restore the application object subtree (`objects/storage`) and check the
/// delivered byte/file count against the manifest. Missing/partial object trees
/// are refused rather than silently reported as zero objects.
fn restore_application_objects(
    pkg_dir: &Path,
    data_dir: &Path,
    manifest: &BackupManifest,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = pkg_dir.join(PACKAGE_OBJECTS_DIR).join(OBJECTS_SUBDIR);
    let declared = manifest.objects.files != 0 || manifest.objects.bytes != 0;
    if !source.exists() {
        if declared {
            return Err(format!(
                "objects: manifest declares {} file(s)/{} byte(s) but the package has no objects/{OBJECTS_SUBDIR}",
                manifest.objects.files, manifest.objects.bytes
            )
            .into());
        }
        return Ok(());
    }
    let (files, bytes) = copy_tree(&source, &data_dir.join(OBJECTS_SUBDIR))?;
    if declared && (files != manifest.objects.files || bytes != manifest.objects.bytes) {
        return Err(format!(
            "objects: restored {files} file(s)/{bytes} byte(s), manifest declares {}/{}",
            manifest.objects.files, manifest.objects.bytes
        )
        .into());
    }
    tracing::info!(files, bytes, "objects restored");
    Ok(())
}

/// Restore the independent SeaweedFS volume tree to the directory the operator
/// named. A package carrying this segment without a target is not silently
/// ignored; apply the same rule as etcd (warn with the operator action).
async fn restore_seaweedfs(
    pkg_dir: &Path,
    manifest: &BackupManifest,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(report) = &manifest.seaweedfs else {
        return Ok(());
    };
    let source = pkg_dir.join(SEAWEEDFS_DIR);
    if env_bool(RESTORE_SEAWEEDFS_OBJECT_STORE_ENV, false)? {
        let config = crate::config_loader::load();
        let backend = crate::object_store::backend(&config)?;
        backend.ensure_ready().await?;
        let mut files = 0u64;
        let mut bytes = 0u64;
        fn walk(
            root: &Path,
            dir: &Path,
            out: &mut Vec<(String, PathBuf)>,
        ) -> Result<(), Box<dyn std::error::Error>> {
            for entry in std::fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    walk(root, &path, out)?;
                } else if entry.file_type()?.is_file() {
                    let rel = path.strip_prefix(root)?;
                    let key = rel
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join(std::path::MAIN_SEPARATOR_STR);
                    out.push((key, path));
                } else if entry.file_type()?.is_symlink() {
                    tracing::warn!(
                        path = %path.display(),
                        "seaweedfs restore: symlink skipped; only regular files are uploaded"
                    );
                }
            }
            Ok(())
        }
        let mut objects = Vec::new();
        if source.is_dir() {
            walk(&source, &source, &mut objects)?;
        }
        objects.sort_by(|a, b| a.0.cmp(&b.0));
        for (key, path) in objects {
            let (n, _) =
                crate::pg_wal_archive::upload_file_to_object(&backend, &key, &path).await?;
            files += 1;
            bytes += n;
        }
        if files != report.files || bytes != report.bytes {
            return Err(format!(
                "seaweedfs: restored {files} object(s)/{bytes} byte(s), manifest declares {}/{}",
                report.files, report.bytes
            )
            .into());
        }
        tracing::info!(files, bytes, "seaweedfs objects restored through S3");
        return Ok(());
    }
    let target = std::env::var(RESTORE_SEAWEEDFS_DIR_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let Some(target) = target else {
        tracing::warn!(
            files = report.files,
            bytes = report.bytes,
            "package carries SeaweedFS data but no restore directory was named; mount the \
             seaweedfs volume and set COGNEVA_RESTORE_SEAWEEDFS_DIR"
        );
        return Ok(());
    };
    std::fs::create_dir_all(&target)?;
    let (files, bytes) = copy_tree(&source, &target)?;
    if files != report.files || bytes != report.bytes {
        return Err(format!(
            "seaweedfs: restored {files} file(s)/{bytes} byte(s), manifest declares {}/{}",
            report.files, report.bytes
        )
        .into());
    }
    tracing::info!(files, bytes, "seaweedfs restored");
    Ok(())
}

/// 把包里的进化 bare 仓 bundle 种回目标卷。
///
/// 目标可能是空卷（空白机刚 bootstrap，进化 init 还没跑），也可能是已经由公开
/// 远端 seed 过的仓。后者不能直接 `fetch --force`：公开 main 可能比出包那一刻
/// 更新，把 ref 拨回去会让部署器看到一次倒退。所以逐个 ref 合：目标没有的建出来，
/// 能快进的快进，已经分叉的原样不动并点名——包里的那份仍在包内，不会因为这一步
/// 被抹掉。
fn seed_evolution_bundle(
    pkg_dir: &Path,
    manifest: &BackupManifest,
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(report) = &manifest.evolution_bundle else {
        return Ok(());
    };
    let bundle = pkg_dir.join(GIT_DIR).join(EVOLUTION_BUNDLE_FILE);
    let target = match env_path("COGNEVA_RESTORE_GIT_REMOTE_DIR") {
        Some(path) => path,
        None => {
            if env_bool("COGNEVA_RESTORE_SKIP_GIT_BUNDLE", false)? {
                let tree = cog_core::paths::TREE_REPO;
                tracing::warn!(
                    bundle_bytes = report.bytes,
                    refs = report.refs,
                    tree,
                    "包里有进化 bare 仓的 bundle，但恢复端没有落点且被显式跳过：未推的 rev 留在包里，\
                     没有种回 {tree}"
                );
                return Ok(());
            }
            return Err(format!(
                "包里有进化 bare 仓的 git bundle，但恢复端没有落点：\
                 设 COGNEVA_RESTORE_GIT_REMOTE_DIR 指向 {} 那一卷；\
                 确认目标不需要进化时显式设 COGNEVA_RESTORE_SKIP_GIT_BUNDLE=1",
                cog_core::paths::TREE_REPO
            )
            .into());
        }
    };
    seed_evolution_bundle_into(&bundle, report, &target).map(|_| ())
}

/// 种子那一步真正做了什么，而不是包里声明了什么。
///
/// 清单上的 `refs` 是出包那一刻 `bundle list-heads` 数出来的，里面既有
/// `refs/heads/*`、`refs/tags/*`，也有远端跟踪 ref；种子只种前两类。两个数
/// 并排才是这一段的读数：只报声明的那一个，「种回 N 个 ref」在一份只带了一个
/// 远端跟踪 ref 的包上也是 N，而目标仓里一个 ref 都没有。
#[derive(Debug, Default, PartialEq, Eq)]
struct SeededRefs {
    created: usize,
    fast_forward: usize,
    same: usize,
    diverged: usize,
    /// 包里不属于权威面（既不是 heads 也不是 tags）的 ref：带了也不种。
    outside: usize,
}

impl SeededRefs {
    /// 现在目标仓里指着的、包里的那一份：新建、快进、本来就一样，都算。
    fn seeded(&self) -> usize {
        self.created + self.fast_forward + self.same
    }
}

/// 种子本体，落点由调用方给出：恢复入口从 env 取，测试直接给临时目录。
fn seed_evolution_bundle_into(
    bundle: &Path,
    report: &EvolutionBundleReport,
    target: &Path,
) -> Result<SeededRefs, Box<dyn std::error::Error>> {
    let meta = std::fs::metadata(bundle).map_err(|e| {
        format!(
            "包里有进化 bare 仓的 bundle 声明，但 {} 打不开：{e}",
            bundle.display()
        )
    })?;
    if meta.len() != report.bytes {
        return Err(format!(
            "包里的 evolution.bundle 是 {} 字节，manifest 声明 {} 字节：这一份不是出包时那一份",
            meta.len(),
            report.bytes
        )
        .into());
    }

    std::fs::create_dir_all(target)?;
    if !target.join("HEAD").is_file() {
        git_ok(target, &["init", "--bare", "."])?;
    }
    let bundle_s = bundle
        .to_str()
        .ok_or("bundle 路径不是 UTF-8，git 命令行给不出来")?;
    git_ok(target, &["bundle", "verify", bundle_s])?;

    // 先把对象与 ref 名一起抓进临时命名空间，再逐个决定目标 ref 动不动。
    git_ok(
        target,
        &[
            "fetch",
            bundle_s,
            "+refs/heads/*:refs/restore/heads/*",
            "+refs/tags/*:refs/restore/tags/*",
        ],
    )?;
    let mut counts = SeededRefs::default();
    let mut diverged = Vec::new();
    let heads = git_ok(target, &["bundle", "list-heads", bundle_s])?;
    for line in heads.lines() {
        let mut fields = line.split_whitespace();
        let Some(_sha) = fields.next() else { continue };
        let Some(refname) = fields.next() else {
            continue;
        };
        if refname == "HEAD" {
            continue;
        }
        let (tmp, target_ref) = if let Some(name) = refname.strip_prefix("refs/heads/") {
            (format!("refs/restore/heads/{name}"), refname.to_string())
        } else if let Some(name) = refname.strip_prefix("refs/tags/") {
            (format!("refs/restore/tags/{name}"), refname.to_string())
        } else {
            // 远端跟踪之类不属于权威面的 ref：包里带了也不种，但要说出来——
            // 声明数与种进去的数差的就是这几个。
            counts.outside += 1;
            continue;
        };
        match merge_bundle_ref(target, &tmp, &target_ref)? {
            BundleRefMerge::Created => counts.created += 1,
            BundleRefMerge::FastForwarded => counts.fast_forward += 1,
            BundleRefMerge::Same => counts.same += 1,
            BundleRefMerge::Diverged => diverged.push(target_ref),
        }
    }
    counts.diverged = diverged.len();
    // 临时命名空间不留在目标仓里：下一轮恢复再建一份，名字不会越攒越多。
    let leftovers = git_ok(
        target,
        &["for-each-ref", "--format=%(refname)", "refs/restore/"],
    )?;
    for refname in leftovers.lines().map(str::trim).filter(|s| !s.is_empty()) {
        cog_core::ignore_lost!(git_run(target, &["update-ref", "-d", refname]));
    }

    // 空白卷上 `git init --bare` 的 HEAD 指向 master；包里是 main 时那个符号引用
    // 指着不存在的 ref，部署器会把它读成「main 不见了」。只在 HEAD 悬空时改。
    let head_ok = git_ok(target, &["symbolic-ref", "-q", "HEAD"])
        .ok()
        .map(|head| {
            git_run(target, &["rev-parse", "--verify", head.trim()])
                .map(|out| out.status.success())
                .unwrap_or(false)
        })
        .unwrap_or(false);
    if !head_ok
        && !report.head.is_empty()
        && git_run(target, &["rev-parse", "--verify", &report.head])
            .map(|out| out.status.success())
            .unwrap_or(false)
    {
        git_ok(target, &["symbolic-ref", "HEAD", &report.head])?;
    }

    tracing::info!(
        target = %target.display(),
        bytes = report.bytes,
        refs_declared = report.refs,
        refs_seeded = counts.seeded(),
        created = counts.created,
        fast_forward = counts.fast_forward,
        same = counts.same,
        diverged = counts.diverged,
        outside = counts.outside,
        head = %report.head,
        commit = %report.commit,
        "进化 bare 仓已从包里的 git bundle 种回"
    );
    // 包里声明了 ref、目标仓里一个都没种上，而分叉那条警告也不会亮（没有一条
    // 走到分叉）：恢复收尾照常写「完成」，而进化仓是空的。这不是包的错（`bundle
    // verify` 已经过了），是包里那几个 ref 全在权威面之外。
    if report.refs > 0 && counts.seeded() == 0 && counts.diverged == 0 {
        tracing::warn!(
            refs_declared = report.refs,
            outside = counts.outside,
            head = %report.head,
            "包里声明了 ref，但没有一个属于 refs/heads 或 refs/tags：进化 bare 仓是空的，\
             恢复收尾不会把这件事当成失败"
        );
    }
    if !diverged.is_empty() {
        tracing::warn!(
            refs = %diverged.join(","),
            "这些 ref 在目标仓里已有不同的历史，没有强推覆盖：包里的那份仍在包内"
        );
    }
    Ok(counts)
}

enum BundleRefMerge {
    Created,
    FastForwarded,
    Same,
    Diverged,
}

fn merge_bundle_ref(
    dir: &Path,
    source: &str,
    target: &str,
) -> Result<BundleRefMerge, Box<dyn std::error::Error>> {
    let source_sha = git_ok(dir, &["rev-parse", "--verify", source])?;
    let source_sha = source_sha.trim();
    let current = git_run(dir, &["rev-parse", "--verify", target])?;
    if !current.status.success() {
        git_ok(dir, &["update-ref", target, source_sha])?;
        return Ok(BundleRefMerge::Created);
    }
    let current_sha = String::from_utf8_lossy(&current.stdout).trim().to_string();
    if current_sha == source_sha {
        return Ok(BundleRefMerge::Same);
    }
    let ancestor = git_run(
        dir,
        &["merge-base", "--is-ancestor", &current_sha, source_sha],
    )?;
    if ancestor.status.success() {
        git_ok(dir, &["update-ref", target, source_sha])?;
        return Ok(BundleRefMerge::FastForwarded);
    }
    // 非零里 1 = 不是祖先（分叉），其余是 git 自己出错。
    if ancestor.status.code() == Some(1) {
        Ok(BundleRefMerge::Diverged)
    } else {
        Err(format!(
            "git merge-base --is-ancestor {current_sha} {source_sha} 失败：{}",
            String::from_utf8_lossy(&ancestor.stderr).trim()
        )
        .into())
    }
}

/// 包与本二进制是不是同一代。
///
/// 三条判据，方向不同：
/// - **数据结构只能向前**：包里的 schema 版本比本二进制新就拒绝——装回去会缺列，
///   而缺列在恢复日志里没有任何症状。包更旧是正常升级路径，放行并记一条。
/// - **源码 rev 要包含包 rev**：不是字符串相等。空白机重装装的是公开仓库当前
///   这一版，而包可能来自更早的一版，那正是正常的升级路径。恢复脚本在有仓库的
///   宿主上用 `git merge-base --is-ancestor` 证明「包 rev 是本源 rev 的祖先」，
///   并把两个 rev 一起交给这里核对。证明不了（源码比包旧、或宿主上没有历史）
///   才拒绝，退路是人显式接受（`COGNEVA_RESTORE_ACCEPT_REV_MISMATCH=1`）。
/// - **镜像引用不同只记不拦**：同一个 rev 可以有多个构建产物，把它当身份会拦住
///   合法恢复。它是排障时的对照，不是判据。
fn check_provenance(manifest: &BackupManifest) -> Result<(), Box<dyn std::error::Error>> {
    let acceptance = RevAcceptance::from_env()?;
    check_provenance_against(
        manifest,
        crate::build_info::GIT_REVISION,
        current_schema_version(),
        &acceptance,
    )
}

/// 跨代恢复的接受依据。
///
/// 两种来源必须分开记：`ancestry` 是恢复脚本在**有仓库的地方**（宿主上的源码
/// 检出）用 `git merge-base --is-ancestor` 算出来的，绑定了包 rev 与恢复镜像的
/// rev；`explicit` 是人明确说「我知道，装吧」。二进制在 Pod 里没有历史可查，能做
/// 的只有核对这份证明点名的两个 rev 与眼前的包、与自己一致——这至少保证证明不是
/// 从另一次恢复上抄来的。
#[derive(Debug, Default)]
struct RevAcceptance {
    explicit: bool,
    ancestry_package: Option<String>,
    ancestry_source: Option<String>,
}

impl RevAcceptance {
    fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        Ok(Self {
            explicit: env_bool("COGNEVA_RESTORE_ACCEPT_REV_MISMATCH", false)?,
            ancestry_package: std::env::var("COGNEVA_RESTORE_ANCESTRY_PACKAGE_REV")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
            ancestry_source: std::env::var("COGNEVA_RESTORE_ANCESTRY_SOURCE_REV")
                .ok()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty()),
        })
    }

    /// 证明只对「它当时量的那两个 rev」有效：包 rev 必须正是 manifest 里那个，
    /// 源 rev 必须正是本二进制自己。换成别的 rev 就退回「没有证明」。
    fn proves_ancestry(&self, package_rev: &str, source_rev: &str) -> bool {
        self.ancestry_package.as_deref() == Some(package_rev)
            && self.ancestry_source.as_deref() == Some(source_rev)
    }
}

/// 判据本体，代次由调用方给出：恢复入口给的是本二进制自己的值，测试给的是
/// 写死的一组——否则「读不到迁移目录」的那台机器上这条判据会悄悄退化成空跑。
fn check_provenance_against(
    manifest: &BackupManifest,
    current_rev: &str,
    current_schema: i64,
    acceptance: &RevAcceptance,
) -> Result<(), Box<dyn std::error::Error>> {
    if manifest.schema_version > 0 && current_schema > 0 {
        if manifest.schema_version > current_schema {
            return Err(format!(
                "包的 schema 版本 {} 比本二进制的 {} 新：本二进制没有那些迁移，装回去会缺列。\
                 用出包那一代的镜像恢复，或先升级引擎",
                manifest.schema_version, current_schema
            )
            .into());
        }
        if manifest.schema_version < current_schema {
            tracing::info!(
                package = manifest.schema_version,
                binary = current_schema,
                "包是更早的 schema：按迁移往前装"
            );
        }
    } else {
        tracing::info!("包或二进制没有声明 schema 版本（旧格式），不判代次");
    }

    if manifest.revision.is_empty() {
        if !acceptance.explicit {
            return Err(
                "包 manifest 没有源码 revision，无法核对代次；确认要继续请设 COGNEVA_RESTORE_ACCEPT_REV_MISMATCH=1 后重跑"
                    .into(),
            );
        }
        tracing::warn!("包 manifest 没有源码 revision；跨代恢复已被显式接受");
    } else if manifest.revision != current_rev {
        // 前进方向的恢复是常态：空白机装的是公开仓库当前这一版，而包可能来自
        // 几天前。判据不是「rev 相等」，而是「包那一版被本源包含」——这个事实
        // 只有仓库能回答，所以由恢复脚本在宿主上算好，二进制核对它点名的对象。
        let ancestry = acceptance.proves_ancestry(&manifest.revision, current_rev);
        if !ancestry && !acceptance.explicit {
            return Err(format!(
                "包来自源码 rev {}，本二进制是 {current_rev}；跨代恢复要么由恢复脚本\
                 证明包 rev 是本源的一个祖先（用宿主上的源码检出跑 git merge-base，\
                 脚本会自动带上证明），要么显式接受：设 COGNEVA_RESTORE_ACCEPT_REV_MISMATCH=1 后重跑",
                manifest.revision
            )
            .into());
        }
        if ancestry {
            tracing::info!(
                package = %manifest.revision,
                binary = current_rev,
                "包 rev 是本二进制 rev 的祖先（恢复脚本在源码仓库里核实过），按前进方向安装"
            );
        } else {
            tracing::warn!(
                package = %manifest.revision,
                binary = current_rev,
                "跨代恢复已被显式接受"
            );
        }
    }

    if !manifest.image.is_empty() {
        tracing::info!(
            package_image = %manifest.image,
            current_image = %std::env::var(IMAGE_REF_ENV).unwrap_or_default(),
            "包的镜像引用（只作对照，不拦恢复）"
        );
    }
    Ok(())
}

/// 把包里的产物层写回每个数据根，并在落地的字节上逐库验一遍。
///
/// 演练那一侧证明的是「包里的字节读得回来」；写回这一侧要回答的是「换一台机器
/// 装得上，装上去的那一份还是完好的」。两件事不能互相代替：只备份不写回，
/// 换机后策略库是空的、进程照样起得来；写回了不验，ACTIVE 指向一个不存在的
/// 版本也照样能放进目录。
///
/// 目标根的取法与备份侧同一条：主根是 `COGNEVA_DATA_DIR`，追加根由
/// `COGNEVA_RESTORE_EXTRA_DATA_ROOTS` 给出。包里有一个根而恢复端给不出目标路径
/// 时**整次失败**——静默跳过就是换机后少了那份状态而回执说成功。
async fn restore_artifacts(
    pkg_dir: &Path,
    manifest: &BackupManifest,
    data_dir: &Path,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    if manifest.artifacts.is_empty() {
        // 旧格式的包没有这一段：缺段不是错，是当时没有这个段。
        return Ok(Vec::new());
    }
    let mut targets: Vec<(String, PathBuf)> = vec![("app".to_string(), data_dir.to_path_buf())];
    targets.extend(parse_extra_data_roots(
        RESTORE_EXTRA_DATA_ROOTS_ENV,
        std::env::var(RESTORE_EXTRA_DATA_ROOTS_ENV).ok(),
    )?);
    restore_artifacts_into(pkg_dir, manifest, &targets).await
}

/// 目标表由调用方给出，这一半不读 env——`run_restore` 从 env 装配，测试直接给表。
async fn restore_artifacts_into(
    pkg_dir: &Path,
    manifest: &BackupManifest,
    targets: &[(String, PathBuf)],
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut seen_roots = std::collections::BTreeSet::new();
    for root in &manifest.artifacts {
        if !is_plain_file_name(&root.root) {
            return Err(format!(
                "manifest artifact root {:?} is not a plain path segment",
                root.root
            )
            .into());
        }
        if !seen_roots.insert(root.root.as_str()) {
            return Err(format!(
                "manifest declares artifact root {:?} more than once",
                root.root
            )
            .into());
        }
    }
    let mut resolved = Vec::new();
    for root in &manifest.artifacts {
        let target = targets
            .iter()
            .find(|(name, _)| name == &root.root)
            .map(|(_, path)| path.clone())
            .ok_or_else(|| {
                format!(
                    "包里有数据根 {:?}（备份时挂在 {}），恢复端没有它的目标路径；\
                     用 COGNEVA_RESTORE_EXTRA_DATA_ROOTS 给出 name=path",
                    root.root, root.data_dir
                )
            })?;
        resolved.push((root, target));
    }
    let mut readings = Vec::new();
    for (root, target) in &resolved {
        restore_artifact_root(pkg_dir, root, target, &mut readings).await?;
    }
    // Only publish the boot-time hand-over after every root landed: a failure
    // in a later root must not leave an expectation for an incomplete restore.
    for (root, target) in &resolved {
        write_restore_expectation(manifest, root, target)?;
    }
    Ok(readings)
}

/// 把「这个数据根里刚写回了什么」留在数据根里，等新进程开机时对。
///
/// 恢复端的成功与「新进程真的加载了这份字节」不是一件事：卷换错、`data_dir` 指到
/// 别处、Pod 挂在另一块 PVC 上，恢复 Job 全都报成功。唯一能把两件事接起来的地方是
/// 进程自己——而它开机时只有数据根可读，所以期望值必须写在这里。
///
/// 放在 `meta_learning/` 下：那一层已经被「一级子目录都要分类」的门管着，为一张
/// 一次性单子在数据根顶层新开一格，等于让每个部署都为它写一条分类。进程核对通过
/// 后会把它删掉，它不会进下一次的备份包（产物层只收 `policies/` 与
/// `meta_learning/decision_stats.json`）。
fn write_restore_expectation(
    manifest: &BackupManifest,
    root: &ArtifactRootReport,
    target: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let expectation = cog_reflection::RestoreExpectation {
        version: cog_reflection::RestoreExpectation::VERSION,
        package_created_at: manifest.created_at.clone(),
        package_revision: manifest.revision.clone(),
        policy_stores: root
            .policy_stores
            .iter()
            .map(|store| cog_reflection::ExpectedStore {
                name: store.name.clone(),
                active_version: store.active_version,
            })
            .collect(),
        decision_trials: root.decision_stats.as_ref().map(|stats| stats.trials),
    };
    // 包里这一根什么都没带：没有可对的对象，也就不该留一张空单子让进程去核对。
    if expectation.policy_stores.is_empty() && expectation.decision_trials.is_none() {
        return Ok(());
    }
    // 目录由交接单自己的位置决定：它落在哪一层，那一层就是要建的。写得原子：
    // 崩在半路留下半截 JSON 会让下一次启动把它读成「没有交接单」。
    let path = cog_reflection::RestoreExpectation::path_in(target);
    cog_core::atomic_write::write_bytes(
        &path,
        &serde_json::to_vec_pretty(&expectation)?,
        cog_core::atomic_write::Durability::SameKernel,
    )?;
    Ok(())
}

/// 一个数据根：先落到目标根下的临时目录，验过再换到正式位置。
///
/// 直接往正式位置上写，会把「验不过」留在现网那一份里；先写暂存盘再换位，
/// 坏包只会让一个 `.restore-*` 目录被删掉，正式位置仍是换位前的那一份。
async fn restore_artifact_root(
    pkg_dir: &Path,
    root: &ArtifactRootReport,
    target: &Path,
    readings: &mut Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    if !is_plain_file_name(&root.root) {
        return Err(format!(
            "manifest artifact root {:?} is not a plain path segment",
            root.root
        )
        .into());
    }
    let base = pkg_dir.join(ARTIFACTS_DIR).join(&root.root);
    std::fs::create_dir_all(target)?;
    let scratch = target.join(format!(".restore-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&scratch)?;
    let outcome = stage_artifact_root(&base, root, target, &scratch, readings).await;
    cog_core::ignore_lost!(std::fs::remove_dir_all(&scratch));
    outcome
}

async fn stage_artifact_root(
    base: &Path,
    root: &ArtifactRootReport,
    target: &Path,
    scratch: &Path,
    readings: &mut Vec<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    if root.policies_present {
        let src = base.join(cog_reflection::POLICIES_SUBDIR);
        if !src.is_dir() {
            return Err(format!("{} 不在包里，但清单说这个根有策略库", src.display()).into());
        }
        let staged = scratch.join(cog_reflection::POLICIES_SUBDIR);
        copy_policy_tree(&src, &staged)?;
        // 清单是一条一条写的，多出来的库没有声明就没有可比的对象——不许静默
        // 写进去，也不许静默丢掉。两边都数，对不上就停。
        let packaged = count_store_dirs(&src)?;
        if packaged != root.policy_stores.len() as u64 {
            return Err(format!(
                "{} 里有 {packaged} 个策略库，清单只声明了 {}",
                src.display(),
                root.policy_stores.len()
            )
            .into());
        }
        // 验的是**将要落地的那一份**，不是包里的原件：拷贝本身就是一次可能出错
        // 的搬运，验原件会把这一步的错误放过。
        let store = cog_reflection::PolicyStore::new(staged.clone());
        for reported in &root.policy_stores {
            let line = verify_one_store(&store, &root.root, reported)
                .await
                .map_err(|e| format!("{}/policies/{}: {e}", root.root, reported.name))?;
            readings.push(line);
        }
        sync_tree(&staged)?;
        replace_dir(&staged, &cog_reflection::policies_path(target))?;
    }

    if let Some(stats) = &root.decision_stats {
        let src = base
            .join(cog_reflection::DATA_SUBDIR)
            .join(cog_reflection::DECISION_STATS_FILE);
        if !std::fs::symlink_metadata(&src)?.file_type().is_file() {
            return Err(format!("{}: decision_stats.json is not a regular file", root.root).into());
        }
        let staged = scratch.join(cog_reflection::DECISION_STATS_FILE);
        std::fs::copy(&src, &staged)?;
        std::fs::File::open(&staged)?.sync_all()?;
        let line = verify_one_stats(&staged, &root.root, stats)
            .map_err(|e| format!("{}/meta_learning/decision_stats.json: {e}", root.root))?;
        readings.push(line);
        let dir = target.join(cog_reflection::DATA_SUBDIR);
        std::fs::create_dir_all(&dir)?;
        std::fs::rename(&staged, dir.join(cog_reflection::DECISION_STATS_FILE))?;
        std::fs::File::open(&dir)?.sync_all()?;
    }

    if let Some(workspace) = &root.workspace {
        let src = base.join(cog_gateway::ide::WORKSPACE_SUBDIR);
        if !src.is_dir() {
            return Err(format!("{} 不在包里，但清单说这个根有工作区", src.display()).into());
        }
        let staged = scratch.join(cog_gateway::ide::WORKSPACE_SUBDIR);
        let (files, bytes) = copy_tree(&src, &staged)?;
        if files != workspace.files || bytes != workspace.bytes {
            return Err(format!(
                "{}: 抄过去的是 {files} 个文件 / {bytes} 字节，清单声明 {} 个 / {} 字节",
                src.display(),
                workspace.files,
                workspace.bytes
            )
            .into());
        }
        sync_tree(&staged)?;
        replace_dir(&staged, &cog_gateway::ide::workspace_root(target))?;
        readings.push(format!(
            "{}: 工作区 {files} 个文件 / {bytes} 字节（清单一致）",
            root.root
        ));
    }
    Ok(())
}

/// 子目录数，口径与 `describe_policy_stores` 一致：只数名字能读成 UTF-8 的目录。
fn count_store_dirs(policies_dir: &Path) -> std::io::Result<u64> {
    let mut count = 0;
    for entry in std::fs::read_dir(policies_dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && entry.file_name().to_str().is_some() {
            count += 1;
        }
    }
    Ok(count)
}

/// 每个文件与目录都 sync 一遍，最后 sync 父目录。
///
/// 恢复完就可能断电：没有这一步，rename 成功而目录项还在页缓存里，机器起来
/// 看到的是一个空目录——「恢复成功」变成了「什么都没恢复」。顺序是子先父后，
/// 父目录的 sync 必须发生在子项都落盘之后才有意义。
fn sync_tree(dir: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_tree(&entry.path())?;
        } else {
            std::fs::File::open(entry.path())?.sync_all()?;
            cog_core::progress::beat(DATA_PROGRESS_TASK);
        }
    }
    std::fs::File::open(dir)?.sync_all()
}

/// 把一个目录换到正式位置：旧目录先挪到旁边，新目录再挪进来，挪失败就把旧的
/// 挪回去。
///
/// 不做「先删旧的再 rename 新的」：那中间有一段时间正式位置是空的，此刻崩掉就
/// 只剩下一个要人工拼的半成品。旧目录改名到 `.old-*` 之后立刻可回滚；仅当两步
/// rename 之间断电才会留下「只有 `.old-*`、没有正式目录」的现场——恢复没有完成，
/// 重跑一次从包里再落一份即可，原有字节还在盘上。
fn replace_dir(staged: &Path, live: &Path) -> std::io::Result<()> {
    let parked = live.with_file_name(format!(
        ".{}.old-{}",
        live.file_name().unwrap_or_default().to_string_lossy(),
        uuid::Uuid::new_v4()
    ));
    let had_live = live.exists();
    if had_live {
        std::fs::rename(live, &parked)?;
    }
    if let Err(e) = std::fs::rename(staged, live) {
        if had_live {
            cog_core::ignore_lost!(std::fs::rename(&parked, live));
        }
        return Err(e);
    }
    if had_live {
        cog_core::ignore_lost!(std::fs::remove_dir_all(&parked));
    }
    Ok(())
}

/// 演练用的临时库名：固定一个，不按次取。
///
/// 固定的名字让「上一次崩掉的演练留下了什么」有确定的答案——这一次开工先把它
/// 删掉。按次取名字会让每一次崩溃都在集群的 PG 里留下一个 1 GB 的残库，而没人
/// 会去数有几个。
pub const DRILL_DATABASE: &str = "cog_drill";

/// 演练互斥锁的键。取自 `cog_dril` 的 ASCII，只要求集群内不与人撞车，不承担含义。
// cap: fixed — 取自 cog_dril 的 ASCII，只要求集群内不与人撞车，不承担含义
// keep: 删掉后回到「取自 cog_dril 的 ASCII，只要求集群内不与人撞车，不承担含义」所描述的情形；由这条约定兜住
const DRILL_LOCK_KEY: i64 = 0x636f_675f_6472_696c;

/// 演练配置。只要库、卷与迁移目录。
///
/// 不复用 [`BackupConfig`]：它要求 qdrant 端点，而演练不碰向量与对象层——那两段
/// 要真恢复就得有一个空白目标环境，这一趟要证明的是「包里的关系数据与它自己的账
/// 能装回一个跑完迁移的空库」。让演练 Job 为此背上一个 qdrant 地址，是把一个能
/// 跑的进程挡在一个它用不上的依赖后面。
#[derive(Clone)]
pub struct DrillConfig {
    pub database_url: String,
    pub backup_dir: PathBuf,
    /// 备份卷之外的第二个落点，与写者读同一个 env。`None` = 这个安装没有第二
    /// 个落点，演练会把这件事实记成空列；读那一面的规则由「从来没有过一份」来判。
    pub offsite_dir: Option<PathBuf>,
    /// 宿主那一跑从 restic 仓库里观察到的时刻写在哪里（`observation.json`）。
    ///
    /// 这是「另有一份在别处」与「钥匙多久没换」唯一不靠自报的来源：写者说
    /// 自己上传成功，不等于仓库里有快照；凭证文件的 mtime 是上次重封的时刻，
    /// 重封不等于换钥匙。`None` = 这个安装没有这条观察通道，账本两列留空，
    /// 读作「没量过」，不是「刚换过」。
    pub offsite_state_dir: Option<PathBuf>,
    /// 迁移目录：演练要在一个空库上把表结构建出来，用的必须是**这个镜像**里的
    /// 迁移，而不是别处的。镜像把迁移装在 `/opt/cogneva/crates/cog-storage/migrations`。
    pub migrations_dir: PathBuf,
    /// 这一趟开哪一份包；`None` 是**最新那一份**。
    ///
    /// 保留窗口里的旧包只能从这里走到：包与读端不同步的问题只在它们身上出现
    /// （旧格式的列、包里带着生成列），而每天只开最新一份时，这些包要到真正
    /// 需要恢复的那天才第一次被打开。
    pub package: Option<String>,
    /// 这一趟除了最新那份，还开一份**窗口里最久没有被成功打开过**的包。
    ///
    /// 只开最新那份证明不了保留窗口的其余成员：旧包与读端不同步的问题只在它们
    /// 身上出现，而它们要到真正需要恢复的那天才第一次被打开。
    pub also_unproven: bool,
    /// Pull the latest uploaded package from the object store into
    /// `backup_dir` before choosing drill targets.
    pub fetch_object: bool,
}

impl DrillConfig {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let database_url = std::env::var(cog_core::env::DATABASE_URL)
            .map_err(|_| "COGNEVA_DATABASE_URL is required for backup-drill")?;
        let app_dir = cog_core::paths::app_dir();
        let (package, also_unproven) = requested_package(std::env::args().skip(1))?;
        Ok(Self {
            database_url,
            backup_dir: env_path_or(BACKUP_DIR_ENV, "/backups"),
            offsite_dir: env_path(BACKUP_OFFSITE_DIR_ENV),
            offsite_state_dir: env_path(cog_core::env::BACKUP_OFFSITE_STATE_DIR),
            migrations_dir: cog_storage::migrate::migrations_dir(&app_dir),
            package,
            also_unproven,
            fetch_object: env_bool(BACKUP_DRILL_FETCH_OBJECT_ENV, false)?,
        })
    }
}

/// `backup-drill` 自己在子命令之后认的那个操作数。
///
/// cli 把子命令之后的一切原样留给它（与 `restore <package>` 同一形状），所以
/// 这里不认得的写法要自己报错：一个拼错的 `--package` 会静默落回「开最新那份」，
/// 而那一趟的结论看起来和点名开旧包的成功一模一样。
fn requested_package(args: impl Iterator<Item = String>) -> Result<(Option<String>, bool), String> {
    let mut args = args;
    // 第一个词是子命令名本身。
    let _ = args.next();
    let mut package = None;
    let mut also_unproven = false;
    while let Some(arg) = args.next() {
        if arg == "--package" {
            let name = args
                .next()
                .ok_or_else(|| "--package 后面要跟一个包名".to_string())?;
            package = Some(name);
        } else if arg == "--also-unproven" {
            also_unproven = true;
        } else {
            return Err(format!("backup-drill 不认这个参数：{arg}"));
        }
    }
    if package.is_some() && also_unproven {
        return Err("--package 与 --also-unproven 指的不是同一件事，只能用一个".into());
    }
    Ok((package, also_unproven))
}

/// 卷上最新那份包的属主与「此刻读它的进程」不是同一个人，就说清是谁不对。
///
/// 比较的是**包的属主**与**读包的进程**，两边任一变动都会让这一格红：把 Job 换成
/// 非 root 之后属主没跟上、或者有人以 root 往卷里补了一份包。它不是配置项——一个
/// 可配的「期望 uid」既能配错，也能在两边一起漂走时继续绿。
fn package_owner_violation(package: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(package).ok()?;
    let reader = process_uid()?;
    owner_violation(meta.uid(), reader, &package.display().to_string())
}

/// 判词本身，与文件系统和进程无关，单独可测。
fn owner_violation(owner: u32, reader: u32, package: &str) -> Option<String> {
    if owner == reader && reader != 0 {
        return None;
    }
    Some(format!(
        "卷上最新那份包 {package} 的属主是 uid {owner}，读它的进程是 uid {reader}：\
         备份与演练必须跑在同一个专用非 root uid 上。uid 0 时「包只有属主可读」不是隔离，\
         两个 uid 不同则是有人以另一个身份往卷里写了包——两种都要人来处理，不是包的问题"
    ))
}

/// 读本进程的 uid。Linux 上是 `/proc/self/status` 的 `Uid:` 行（真实、有效、保存、
/// 文件系统四个值，取第一个即真实 uid），不为一件事引一个依赖。
fn process_uid() -> Option<u32> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|uid| uid.parse().ok())
}

/// 打开的这一份包，是不是它名字里那一跑写出来的。
///
/// 路径与字节数回答不了这件事：把一份旧包的字节复制成一个新名字，名字对、大小对、
/// 卷上「最新那份」指向它，演练会照常 ok，而它考的是几个月前那一晚。包内
/// `manifest.created_at` 是写出这份包的那一跑落盘前读的钟，账本里同一个 run_id 的
/// `started_at`/`finished_at` 是那一跑的起止：包内时刻落在窗外，就说明名字与内容
/// 不是同一跑。账本里没有这一跑（包比账本早）时不判——那是另一件事，不该在这里
/// 借「开错包」的名义红。
async fn package_belongs_to_its_run(
    live: &PgPool,
    name: &str,
    manifest_created_at: &str,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let Ok(created_at) = DateTime::parse_from_rfc3339(manifest_created_at) else {
        return Ok(Some(format!(
            "包 {name} 的清单里 created_at 读不出时刻（{manifest_created_at}）：\
             这一份是不是它名字说的那一跑写的，没有可对照的数"
        )));
    };
    let created_at = created_at.with_timezone(&Utc);
    let run_id = name.strip_suffix(PACKAGE_SUFFIX).unwrap_or(name);
    let row: Option<(DateTime<Utc>, Option<DateTime<Utc>>)> =
        sqlx::query_as("SELECT started_at, finished_at FROM backup_runs WHERE run_id = $1")
            .bind(run_id)
            .fetch_optional(live)
            .await?;
    let Some((started_at, finished_at)) = row else {
        return Ok(None);
    };
    let Some(finished_at) = finished_at else {
        // 账本里这一跑还没收尾：不是这一份包的问题，收尾那一行有它自己的读者。
        return Ok(None);
    };
    Ok(run_window_violation(
        name,
        created_at,
        started_at,
        finished_at,
    ))
}

/// 盘上这一份包的字节，是不是写它那一跑记下的那一份。
///
/// 问的是账上新开的那一列，不是重新打一遍包：写端算摘要的时刻在包落盘之后、
/// 交给卷外复制之前，所以读者算出来的不同就只能是「这之后字节变了」。
async fn package_checksum_mismatch(
    live: &PgPool,
    name: &str,
    package: &Path,
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let run_id = name.strip_suffix(PACKAGE_SUFFIX).unwrap_or(name);
    let recorded: Option<Option<String>> =
        sqlx::query_scalar("SELECT package_checksum FROM backup_runs WHERE run_id = $1")
            .bind(run_id)
            .fetch_optional(live)
            .await?;
    let Some(recorded) = recorded else {
        return Ok(None);
    };
    if recorded.is_none() {
        // 这一次改动之前写的包没有这一列。不是缺陷，但必须有人看得见「这一格比不了」，
        // 否则一次写入侧的回归（摘要再也记不进去）会以同样的形状沉默。
        tracing::warn!(
            package = %name,
            "账上没有这一份包的摘要，校验和这一格比不了"
        );
        return Ok(None);
    }
    let actual = package_digest(package)?;
    Ok(checksum_violation(name, recorded.as_deref(), &actual))
}

/// 包内时刻该落在这一跑的起止之间，判词单独可测。
fn run_window_violation(
    name: &str,
    created_at: DateTime<Utc>,
    started_at: DateTime<Utc>,
    finished_at: DateTime<Utc>,
) -> Option<String> {
    // 一分钟的宽容只用来吸收时钟粒度，不用来吸收「差了几天」。
    let slack = chrono::Duration::seconds(60);
    if created_at >= started_at - slack && created_at <= finished_at + slack {
        return None;
    }
    let run_id = name.strip_suffix(PACKAGE_SUFFIX).unwrap_or(name);
    Some(format!(
        "包 {name} 里的时刻 {created_at} 不在账本里 {run_id} 那一跑的起止之间\
         （{started_at} … {finished_at}）：名字与内容是两跑的东西，这份字节不是它名字说的那一份"
    ))
}

/// 没点名时，默认那一趟必须打开卷上最新那份。
fn default_pass_must_open_the_newest(
    chosen: &Path,
    packages: &[PathBuf],
    named: bool,
) -> Option<String> {
    if named {
        return None;
    }
    let newest = packages.last()?;
    if chosen == newest {
        return None;
    }
    Some(format!(
        "演练默认该打开卷上最新那份 {}，实际打开的是 {}：这是选择规则的问题，不是包的问题",
        newest.display(),
        chosen.display()
    ))
}

/// 这一趟开哪一份包。
///
/// 默认最新那一份，与本次改动之前的行为一致；点名时接受带不带 `.tar.zst` 两种写法。
/// 名字不在卷上就报错并列出可选的名字——演练点名开一份不存在的包，若悄悄退回最新，
/// 「旧包也能恢复」这句话就会由一次开新包的运行来背书。
fn choose_package(
    packages: &[PathBuf],
    requested: Option<&str>,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let Some(want) = requested else {
        return packages
            .last()
            .cloned()
            .ok_or_else(|| "备份目录里没有任何备份包".into());
    };
    let want = want.strip_suffix(PACKAGE_SUFFIX).unwrap_or(want);
    let name_of = |p: &PathBuf| {
        p.file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.strip_suffix(PACKAGE_SUFFIX).unwrap_or(n).to_string())
    };
    packages
        .iter()
        .find(|p| name_of(p).as_deref() == Some(want))
        .cloned()
        .ok_or_else(|| {
            let available: Vec<String> = packages.iter().filter_map(name_of).collect();
            format!(
                "卷上没有叫 {want} 的包；现有 {} 份：{}",
                available.len(),
                available.join(", ")
            )
            .into()
        })
}

/// 第二趟的候选：除最新那份以外的全部。
///
/// 最新那份由第一趟打开，不参加第二趟的排序：它刚写出来、当然从没成功过，若留在
/// 候选里，「从没成功过者优先」会让第二趟每晚都挑中它，旧包一份也轮不到。
fn older_than_newest(packages: &[PathBuf]) -> &[PathBuf] {
    &packages[..packages.len().saturating_sub(1)]
}

/// 窗口里最该被打开的那一份：从没成功打开过的最先，其次上次成功最早的。
///
/// 按卷上的顺序（名字即时间，最老的在前）走一遍：同是「从没成功过」时先到先得，
/// 于是最老的那份先被选中；都有历史时取上次成功最早的那份。纯函数，查询留给调用方。
fn pick_least_recently_proven(
    names: &[String],
    proven_at: &BTreeMap<String, DateTime<Utc>>,
) -> Option<String> {
    let mut best: Option<(&String, Option<DateTime<Utc>>)> = None;
    for name in names {
        let last = proven_at.get(name).copied();
        let better = match (&best, last) {
            (None, _) => true,
            // 已经选中一个从没成功过的：后面同类的不能顶掉它（先到＝更老）。
            (Some((_, None)), _) => false,
            (Some((_, Some(_))), None) => true,
            (Some((_, Some(best_at))), Some(at)) => at < *best_at,
        };
        if better {
            best = Some((name, last));
        }
    }
    best.map(|(name, _)| name.clone())
}

/// 问源库：卷上这些包里，哪一份距上次成功打开最久（从没成功过者优先）。
///
/// 问的是 `backup_drills` 里**成功**的行——失败的行不证明任何东西。卷上的名字由
/// 调用方自己走目录得到，不用写者声称的那组：两处的理由是一样的。
async fn least_recently_proven(
    live: &PgPool,
    packages: &[PathBuf],
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let names: Vec<String> = packages
        .iter()
        .filter_map(|p| p.file_name())
        .filter_map(|n| n.to_str())
        .map(str::to_string)
        .collect();
    if names.is_empty() {
        return Ok(None);
    }
    let rows: Vec<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT package, max(finished_at) FROM backup_drills \
         WHERE error IS NULL AND package = ANY($1) GROUP BY package",
    )
    .bind(&names)
    .fetch_all(live)
    .await?;
    let proven_at: BTreeMap<String, DateTime<Utc>> = rows
        .into_iter()
        .filter_map(|(name, at)| at.map(|at| (name, at)))
        .collect();
    Ok(pick_least_recently_proven(&names, &proven_at))
}

/// 两份文件是不是同一份：同名、同字节数。
///
/// 演练只用它回答「卷外那是不是卷上最新那份」。名字相同而大小不同是复制写到一半，
/// 名字不同是它停在了更早的那一晚——两种都读作「不是同一份」，原因留给读的人。
fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(a_meta), Ok(b_meta)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    a.file_name() == b.file_name()
        && a_meta.is_file()
        && b_meta.is_file()
        && a_meta.len() == b_meta.len()
}

/// 一份包的摘要，算法名跟着值一起存。
///
/// 字节数说的是「写了多少」，摘要说的是「还是不是同一份」。两者在这一格分道：
/// 一份复制被截断又补零、盘上读回来的是别的块、同名文件被覆盖成同样大小的一份，
/// 字节数一格都不动。算法名写进值里，是为了将来换算法时账上两种值不会互相比较。
fn package_digest(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    // 分块读而不是整个读进内存：包按百 MB 计，而这一路和导出、打包跑在同一个
    // 内存受限的容器里。
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        // 算摘要要把整份包读一遍，几百 MB 的包读起来比一次导出还久。读一块记一拍：
        // 这一路也是「在搬」，不是「一步开始了就等它结束」。
        cog_core::progress::beat(DATA_PROGRESS_TASK);
    }
    Ok(format!("sha256:{:x}", hasher.finalize()))
}

/// 这个包覆盖了哪些数据，按清单自己的分段写成一串 JSON。
///
/// 为什么要有这一格：其余每一列都是从包**外面**量的——多少字节、什么时候跑完、上一次
/// 演练开不开得开。它们对「包里装着整套权威面」和「包里只装了一个 Secret」给出同样的
/// 读数：两种都是几百字节到几百 MB、都收尾 ok、都装得回去。清单说出了差在哪，而它躺在
/// 包里面，不开一份包就读不到。
///
/// 段名与清单里的段名一致（postgres／qdrant／objects／artifacts／secrets），空数组读作
/// 「这一段一份都没有」，与「这一段没声明」分开：旧包的清单里本来就没有 artifacts 段，
/// 而今天一段都没有是事实。qdrant 那一格的点数同理分三态：一个数、`null`（数不出来）、
/// 以及集合不在单子上——`null` 不许折成 0，0 读作「这个集合是空的」。
fn package_coverage(manifest: &BackupManifest) -> String {
    serde_json::json!({
        "secrets": manifest.secrets_keys,
        "postgres": {
            "tables": manifest
                .postgres
                .tables
                .iter()
                .map(|t| serde_json::json!([t.name, t.rows]))
                .collect::<Vec<_>>(),
            "sequences": manifest.postgres.sequences,
        },
        "qdrant": manifest
            .qdrant
            .iter()
            .map(|c| serde_json::json!([c.name, c.points]))
            .collect::<Vec<_>>(),
        "objects": {"files": manifest.objects.files, "bytes": manifest.objects.bytes},
        "postgres_wal": manifest.postgres_wal.as_ref().map(|w| serde_json::json!({
            "files": w.files,
            "bytes": w.bytes,
            "newest_segment": w.newest_segment,
        })),
        "postgres_basebackup": manifest.postgres_basebackup.as_ref().map(|b| serde_json::json!({
            "bytes": b.bytes,
            "sha256": b.sha256,
        })),
        "artifacts": manifest
            .artifacts
            .iter()
            .map(|r| serde_json::json!([
                r.root,
                r.policy_stores.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            ]))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

/// 账上记的摘要和盘上此刻算出来的是否同意。
///
/// `None` 表示这一跑没记摘要（这一次改动之前写的包），**不是**同意：没有任何东西
/// 可比的包，这一格什么也没证明。调用点为此留一条日志，好让「没记」和「记了又对上」
/// 不共享同一个沉默。
fn checksum_violation(name: &str, recorded: Option<&str>, actual: &str) -> Option<String> {
    let recorded = recorded?;
    (recorded != actual).then(|| {
        format!(
            "包 {name} 的字节与写它那一跑记下的摘要对不上：账上 {recorded}，盘上 {actual}。\
             字节数可能一格没变（截断补零、坏块、被同名文件覆盖），变的正是包里的数据"
        )
    })
}

/// 解包用的临时目录，离开作用域就删。
///
/// 包解出来是几 GB 的 CSV，失败路径上也必须清掉：演练每天跑一次，一个不清的
/// 失败路径会按天把容器的可写层填满。
struct TempTree(PathBuf);

impl Drop for TempTree {
    fn drop(&mut self) {
        cog_core::ignore_lost!(std::fs::remove_dir_all(&self.0));
    }
}

/// 连接串的 `host:port/db`，去掉 userinfo 与查询串。
///
/// 账本要记的是「读到哪儿／装到哪儿」，不是「用什么身份连的」：口令留在行里等于
/// 把一份凭证抄进备份账本，而账本随包被复制到卷外与异地。userinfo 取**最后一个**
/// `@` 之前的部分——口令里可以有 `@`。
fn endpoint_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let (authority, path) = match rest.split_once('/') {
        Some((a, p)) => (a, p),
        None => (rest, ""),
    };
    let host = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let database = path.split_once('?').map(|(d, _)| d).unwrap_or(path);
    if database.is_empty() {
        host.to_string()
    } else {
        format!("{host}/{database}")
    }
}

/// 从连接串里换掉数据库名。
///
/// 口令里可能有 `/`、`?` 之类会破坏朴素字符串替换的字符，所以从 `://` 之后
/// **第一个** `/` 切——那之前的整段是 authority（含 userinfo 与端口），不碰它。
fn with_database(url: &str, database: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    match rest.split_once('/') {
        Some((authority, path_and_query)) => {
            let query = path_and_query
                .split_once('?')
                .map(|(_, q)| format!("?{q}"))
                .unwrap_or_default();
            format!("{scheme}://{authority}/{database}{query}")
        }
        // 连接串里没有路径：数据库名取默认值，换名就是把路径补上。
        None => format!("{scheme}://{rest}/{database}"),
    }
}

/// 临时库上一条挂着不走、这一次清不掉的连接。
///
/// 只记判断要用到的几格：是不是这条连接有权发信号、是不是库自己的后台进程、
/// 以及报给人看时能指名道姓的用户与状态。
#[derive(Clone)]
struct ScratchBackend {
    pid: i32,
    user: String,
    state: String,
    signalable: bool,
    /// 没有 `usename` 的后台进程：自动清理、并行 worker 一类。它们不归任何角色
    /// 管，`pg_terminate_backend` 与 `DROP DATABASE … WITH (FORCE)` 对它们发信号
    /// 都只会得到 `permission denied`，但它们**本来就会自己结束**——刚灌完几十
    /// 张表的演练库上，自动清理几乎一定会在这时正在跑。
    background: bool,
}

impl ScratchBackend {
    fn describe(&self) -> String {
        format!("pid={} user={} state={}", self.pid, self.user, self.state)
    }
}

/// 后台进程最多等多久：36 次 × 5 秒 ＝ 三分钟。
///
/// 实测 2026-11-02 06:46:48：一趟演练全部比对通过，收尾时 `cog_drill` 上只有
/// 一个 `user=(后台进程)` 的 pid，`DROP … WITH (FORCE)` 报 `permission denied to
/// terminate process`，于是库没删掉；紧接着 06:46:49 开跑的第二趟在第一句
/// 「先删上一趟的残库」上就判了「这一趟没有开工」，一趟好包被读成不可恢复。
/// 那个后台进程是库自己的自动清理——刚灌进去几十张表的库上它几乎一定在跑，而
/// 它会自己收工。等服务端把自家的活干完，比报一个不由任何人控制的错误更接近事实。
///
/// 三分钟是按「大表自动清理不一定几秒就完」留的余量：一趟演练的预算是 3600 秒，
/// 收尾与预清理各最多等这么久，加起来仍是一个零头，而「上一趟的库清不掉、这一趟
/// 不开工」是整趟演练白跑。界是有的，不会无限等一个挂着不放的后台进程。
// cap: fixed — 没有一份「自动清理要走多久」的实测可依，所以取的是界不是量：36 × 5 ＝
// keep: 删掉后自动清理的等待要么没有界、要么一有抖动就放弃；由「36 × 5 秒」兜住
// 180 秒，远小于单趟预算 3600 秒，而它的代价只是一次多等几分钟，收益是一本会白跑的
// 演练。
const BACKGROUND_DRAIN_ATTEMPTS: u32 = 36;
// cap: fixed — 轮询间隔取 5 秒：自动清理收工的时刻不可预知，间隔只影响发现它走了的
// keep: 删掉后轮询密到白打盘，或稀到清理走了很久没发现；由「间隔只影响发现它走了的时刻」兜住
// 延迟；再短只是多问服务端几次，再长则等待的尾巴变粗。
const BACKGROUND_DRAIN_INTERVAL: Duration = Duration::from_secs(5);

/// 这一批剩下的连接里，还有没有值得再试一轮的。
///
/// 后台进程会自己走，同角色的连接下一轮会被掐掉，两种都值得等。别的角色的
/// 会话既掐不动也不会自己走——继续等只是把同一句错误推迟三分钟。
fn can_still_drain(left: &[ScratchBackend]) -> bool {
    !left.is_empty() && left.iter().all(|b| b.background || b.signalable)
}

/// `DROP DATABASE` 失败之后括号里那句话。
fn leftovers_text(left: &[ScratchBackend], waited: Duration) -> String {
    if left.is_empty() {
        return "此刻没有别的连接".to_string();
    }
    let list = left
        .iter()
        .map(ScratchBackend::describe)
        .collect::<Vec<_>>()
        .join("；");
    if left.iter().all(|b| b.background) {
        // 等过就说等过：否则读的人会以为程序一次都没试，下次还去查「为什么没权限」。
        format!(
            "还挂着：{list}（这些是库自己的后台进程，不由当前角色控制，会自己断开；\
             等到 {} 秒仍未断开）",
            waited.as_secs()
        )
    } else if left.iter().all(|b| !b.signalable) {
        // 全都不由当前角色控制时，`WITH (FORCE)` 自己的报错也是一句权限错误：
        // 读的人会去查「为什么我没有权限删这个库」，而真相是「库删不了是因为
        // 别人还连在上面，只能等它自己断」。把结论写在括号里，别让他去猜。
        format!("还挂着：{list}（这些连接不由当前角色控制，只能等它们自己断开）")
    } else {
        format!("还挂着：{list}")
    }
}

/// 删掉一个一次性数据库，连同它上面可能还挂着的连接。
///
/// `DROP DATABASE` 在有别的连接时拒绝执行，而崩溃过一次的演练会在服务端留下
/// 一个自己的连接直到 TCP 超时。先掐掉再删，否则「重新开始」会被上一次的残骸
/// 挡住，且挡住的形状是一个数据库错误而不是「上次没清干净」。
///
/// **掐得动的才掐**：`pg_terminate_backend` 对不属于自己的角色（尤其带超级用户位
/// 的角色）会让整条语句报错，而报错之后紧随其后的 `DROP DATABASE` 一次都不执行。
/// 于是一个别的角色留在演练库上的连接，会被读成「上一次没清干净」，而报出来的
/// 是一句权限错误——既指不出是谁占着，也说不清删没删过。实测 2026-11-02
/// 03:52:46 与 03:54:22 两次：`Only roles with the SUPERUSER attribute may
/// terminate processes of roles with the SUPERUSER attribute`，一趟演练因此
/// 在打开包之前就判了「这个包不可恢复」。
///
/// 所以这里只挑这条连接确实有权发信号的 pid，把清不掉的留在错误文本里点名。
///
/// 库名由调用方给：这条路径对「一次性数据库」通用，演练只是它的一个调用者，
/// 而测试必须能用一个自己的库名跑，不能去动服务端上真在用的那个。
pub async fn drop_scratch_database(live: &PgPool, database: &str) -> Result<(), String> {
    let mut waited = Duration::ZERO;
    let mut attempt = 0u32;
    loop {
        attempt += 1;
        let backends = backends_on(live, database).await?;
        for backend in backends.iter().filter(|b| b.signalable) {
            if let Err(e) = sqlx::query("SELECT pg_terminate_backend($1)")
                .bind(backend.pid)
                .execute(live)
                .await
            {
                // 挑过权限之后仍可能失败（进程刚退出、语句正处在不可中断的段里）。
                // 那几种都由下面那一问回答，不需要在这里提前收场。
                tracing::warn!(pid = backend.pid, error = %e, "演练库上的连接没掐掉");
            }
        }
        // `WITH (FORCE)` 收掉掐信号与 DROP 之间新冒出来的同角色连接：两步之间池子
        // 的后台关闭正好落地时，就是这一步差。它挡不住别的角色的连接，也挡不住
        // 库自己的后台进程——前一档由上面那次筛选和下面这句错误文本回答，后一档
        // 只能等（见 `BACKGROUND_DRAIN_ATTEMPTS`）。
        match sqlx::query(&format!(
            "DROP DATABASE IF EXISTS {} WITH (FORCE)",
            quoted_identifier(database)
        ))
        .execute(live)
        .await
        {
            Ok(_) => {
                // 等过就说等到什么：这一行是「等」这条腿在现网里唯一留下的痕迹，
                // 没有它，一次走了三分钟才删干净的收尾和一次立刻删掉的收尾在日志里
                // 逐字相同，读的人无从知道那三分钟是否真有必要。
                if waited > Duration::ZERO {
                    tracing::info!(
                        database,
                        waited_seconds = waited.as_secs(),
                        "演练库上的后台进程走完了，库删掉了"
                    );
                }
                return Ok(());
            }
            Err(e) => {
                let left = cog_core::logged_default!(backends_on(live, database).await);
                if !can_still_drain(&left) || attempt >= BACKGROUND_DRAIN_ATTEMPTS {
                    return Err(format!(
                        "删不掉 {database}：{e}（{}）",
                        leftovers_text(&left, waited)
                    ));
                }
                tracing::info!(
                    database,
                    holders = left.len(),
                    waited_seconds = waited.as_secs(),
                    "演练库上还挂着会自己走的进程，等它们走完再删"
                );
                tokio::time::sleep(BACKGROUND_DRAIN_INTERVAL).await;
                waited += BACKGROUND_DRAIN_INTERVAL;
            }
        }
    }
}

/// 库名进 SQL 时按标识符引用。
///
/// 库名在这里是调用方给的一段文本，绑定参数进不了 `DROP DATABASE` 的名字位。
/// 现在两个调用方给的都是编译期常量，但这条路径一旦多一个「名字来自配置」的调用者，
/// 不引用就是把配置当 SQL 执行。引号内的引号翻倍是 SQL 标识符的唯一转义。
fn quoted_identifier(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 装载前清空目标表的那一句。
///
/// 表名是数据库自己给出的标识符（包里的 `public.<表名>.csv` 就是它的来源），所以它
/// 与库名走同一个引用：引号翻倍，不丢字符。写成 `format!("\"{}\"", name)` 的版本在
/// 常见名字上逐字相同，只有一个名字里本来就带引号时才会拼出一句语法错的 SQL——而那
/// 恰好是恢复一份包、目标是「这次一定装回去」的时刻。
fn truncate_statement(tables: &[String]) -> String {
    let quoted: Vec<String> = tables.iter().map(|t| quoted_identifier(t)).collect();
    format!("TRUNCATE {} RESTART IDENTITY CASCADE", quoted.join(", "))
}

/// 那个库上此刻的连接。
///
/// `signalable` 是这条连接能不能对那个 pid 发信号：自己是超级用户时全都算；否则
/// 只有与自己同角色的进程算。`usesysid` 为空的是后台进程（自动清理一类），非超级
/// 用户碰不得，所以也落在不可发信号那一档——把它算成可发信号，整条语句又会因为
/// 一个不是连接的东西而失败。
async fn backends_on(live: &PgPool, database: &str) -> Result<Vec<ScratchBackend>, String> {
    let rows: Vec<(i32, Option<String>, Option<String>, bool)> = sqlx::query_as(
        "SELECT a.pid, a.usename::text, a.state, \
                coalesce((SELECT rolsuper FROM pg_roles WHERE rolname = current_user), false) \
                    OR (a.usesysid IS NOT NULL \
                        AND pg_has_role(current_user, a.usesysid, 'MEMBER')) AS signalable \
         FROM pg_stat_activity a \
         WHERE a.datname = $1 AND a.pid <> pg_backend_pid()",
    )
    .bind(database)
    .fetch_all(live)
    .await
    .map_err(|e| format!("读不到 {database} 上的连接：{e}"))?;
    Ok(rows
        .into_iter()
        .map(|(pid, user, state, signalable)| {
            let background = user.as_deref().is_none_or(str::is_empty);
            ScratchBackend {
                pid,
                user: user
                    .filter(|u| !u.is_empty())
                    .unwrap_or_else(|| "(后台进程)".to_string()),
                state: state.unwrap_or_else(|| "-".to_string()),
                signalable,
                background,
            }
        })
        .collect())
}

/// `backup_runs` 逐格比对的摘要：把给定标识的那些行按列文本拼起来取 md5。
///
/// 比的是**行文本**而不是几列：包里的 CSV 灌回来之后，任何一列不同都会让摘要
/// 不同，而逐列比较要在这里再抄一遍表结构，抄漏的那一列就永远比不到。
/// 标识由调用方从演练库读出来，两边都用同一份——用「源库有哪些行」去问会让
/// 备份之后才终局的行混进来，那种行在包里本来就不存在。
const RUNS_DIGEST_SQL: &str = "\
SELECT coalesce(md5(string_agg(t::text, E'\\n' ORDER BY t.run_id)), '') \
FROM backup_runs t WHERE run_id = ANY($1)";

/// 宿主定时器从 restic 仓库里观察到的东西。
///
/// 由 `backup-offsite-restic.sh` 写出：`observed_at` 是这一跑看仓库的时刻，
/// `newest_snapshot_at` 是 `restic snapshots` 报出的最新一个快照的时刻，
/// `key_created_at` 是 `restic key list` 里最新一把钥匙的创建时刻。
///
/// 两个仓库侧时刻都可以是 `null`——仓库里还没有快照，或者一个从没 init 过的
/// 仓库。那是「观察到了，里面没有」；`observed_at` 存在的意义就是把它与「没人
/// 观察」分开：后者没有这一行，前者有这一行、只是两个值是空。没有 `observed_at`
/// 的旧文件按 mtime 补上，文件在现场就说明有人看过。
#[derive(serde::Deserialize)]
struct OffsiteObservation {
    #[serde(default)]
    observed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    newest_snapshot_at: Option<DateTime<Utc>>,
    #[serde(default)]
    key_created_at: Option<DateTime<Utc>>,
    #[serde(default)]
    restore_size_bytes: Option<u64>,
    #[serde(default)]
    dedup_size_bytes: Option<u64>,
}

/// 读观察文件。不在就是没有观察过，不是错误；读不懂要留一条日志，因为那说明
/// 写者与读者对形状的理解已经分叉，而这一面会因此一直读作「没量过」。
fn read_offsite_observation(dir: &Path) -> Option<OffsiteObservation> {
    let path = dir.join("observation.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "异地仓库的观察文件读不出来，这一面按没量过记");
            return None;
        }
    };
    match serde_json::from_str::<OffsiteObservation>(&text) {
        Ok(mut observed) => {
            if observed.observed_at.is_none() {
                observed.observed_at = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .map(DateTime::<Utc>::from);
            }
            Some(observed)
        }
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "异地仓库的观察文件不是这一版认得的样子，这一面按没量过记");
            None
        }
    }
}

/// 演练在进度面上的名字。容器里的看门狗与容器外的存活探针读的是同一串拍子，
/// 两处的名字也必须是同一个：改一处而漏另一处，差别只是日志里少一个可对上的标识。
const DRILL_PROGRESS_TASK: &str = "backup-drill";
/// 备份那一跑在进度面上的名字。
const BACKUP_PROGRESS_TASK: &str = "backup";

/// 搬数据那几条路共用的名字：导出、灌回、打包、解包、算摘要。
///
/// 这些路一条都可能跑上几十分钟而不印一行日志——一次 COPY 就是一大段。只按「做完一步」
/// 记拍，一段本该在动的活看起来与卡死一模一样，判停就只能按时间杀了。所以记拍的粒度
/// 跟**工作量**走：搬过一块，就是一拍。
const DATA_PROGRESS_TASK: &str = "backup-data";

/// 对面还在干活的证据：库在这条事务上仍然在执行。
///
/// 有一整类「看起来什么也没动、其实正在干活」的时刻，本进程这一侧一个字节都读不到：
/// 大表 COPY 之前服务端还要把查询跑完、一条几千万行的 COPY 在 `finish` 上等服务端
/// 收尾。这些时刻 CPU 是平的、读到的字节是零，与卡死同形。唯一还看得见的证据在对面：
/// `pg_stat_activity` 里那条后端仍然 active。它记的是 [`cog_core::progress::mark`]，
/// 不进间隔水库——对面每秒报一次活会把水库填成一秒的间隔，把实测极值压低。
const PEER_PROGRESS_TASK: &str = "backup-peer";

/// 对面这条后台查询还活着的时长：自己消失了就退出，不额外留住一条连接。
struct PeerWatch {
    handle: tokio::task::JoinHandle<()>,
}

impl Drop for PeerWatch {
    fn drop(&mut self) {
        self.handle.abort();
    }
}

/// 盯着「这条后端还在不在执行」，在就记一拍。
///
/// 用池里另借一条连接去读 `pg_stat_activity`：正在 COPY 的那条连接上是发不出查询的，
/// 而它什么时候在等、等多久，只有从旁边看才看得见。借不到连接就不记——一条读不到的
/// 证据比一条编出来的证据好：编出来的会把卡死读成活。
fn watch_peer(pool: &PgPool, pid: i32) -> PeerWatch {
    let pool = pool.clone();
    let handle = tokio::spawn(async move {
        loop {
            tokio::time::sleep(cog_core::progress::WATCH_TICK).await;
            // 在等锁也算「还在执行」：等锁的后端是个活着的后端，它只是排在别人后面。
            // 把它排除掉，一个排在长事务后面等了一刻钟的 COPY 就会在本进程这条通道上
            // 读成静默——而它一动没动错，错的是我们只数了「在跑」没数「在等」。
            let state: Result<Option<bool>, sqlx::Error> =
                sqlx::query_scalar("SELECT state = 'active' FROM pg_stat_activity WHERE pid = $1")
                    .bind(pid)
                    .fetch_optional(&pool)
                    .await;
            match state {
                Ok(Some(true)) => cog_core::progress::mark(PEER_PROGRESS_TASK),
                // 这条后端已经不在、或者不在执行：没有证据，什么也不写。
                Ok(_) => {}
                Err(e) => {
                    tracing::debug!(error = %e, "读不到对面的状态，这一趟只剩本进程的记拍");
                    break;
                }
            }
        }
    });
    PeerWatch { handle }
}

/// 这条连接的后端 pid。读不到时返回 `None`：那是「没装上这条证据」，不是「它没在干活」。
async fn backend_pid(tx: &mut sqlx::PgConnection) -> Option<i32> {
    sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .ok()
}

/// 搬多少字节记一拍。它只决定读数的分辨率，不参与任何判断——判据是「多久没有一拍」，
/// 拍子越密，「静默」越接近「真的没在搬」。
// cap: fixed — 记拍粒度钉在这里，不是界；界是那个实测静默窗口
// keep: 删掉后记拍粒度跟着读缓冲走，进度条与实际静默窗口脱钩；由「记拍粒度钉在这里，不是界」兜住
// not-a-bound: 单位换算（定义性常量：改它只改单位，不改任何阈值行为）
const PROGRESS_BYTES_PER_BEAT: usize = 4 * 1024 * 1024;

/// 每搬过 [`PROGRESS_BYTES_PER_BEAT`] 字节记一拍。
///
/// 包一层读写而不是在每个循环里各写一遍：导出、灌回、打包、解包、算摘要五条路读或写
/// 的都是同一种流。任何一条忘了记拍，那一条就退回「按跑了多久判死」，而它在读数面上
/// 与真的停住分不开——正是这种分不开让误杀无从发现。
struct BeatsOnIo<T> {
    inner: T,
    moved: usize,
}

impl<T> BeatsOnIo<T> {
    fn new(inner: T) -> Self {
        Self { inner, moved: 0 }
    }

    fn note(&mut self, bytes: usize) {
        self.moved = self.moved.saturating_add(bytes);
        if self.moved >= PROGRESS_BYTES_PER_BEAT {
            self.moved = 0;
            cog_core::progress::beat(DATA_PROGRESS_TASK);
        }
    }
}

impl<T: std::io::Read> std::io::Read for BeatsOnIo<T> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.note(n);
        Ok(n)
    }
}

impl<T: std::io::Write> std::io::Write for BeatsOnIo<T> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.note(n);
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// 演练里「还在动」的拍子。
///
/// 判据是**多久没有任何一处推进**，不是这一趟总共用了多久，也不只是这一步开头到现在的
/// 距离：每一步开工记一次，搬数据的循环每搬过一块再记一次（[`DATA_PROGRESS_TASK`]）。
/// 只要还有一块在进去，静默就从那一块算起——判的是动静，不是时长。
///
/// 它同时就是进度文件的那一拍：容器外的存活探针读的是同一串拍子，所以两处不会一个
/// 说在动、一个说停了。
struct PassWatch;

impl PassWatch {
    fn new(_first: &'static str) -> Self {
        Self
    }

    /// 记一步的进度拍，供读数使用；不按静默判停。
    fn step(&self, _name: &'static str) {
        cog_core::progress::beat(DRILL_PROGRESS_TASK);
    }
}

/// 这一趟演练**开过工**：在收尾之前先落一行。
///
/// 收尾那一行（`backup_drills`）是结论，写在最后。于是一个被容器外探针杀掉的进程
/// 什么都不留，那一夜在账上与「根本没跑」同形——而它跑到了半路，可能已经建了一半
/// 临时库。开工先写一行，收尾再把它合上，三种形状就分开了：有 `finished_at`（自己
/// 走到了收尾）、有行没 `finished_at`（开过工，结局没被任何人看见）、没有行（没开过）。
///
/// 写不进去只是少一种读法，不是这一趟不能跑：它是证据，不是开工资格。
async fn open_drill_attempt(
    database_url: &str,
    drill_id: &str,
    started_at: chrono::DateTime<Utc>,
    opening_bound: &str,
) {
    use sqlx::Connection as _;
    let Ok(mut conn) = sqlx::PgConnection::connect(database_url).await else {
        return;
    };
    // 先把上一趟没合上的合上：被杀掉的进程回不来写自己那一行，而一行永远开着就等于
    // 说「它还在跑」。和 `backup_runs` 的 `abandon_overdue` 同一条道理，区别只是这里
    // 由下一趟开工顺手扫——演练同时只许一场（会话咨询锁），所以开工那一刻之前还开着的
    // 只可能是上一次没走完的那一场。
    if let Err(e) = sqlx::query(
        "UPDATE backup_drill_attempts SET finished_at = now(), ended_by = 'never_seen' \
         WHERE ended_by IS NULL AND drill_id <> $1",
    )
    .bind(drill_id)
    .execute(&mut conn)
    .await
    {
        tracing::warn!(drill_id, error = %e, "上一次没走完的开工行没合上：账上会多一行「还在飞」");
    }
    if let Err(e) = sqlx::query(
        "INSERT INTO backup_drill_attempts (drill_id, started_at, opening_silence_bound) \
         VALUES ($1, $2, $3) ON CONFLICT (drill_id) DO NOTHING",
    )
    .bind(drill_id)
    .bind(started_at)
    .bind(opening_bound)
    .execute(&mut conn)
    .await
    {
        tracing::warn!(drill_id, error = %e, "开工那一行没落下来：这一趟若被杀掉，账上读得出「没跑」而读不出「跑到半路」");
    }
}

/// 这一趟走到了收尾，把开工那一行合上。
///
/// 只有走到这里的那一趟才会合上它；被外部杀掉的那一趟永远停在这一步之前，于是
/// 「开过工、结局没被看见」在账上是一个可查的形状，而不是一句推测。
async fn close_drill_attempt(database_url: &str, drill_id: &str) {
    use sqlx::Connection as _;
    let Ok(mut conn) = sqlx::PgConnection::connect(database_url).await else {
        return;
    };
    // 收尾的时刻取库里的 now()：与 `started_at` 同一个钟（那一格也是这么写的），
    // 表上的 `finished_at >= started_at` 才不会因为两个钟的偏差把这一趟读成倒流。
    if let Err(e) = sqlx::query(
        "UPDATE backup_drill_attempts SET finished_at = now(), ended_by = 'itself' \
         WHERE drill_id = $1 AND ended_by IS NULL",
    )
    .bind(drill_id)
    .execute(&mut conn)
    .await
    {
        tracing::warn!(drill_id, error = %e, "收尾没合上开工那一行：这一趟会被读成「结局没被看见」");
    }
}

/// 演练：把一个包装进空库，读它装成了什么。
///
/// 失败不返回 `Err` 而是落进 `error`：一次演练的失败是要**被记录下来**的结果，
/// 不是这个函数自己的故障。调用方连不上源库是唯一的例外——那时也没有地方把结果
/// 写下去了。
pub async fn run_drill(cfg: &DrillConfig, live: &PgPool) -> BackupDrillRecord {
    let started_at = Utc::now();
    let mut drill = BackupDrillRecord {
        drill_id: format!("drill-{}", started_at.format(TIMESTAMP_FORMAT)),
        started_at,
        finished_at: started_at,
        package: None,
        package_written_at: None,
        package_bytes: None,
        restore_source: None,
        restore_target: None,
        silence_bound: None,
        segment_skew_seconds: None,
        segment_skew_bound_seconds: None,
        packages_on_volume: 0,
        oldest_package_at: None,
        offsite_newest_at: None,
        offsite_matches_newest: None,
        offsite_missing_packages: None,
        offsite_observed_at: None,
        offsite_remote_newest_at: None,
        offsite_key_created_at: None,
        credential_violations_backup_pvc: None,
        credential_violations_offsite: None,
        credential_violations_state_dir: None,
        tables_restored: None,
        tables_expected: None,
        rows_restored: None,
        rows_expected: None,
        source_runs_matched: None,
        generated_columns_recomputed: Vec::new(),
        tables_without_a_home: Vec::new(),
        artifacts_expected: 0,
        artifacts_restored: 0,
        artifact_readings: Vec::new(),
        artifact_errors: Vec::new(),
        error: None,
    };

    // 先自己走一遍目录。这一对数不取自写者的 kept_after：演练存在的理由之一
    // 就是「写者说自己留了几个」需要一个不靠它的读者。
    //
    // 列不出来是这一趟的失败，不是「卷上一个包都没有」：折成空表时，点名了
    // `package` 的那一趟照样会打开那一份、带着 `volume_packages=0` 报成功。
    let volume_listing = packages_in(&cfg.backup_dir);
    let packages = match &volume_listing {
        Ok(packages) => packages.clone(),
        Err(e) => {
            tracing::warn!(
                dir = %cfg.backup_dir.display(),
                error = %e,
                "演练：备份卷列不出来，这一趟记作失败"
            );
            Vec::new()
        }
    };
    drill.packages_on_volume = packages.len() as i32;
    drill.oldest_package_at = packages
        .first()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .and_then(package_instant);

    // 卷外那一份也自己走一遍。和卷上那一对数同一个道理：写者说它复制了，不如
    // 读者自己看见它在。没有配置落点时这一列留空，「从来没有过一份」与「复制
    // 停了」于是由两条不同的读数分开说。
    if let Some(dir) = &cfg.offsite_dir {
        drill.offsite_newest_at = match packages_in(dir) {
            // 列不出来时这一格留空：它是「没量到」，与「卷外一份都没有」用同一种
            // 缺席表示，规则读缺席，不会把一个没量到的 0 当成读数。
            Err(e) => {
                tracing::warn!(
                    dir = %dir.display(),
                    error = %e,
                    "演练：卷外目录列不出来，这一面记作没量到"
                );
                None
            }
            Ok(packages) => packages
                .last()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .and_then(package_instant),
        };
    }

    // 卷外覆盖了窗口的多少份：卷上每一份去卷外目录找同名的那一份，找不到的就是
    // 「只有这一份」。只比最新那份回答不了这件事——复制是后来才打开的时候，更早
    // 写出来的几份从来没被复制过，而最新那一列照样是绿的、照样是今晚的。
    if let Some(dir) = &cfg.offsite_dir {
        drill.offsite_missing_packages = match packages_in(dir) {
            // 卷外那张表读不出来时，缺口数不是 0 也不等于卷上的份数：它是没量到。
            Err(e) => {
                tracing::warn!(
                    dir = %dir.display(),
                    error = %e,
                    "演练：卷外目录列不出来，缺口数记作没量到"
                );
                None
            }
            Ok(offsite) => Some(missing_from_window(&packages, &offsite)),
        };
    }

    // 仓库侧的两个时刻：宿主那一跑把 `restic snapshots` / `restic key list` 读到的
    // 结果写成一份观察文件，这里只读它。文件不在 = 这一面从来没有被观察过，账本
    // 两列留空；规则从「没有读数」与「读数老了」里各读一条，两种形状分开报。
    if let Some(dir) = &cfg.offsite_state_dir {
        if let Some(observed) = read_offsite_observation(dir) {
            drill.offsite_observed_at = observed.observed_at;
            drill.offsite_remote_newest_at = observed.newest_snapshot_at;
            drill.offsite_key_created_at = observed.key_created_at;
            tracing::info!(
                restore_size_bytes = observed.restore_size_bytes,
                dedup_size_bytes = observed.dedup_size_bytes,
                "offsite repository size readings (dedup vs full restore size)"
            );
        }
    }

    // 三处凭证材料的现场：包卷、卷外副本、宿主状态目录。演练是唯一以 root
    // 同时挂着这三处的进程，所以这门由它来量；宿主定时器只看得见它自己挨着
    // 的那一个目录。没配落点的那一类留空，读作「这个安装没有这一处」。
    drill.credential_violations_backup_pvc = credential_violations_in(&cfg.backup_dir);
    if let Some(dir) = &cfg.offsite_dir {
        drill.credential_violations_offsite = credential_violations_in(dir);
    }
    if let Some(dir) = &cfg.offsite_state_dir {
        drill.credential_violations_state_dir = credential_violations_in(dir);
    }

    open_drill_attempt(
        &cfg.database_url,
        &drill.drill_id,
        drill.started_at,
        "unbounded",
    )
    .await;
    let watch = PassWatch::new("开工");
    let outcome = match volume_listing {
        Err(e) => Err::<(), Box<dyn std::error::Error>>(format!("卷上的包列不出来：{e}").into()),
        Ok(_) => drill_once(cfg, live, packages, &mut drill, &watch).await,
    };
    if let Err(e) = outcome {
        drill.error = Some(scrub_error(&e.to_string(), &cfg.database_url));
    }
    drill.finished_at = Utc::now();
    // 这一趟是**按哪个界在跑**，与这一趟自己量到的最长间隔一起写进行上。判停的界只住在
    // `progress_bounds` 的当前值里，下一趟收尾就把它覆盖；没有这一格，一趟跑成功的、
    // 被外部杀掉的、从没跑过的演练，事后都说不出它当时有没有一个界、界是多少。
    // 词与进度文件同一份（[`cog_core::declared_wall::Bound::words`]）：`unbounded` 是
    // 「还没有人量过」，不是缺席。
    drill.silence_bound = None;
    // 走到这里说明这一趟看见了结尾。合上开工那一行之后，账上剩下的没合上的行就都是
    // 「开过工、结局没被任何人看见」——被探针杀掉的那一趟正是其中之一。
    close_drill_attempt(&cfg.database_url, &drill.drill_id).await;
    drill
}

/// 同一时刻只许一场演练。临时库名是固定的（崩溃残留因此有确定的答案），代价是两场
/// 同时开工时后一场会把前一场的库 `DROP DATABASE` 掉——2026-10-19 实测：17:27 起的那场
/// 被 17:35 起的另一场杀掉，记成 failed，而它的失败与包无关。这个会话级咨询锁只回答
/// 一件事：「此刻还有人在演练吗」。拿去问库，比在部署里约定「别同时跑」可靠。
///
/// 返回的连接必须活到这一跑结束：锁挂在会话上，会话结束锁才释放。用一条**池外**的
/// 独立连接而不是池里借来的：池里的会话被归还后仍活着，锁会跟着它留给下一个借用者，
/// 而这一跑的每一条提前返回（某一份包失败就停）都不该需要记得手动释放。
pub async fn claim_drill_lock(
    database_url: &str,
) -> Result<Option<sqlx::PgConnection>, sqlx::Error> {
    use sqlx::Connection as _;
    let mut conn = sqlx::PgConnection::connect(database_url).await?;
    let held: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(DRILL_LOCK_KEY)
        .fetch_one(&mut conn)
        .await?;
    if held {
        Ok(Some(conn))
    } else {
        Ok(None)
    }
}

/// 口令与包的实际状态对不上时，演练不能判绿。
///
/// 为什么这由演练来问：它是唯一同时拿着口令、又看得见包头的进程。写端在没拿到口令
/// 时照写明文、只留一条 warn，于是「加密开关打开了」在部署字段里成立、在盘上不成立
/// 的那一刻，没有任何读数会红——除非演练在这里拦一下。反过来，包已经是密文而演练
/// 这一跑没有口令时，它同样证明不了今晚这份装得回去。
fn encryption_effect_mismatch(keyed: bool, newest_encrypted: bool) -> Option<&'static str> {
    match (keyed, newest_encrypted) {
        (true, false) => Some(
            "演练这一跑带着口令，但卷上最新那份包是明文：写端没拿到 COGNEVA_BACKUP_PACKAGE_KEY，加密没有生效",
        ),
        (false, true) => Some(
            "卷上最新那份包是密文，但演练这一跑没有口令：这一份装不回去，演练证明不了今晚的备份",
        ),
        _ => None,
    }
}

/// 读最新那份包的头，把「口令在不在」和「包是不是密文」对一遍。读文件这一半单独
/// 拿出来，是因为「判断写对了」和「判断接上了」是两件事：只测纯函数的话，调用点
/// 漏掉也照样全绿。
fn newest_package_key_mismatch(newest: &Path, keyed: bool) -> std::io::Result<Option<String>> {
    let encrypted = crate::backup_crypto::package_is_encrypted(newest)?;
    Ok(encryption_effect_mismatch(keyed, encrypted)
        .map(|reason| format!("{reason}（最新一份：{}）", newest.display())))
}

/// 包里有没有 Secret 清单。凭证永不进包，与包是否加密无关：明文包里是可读副本，
/// 密文包里也只是把同样的凭证换了一层封装。写端现在从不导出这两片，这条挡的是旧
/// 代码写下的、还在保留窗口里的包；拿得到口令时连密文包也一起看。
fn package_carrying_credentials(
    pkg: &Path,
    key: Option<&crate::backup_crypto::PackageKey>,
) -> std::io::Result<Option<String>> {
    let encrypted = crate::backup_crypto::package_is_encrypted(pkg)?;
    let file = std::fs::File::open(pkg)?;
    let reader: Box<dyn std::io::Read> = if encrypted {
        match key {
            Some(key) => Box::new(key.open(file)?),
            // 没有口令读不开密文包；口径不一致由 newest_package_key_mismatch 先报。
            None => return Ok(None),
        }
    } else {
        Box::new(file)
    };
    // 扫整份包找 Secret 清单要把它解压读一遍；每读一块记一拍，否则探针会把
    // 一次正常的整包检查读成静默卡死。
    let decoder = zstd::Decoder::new(BeatsOnIo::new(reader))?;
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries()? {
        let entry = entry?;
        let path = entry.path()?;
        let in_secrets_dir = path
            .components()
            .any(|c| c.as_os_str() == std::ffi::OsStr::new(SECRETS_DIR));
        let is_manifest = path
            .extension()
            .is_some_and(|e| e == std::ffi::OsStr::new("yaml"));
        if in_secrets_dir && is_manifest {
            let form = if encrypted { "密文" } else { "明文" };
            return Ok(Some(format!(
                "卷上最新那份包（{form}）里带着 Secret 清单（{}）：凭证不进备份包是终态规则，\
                 不论包是否加密。写端现在不再导出，盘上这一份是旧代码写的——按已泄漏处理\
                 （轮换相关凭证并清掉旧包），新包不再产生清单（最新一份：{}）",
                path.display(),
                pkg.display()
            )));
        }
    }
    Ok(None)
}

async fn drill_once(
    cfg: &DrillConfig,
    live: &PgPool,
    packages: Vec<PathBuf>,
    drill: &mut BackupDrillRecord,
    watch: &PassWatch,
) -> Result<(), Box<dyn std::error::Error>> {
    // 每一步开工先记一拍：静默界量的是「这一步多久没推进」，而判词要点名的是
    // 这一步在干什么。名字写在这里，与 `PassWatch::step` 的文档是同一件事。
    watch.step("核最新那份包");
    // 问的是卷上最新那份，不是这一趟打开的：轮换窗口里旧包本来就是明文，点名去开
    // 一份旧包不能替最新那份回答「写端到底用没用口令」。
    if let Some(newest) = packages.last() {
        let key = crate::backup_crypto::PackageKey::from_env();
        let keyed = key.is_some();
        if let Some(reason) = newest_package_key_mismatch(newest, keyed)? {
            return Err(reason.into());
        }
        // 读包的人与写包的人得是同一个专用 uid，而且不能是 root。这件事没有
        // 别的读数：谁哪天以 root 往卷里写了一份包，下一场演练不会报「属主不对」，
        // 而是要么读不了（报成「包坏了」），要么在 root 上照样读得动、永远沉默。
        // 所以这里把它判成红，阈值就是「最新那份的属主 = 此刻读它的 uid」。
        if let Some(reason) = package_owner_violation(newest) {
            return Err(reason.into());
        }
        // 包里带着凭证清单＝包这个载体又成了凭证副本；不论明文还是密文都判红。
        if let Some(reason) = package_carrying_credentials(newest, key.as_ref())? {
            return Err(reason.into());
        }
    }
    watch.step("选这一趟要开的包");
    let package = choose_package(&packages, cfg.package.as_deref())
        .map_err(|e| format!("{}：{e}", cfg.backup_dir.display()))?;
    // `outcome=ok` 只说明这一趟跑完了，「读到的是老包」也能 ok。没点名时的默认
    // 那一趟必须是卷上最新那份——否则每晚的绿覆盖的不是今晚写出来的包。
    if let Some(reason) =
        default_pass_must_open_the_newest(&package, &packages, cfg.package.is_some())
    {
        return Err(reason.into());
    }
    let name = package
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("backup package name is not valid UTF-8")?
        .to_string();
    drill.package_written_at = package_instant(&name);
    if drill.package_written_at.is_none() {
        return Err(format!("包名 {name} 里读不出时刻，无法判断它是什么时候写的").into());
    }
    drill.package_bytes = std::fs::metadata(&package).ok().map(|m| m.len() as i64);
    // 留一份名字到清单解析之后：打开的那份字节要拿它跟账本里的那一跑对时。
    drill.package = Some(name.clone());

    // 卷外那一份是不是卷上**最新**那份：同名、同字节数。名字相同而大小不同是复制
    // 写到一半，名字不同是它停在了更早的那一晚——两种都是「第二份不是今晚的备份」，
    // 但它们各自对应不同的修法，所以这里只回答「是不是同一份」，原因留给读的人。
    //
    // 比的是卷上最新那份，不是这一趟打开的那份：读这一列的是「卷外那份是不是最新」
    // 的规则，点名开一份旧包时拿旧包去比，会把一条本来绿的规则判红。
    if let Some(dir) = &cfg.offsite_dir {
        drill.offsite_matches_newest = match packages_in(dir) {
            // 读不出来时这一格留空：「是不是同一份」没有量到，不写成「不是」。
            Err(e) => {
                tracing::warn!(
                    dir = %dir.display(),
                    error = %e,
                    "演练：卷外目录列不出来，这一面记作没量到"
                );
                None
            }
            Ok(offsite) => offsite
                .last()
                .zip(packages.last())
                .map(|(copy, volume)| same_file(copy, volume)),
        };
    }

    // 解包先做：包本身坏了要在这里停，不能等到把库删了再发现。
    watch.step("解包");
    let extract_root = std::env::temp_dir().join(format!("cogneva-drill-{}", uuid::Uuid::new_v4()));
    let tree = TempTree(extract_root.clone());
    let pkg_dir = untar_package(&package, &extract_root)?;

    watch.step("读清单");
    let manifest: BackupManifest =
        serde_json::from_str(&std::fs::read_to_string(pkg_dir.join(MANIFEST_FILE))?)?;
    tracing::info!(
        package = %package.display(),
        created_at = %manifest.created_at,
        revision = %manifest.revision,
        "drill: package opened"
    );
    // 名字说这是哪一晚的包，内容也得这么说。这一条不读 outcome：它问的是「开的是
    // 不是这一份」，而一套把旧包改名当成新包的流程每一晚都会 ok。
    watch.step("对账本：包名是不是那一跑的");
    if let Some(reason) = package_belongs_to_its_run(live, &name, &manifest.created_at).await? {
        return Err(reason.into());
    }
    // 名字对上了还不够：盘上这串字节也得还是写它那一跑交给卷的那一串。一条能解开的
    // 包也可能已经不是原件——坏块、截断补零、被同名文件覆盖，恢复时会以数据不对的形式
    // 暴露，而不是以「包坏了」的形式。
    watch.step("核校验和");
    if let Some(reason) = package_checksum_mismatch(live, &name, &package).await? {
        return Err(reason.into());
    }
    watch.step("按清单核产物");
    // 清单说这个包里有什么，此刻盘上是事实。这一段覆盖的是 qdrant 与对象层：
    // 它们不进空库，能核的就是「清单声明的字节与文件数是不是真的在包里」。
    verify_package_against_manifest(&pkg_dir, &manifest)?;
    // 恢复端会拒收的包，演练不能判绿：演练要说的是「今晚这份装得回去」，而不
    // 是「包能解开」。跨段偏差是恢复端的第一道拒绝，这里先问同一句话。
    if let Err(e) = check_segment_skew(&manifest) {
        return Err(format!("恢复端会拒绝这个包：{e}").into());
    }
    // 缺不可重建权威面的包，恢复端默认会拒绝；演练不能把它判成可恢复。
    if let Some(refusal) = lossless_restore_refusal(&manifest, false) {
        return Err(format!("恢复端会拒绝这个包：{refusal}").into());
    }
    if let Err(e) = self_rebuilding_surface_plan(&manifest) {
        return Err(format!("恢复端会拒绝这个包：{e}").into());
    }
    // 判过界之后再记读数：这个包自己声明的偏差与界一起进账本，面板上才看得见
    // 「离界还有多远」。旧包没有分段表，两列留空——没有声明就没有可比的数。
    if let Ok((_, _, skew)) = segment_span(&manifest.segments) {
        drill.segment_skew_seconds = Some(skew);
        // db-column: backup_drills.segment_skew_bound_seconds — derived — backup.rs segment_skew_bound(run_deadline_seconds)：包里声明的跨段界＝这一趟的期限
        // db-column: backup_drills.segment_skew_seconds — not-a-bound — 那一趟实测的跨段偏差
        drill.segment_skew_bound_seconds = Some(manifest.max_segment_skew_seconds as i64);
    }
    verify_artifact_stores(&pkg_dir, &manifest, drill).await;
    if manifest.postgres.tables.is_empty() {
        return Err("包的清单没有声明任何表，装回去之后无论对不对都证明不了什么".into());
    }

    // 空库：先删上一次的残骸，再建。删在建之前而不是用完就删，是因为「崩溃
    // 留下了一份旧数据」和「这次装回来的数据」混在一起时，计数会照样对得上。
    // 清不掉上一趟的残库时，这一趟其实**连包都没打开**：报出来的话要说「开工
    // 没开始」，不能说成「这个包装不回去」。两件事的修法差得很远——一处是清理，
    // 一处是包——而一句「演练没有证明这个包可恢复」会把前者写成后者。
    watch.step("建空库");
    drop_scratch_database(live, DRILL_DATABASE)
        .await
        .map_err(|e| format!("上一趟演练的临时库清不掉，这一趟没有开工：{e}"))?;
    sqlx::query(&format!("CREATE DATABASE {DRILL_DATABASE}"))
        .execute(live)
        .await?;
    let scratch_url = with_database(&cfg.database_url, DRILL_DATABASE);
    // 两边各记一条，判「装到哪儿」才判得了。只有目标那一格时，读的人无法说
    // 「同一个服务器上的另一个库」与「另一台机器」有什么区别——而演练要回答的
    // 正是后者：这一套装得回去，还是这一套**换台机器**也建得起来。
    drill.restore_source = Some(endpoint_of(&cfg.database_url));
    drill.restore_target = Some(endpoint_of(&scratch_url));
    tracing::info!(database = DRILL_DATABASE, "drill: scratch database created");

    watch.step("恢复并逐表对数");
    let result =
        restore_and_compare(cfg, live, &scratch_url, &pkg_dir, &manifest, drill, watch).await;
    watch.step("删临时库");
    // 无论成败都把库删掉：留着它下一次会先删，但磁盘里那份 1 GB 的残库会一直在。
    if let Err(e) = drop_scratch_database(live, DRILL_DATABASE).await {
        tracing::warn!(error = %e, "drill: 临时库没删掉，下一次演练开工时会再删一次");
    }
    drop(tree);
    result
}

/// 从包里把产物层逐项读回来，与 manifest 的声明比。
///
/// 这不是「解开了」：每个策略库要回答版本数、链头版本与 hash、ACTIVE 指向哪个
/// 版本，并且链校验通过；每个 decision_stats 要回答组数与试验数。读不回来的
/// 单元进 `artifact_errors`，并让这一跑变红——包变大不是证据。
async fn verify_artifact_stores(
    pkg_dir: &Path,
    manifest: &BackupManifest,
    drill: &mut BackupDrillRecord,
) {
    for root in &manifest.artifacts {
        if !is_plain_file_name(&root.root) {
            drill.artifact_errors.push(format!(
                "artifacts: root name {:?} is not a plain path segment",
                root.root
            ));
            continue;
        }
        // 每一个产物根都是一个工作单元：逐个核对可以跑很久，但每过一个根就说明这一跑
        // 还在往前走，不该被读成停住。
        cog_core::progress::beat(DATA_PROGRESS_TASK);
        let base = pkg_dir.join(ARTIFACTS_DIR).join(&root.root);
        if root.policies_present {
            let store = cog_reflection::PolicyStore::new(cog_reflection::policies_path(&base));
            for reported in &root.policy_stores {
                drill.artifacts_expected += 1;
                match verify_one_store(&store, &root.root, reported).await {
                    Ok(line) => {
                        drill.artifacts_restored += 1;
                        drill.artifact_readings.push(line);
                    }
                    Err(e) => drill
                        .artifact_errors
                        .push(format!("{}/policies/{}: {e}", root.root, reported.name)),
                }
            }
        }
        if let Some(workspace) = &root.workspace {
            drill.artifacts_expected += 1;
            match measure_tree(&base.join(cog_gateway::ide::WORKSPACE_SUBDIR)) {
                Ok((files, bytes)) if files == workspace.files && bytes == workspace.bytes => {
                    drill.artifacts_restored += 1;
                    drill
                        .artifact_readings
                        .push(format!("{}/workspace: {files} 个文件 / {bytes} 字节", root.root));
                }
                Ok((files, bytes)) => drill.artifact_errors.push(format!(
                    "{}/workspace: 包内实测 {files} 个文件 / {bytes} 字节，清单声明 {} 个 / {} 字节",
                    root.root, workspace.files, workspace.bytes
                )),
                Err(e) => drill
                    .artifact_errors
                    .push(format!("{}/workspace: 读不出来：{e}", root.root)),
            }
        }
        if let Some(stats) = &root.decision_stats {
            drill.artifacts_expected += 1;
            let path = cog_reflection::decision_stats_path(&base);
            match verify_one_stats(&path, &root.root, stats) {
                Ok(line) => {
                    drill.artifacts_restored += 1;
                    drill.artifact_readings.push(line);
                }
                Err(e) => drill.artifact_errors.push(format!(
                    "{}/meta_learning/decision_stats.json: {e}",
                    root.root
                )),
            }
        }
    }
    // 「读得出组数与试验数」证明的是包里的字节完好；它证明不了写者拿到这份字节
    // 还能继续记决策。两件事分开判：一份读得回但写不进去的统计，换机后表现得
    // 和「从来没记过」一样。
    if manifest
        .artifacts
        .iter()
        .any(|r| r.decision_stats.is_some())
    {
        drill.artifacts_expected += 1;
        match decision_roundtrip(pkg_dir, manifest).await {
            Ok(line) => {
                drill.artifacts_restored += 1;
                drill.artifact_readings.push(line);
            }
            Err(e) => drill
                .artifact_errors
                .push(format!("decision_roundtrip: {e}")),
        }
    }
    if !drill.artifact_errors.is_empty() && drill.error.is_none() {
        drill.error = Some(format!(
            "产物层读回失败 {} 项：{}",
            drill.artifact_errors.len(),
            drill.artifact_errors[0]
        ));
    }
}

/// 决策往返：把包里的产物层写回一个空的数据根，用引擎记一条决策，再把文件读回来，
/// 断言那条决策在里面。
///
/// 走的是恢复端真正用的那条写回路径（`restore_artifacts_into`），不是就地读包：
/// 要判的是「写回去的那一份还能被写者接着用」，而不是「包里的字节解析得开」。
/// 记进去的决策带一个固定名字，读回时按它取——其他格子的数值原样不动。
async fn decision_roundtrip(
    pkg_dir: &Path,
    manifest: &BackupManifest,
) -> Result<String, Box<dyn std::error::Error>> {
    use cog_core::{DecisionCategory, DecisionGroupKey, DecisionOutcome};

    let scratch_root =
        std::env::temp_dir().join(format!("cogneva-roundtrip-{}", uuid::Uuid::new_v4()));
    let _tree = TempTree(scratch_root.clone());
    let mut targets = Vec::new();
    for root in &manifest.artifacts {
        if !is_plain_file_name(&root.root) {
            return Err(format!(
                "manifest artifact root {:?} is not a plain path segment",
                root.root
            )
            .into());
        }
        let dir = scratch_root.join(&root.root);
        std::fs::create_dir_all(&dir)?;
        targets.push((root.root.clone(), dir));
    }
    let readings = restore_artifacts_into(pkg_dir, manifest, &targets).await?;

    // 取第一个真带决策统计的根：包里的统计可能只在主根上。
    let root = manifest
        .artifacts
        .iter()
        .find(|r| r.decision_stats.is_some())
        .ok_or("包里没有任何决策统计段")?;
    let path = cog_reflection::decision_stats_path(&scratch_root.join(&root.root));
    let snapshot = cog_reflection::DecisionStatsSnapshot::new(path.clone());
    let engine = cog_reflection::MetaLearningEngine::with_durable_state(
        std::sync::Arc::new(cog_reflection::InMemoryRecorder::default()),
        snapshot.clone(),
    )
    .await;
    let group = DecisionGroupKey::by_task_type("drill-roundtrip");
    engine
        .record(
            DecisionCategory::PgeMode,
            &group,
            DECISION_ROUNDTRIP_DECISION,
            DecisionOutcome::Success,
        )
        .await?;

    let restored = snapshot
        .load()
        .await?
        .ok_or_else(|| format!("写完之后 {} 读不出来", path.display()))?;
    let cell = restored
        .get(&(DecisionCategory::PgeMode, group.clone()))
        .and_then(|stats| stats.counts.get(DECISION_ROUNDTRIP_DECISION))
        .copied();
    // 记一条新决策后，原有历史的试验数必须原样还在、且只多这一条。少了说明
    // 引擎读到的是空表、写回的是重写过的空表——这种现象在「新决策读得回来」
    // 的读数里完全看不出来，而它正是换机后证据归零的样子。
    let trials: u64 = restored
        .values()
        .flat_map(|s| s.counts.values())
        .map(|(attempts, _)| u64::from(*attempts))
        .sum();
    let declared = root.decision_stats.as_ref().map_or(0, |s| s.trials);
    if trials != declared + 1 {
        return Err(format!(
            "写回后的试验数是 {trials}，包里声明 {declared} + 探针 1：原有历史没有原样留住"
        )
        .into());
    }
    match cell {
        Some((attempts, successes)) if attempts == 1 && successes == 1 => Ok(format!(
            "{}/meta_learning decision_roundtrip=ok group={} attempts=1 successes=1 历史试验数={declared}（写回 {} 项）",
            root.root,
            group.as_str(),
            readings.len()
        )),
        other => Err(format!(
            "记进去的决策读不回来：{}({:?}) = {other:?}",
            group.as_str(),
            DECISION_ROUNDTRIP_DECISION
        )
        .into()),
    }
}

/// 往返里写进去的那个决策名。它是探针，不是产品决策：读回时按这个名字取，
/// 名字里写清来历，免得日后有人在真实的计数里找它。
const DECISION_ROUNDTRIP_DECISION: &str = "drill_roundtrip_probe";

async fn verify_one_store(
    store: &cog_reflection::PolicyStore,
    root: &str,
    reported: &PolicyStoreReport,
) -> Result<String, String> {
    if let Some(problem) = &reported.problem {
        return Err(format!("打包时已经读出问题：{problem}"));
    }
    let name = &reported.name;
    let versions = store.list_versions(name).await.map_err(|e| e.to_string())?;
    if versions.len() as u64 != reported.versions {
        return Err(format!(
            "包里 {} 个版本，清单声明 {}",
            versions.len(),
            reported.versions
        ));
    }
    let head = *versions.last().ok_or("包里没有版本文件")?;
    let head_artifact = store
        .load_version(name, head)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("链头版本 {head:06} 读不出来"))?;
    if head != reported.head_version || head_artifact.hash != reported.head_hash {
        return Err(format!(
            "链头不一致：包里 {head:06}/{}，清单 {}/{}",
            head_artifact.hash, reported.head_version, reported.head_hash
        ));
    }
    let active = store
        .load_active(name)
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| {
            format!(
                "ACTIVE 指向的版本不在包里（清单说 {}）",
                reported.active_version
            )
        })?;
    if active.version != reported.active_version || active.hash != reported.active_hash {
        return Err(format!(
            "ACTIVE 不一致：包里 {}/{}，清单 {}/{}",
            active.version, active.hash, reported.active_version, reported.active_hash
        ));
    }
    if !store.verify_chain(name).await.map_err(|e| e.to_string())? {
        return Err("版本链校验不通过".into());
    }
    Ok(format!(
        "{root}/policies/{name} versions={} head={:06} active={:06}",
        reported.versions, reported.head_version, reported.active_version
    ))
}

fn verify_one_stats(
    path: &Path,
    root: &str,
    reported: &DecisionStatsReport,
) -> Result<String, String> {
    let metadata = std::fs::symlink_metadata(path).map_err(|e| format!("读不到：{e}"))?;
    if !metadata.file_type().is_file() {
        return Err("不是普通文件".into());
    }
    let bytes = metadata.len();
    if bytes != reported.bytes {
        return Err(format!("{} 字节，清单声明 {}", bytes, reported.bytes));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("读不到：{e}"))?;
    let (groups, trials) = decision_stats_counts(&text).map_err(|e| format!("解析失败：{e}"))?;
    if groups != reported.groups || trials != reported.trials {
        return Err(format!(
            "组/试验 {groups}/{trials}，清单声明 {}/{}",
            reported.groups, reported.trials
        ));
    }
    Ok(format!(
        "{root}/meta_learning groups={} trials={}",
        reported.groups, reported.trials
    ))
}

async fn restore_and_compare(
    cfg: &DrillConfig,
    live: &PgPool,
    scratch_url: &str,
    pkg_dir: &Path,
    manifest: &BackupManifest,
    drill: &mut BackupDrillRecord,
    watch: &PassWatch,
) -> Result<(), Box<dyn std::error::Error>> {
    // 表结构必须由**这个镜像**的迁移建出来：恢复只做 TRUNCATE + COPY，目标是
    // 一个跑完迁移的空库。改用模板库复制会更快，但那要求源库上没有别的连接——
    // 而源库此刻正被整个平台用着。
    // 四段各记一拍、各记一行耗时：这个数随时间涨（库在长），而「一趟多少秒」是
    // 一个总数，读的人分不出是迁移、建结构、灌数据还是逐表对数长出来的。这一步
    // 静默到界时，账上点名的是这四段里的哪一段，比一句「停了」多一个坐标。
    watch.step("恢复：跑迁移");
    let phase = std::time::Instant::now();
    cog_storage::migrate::Migrator::new(&cfg.migrations_dir)
        .run(scratch_url)
        .await?;
    tracing::info!(
        database = DRILL_DATABASE,
        phase = "migrations",
        elapsed_ms = phase.elapsed().as_millis() as u64,
        "drill: migrations applied"
    );
    let migrations_done = phase.elapsed();

    let scratch = PgPool::connect(scratch_url).await?;
    watch.step("恢复：建 store 表");
    // 迁移只建得出迁移文件里有的表；各 store 首次启动时自己建的那批表也要先建，
    // 否则下一段的 COPY 会在第一张缺失的表上失败——那是镜像建不出自己的结构，
    // 不是包不可恢复。
    crate::schema_bundle::apply(&scratch)
        .await
        .map_err(|e| format!("drill: schema bundle failed: {e}"))?;
    tracing::info!(
        phase = "store-schema",
        elapsed_ms = (phase.elapsed() - migrations_done).as_millis() as u64,
        "drill: store schema applied"
    );
    let pg_dir = pkg_dir.join(PACKAGE_PG_DIR);
    if !pg_dir.exists() {
        return Err("包里没有 pg 段，这次演练无表可恢复".into());
    }
    watch.step("恢复：灌数据");
    let restore_started = std::time::Instant::now();
    let restored = restore_postgres(&scratch, &pg_dir).await?;
    tracing::info!(
        phase = "copy",
        elapsed_ms = restore_started.elapsed().as_millis() as u64,
        tables = restored.tables.len(),
        "drill: postgres segment copied"
    );
    // 装回来的列清单要跟着这一行一起留在账上：一份按旧导出写的包被装回时，
    // 生成列的值不是包里的、是目标此刻算出来的。表数与行数看不见这件事。
    drill.generated_columns_recomputed = restored.recomputed.clone();
    // 包里那些当前 schema 已经没有的表：它们的行没有装回来，因此也不进行数比对。
    // 名字留在这一行上——否则这份包读起来与一份各表齐全的包一模一样。
    drill.tables_without_a_home = restored.tables_without_a_home.clone();
    tracing::info!(
        tables = restored.tables.len(),
        recomputed = restored.recomputed.len(),
        gone = restored.tables_without_a_home.len(),
        "drill: postgres segment restored"
    );
    if !manifest.postgres.tables.is_empty() && restored.tables.is_empty() {
        return Err(format!(
            "包里 {} 张表在当前 schema 里一张都没有了（{}），这一份没有可恢复的数据",
            manifest.postgres.tables.len(),
            restored.tables_without_a_home.join("；")
        )
        .into());
    }

    // 逐表把「装回来几行」与清单声明比。比对的是**这个镜像的结构装得下的那批表**：
    // 被迁移删掉的表由上面的读数点名，它们的行数无从比，也不该被算成"没装上"。
    watch.step("逐表对数");
    let compare_started = std::time::Instant::now();
    let without_a_home: std::collections::HashSet<&str> = restored
        .tables_without_a_home
        .iter()
        .map(|t| t.as_str())
        .collect();
    let mut conn = scratch.acquire().await?;
    let expected_tables = manifest
        .postgres
        .tables
        .iter()
        .filter(|t| !without_a_home.contains(t.name.as_str()))
        .count() as i32;
    let mut matched_tables = 0i32;
    let mut rows_restored = 0i64;
    let mut rows_expected = 0i64;
    let mut disagreements = Vec::new();
    for table in &manifest.postgres.tables {
        if without_a_home.contains(table.name.as_str()) {
            continue;
        }
        validate_table_name(&table.name)?;
        // 大表的 count(*) 不是瞬时的，逐表记一拍，免得对数这一步被读成停住。
        cog_core::progress::beat(DATA_PROGRESS_TASK);
        let rows: i64 = sqlx::query_scalar(&cog_core::sql::relation_rows_sql(&table.name))
            .fetch_one(&mut *conn)
            .await?;
        rows_restored += rows;
        rows_expected += table.rows;
        if rows == table.rows {
            matched_tables += 1;
        } else {
            disagreements.push(format!(
                "`{}` 装回 {rows} 行，清单 {} 行",
                table.name, table.rows
            ));
        }
    }
    drop(conn);
    drill.tables_restored = Some(matched_tables);
    drill.tables_expected = Some(expected_tables);
    drill.rows_restored = Some(rows_restored);
    drill.rows_expected = Some(rows_expected);

    // 账表的逐格比对：只在**装回来之后就是终局**的行上比。包是在它自己那一行
    // 还开着的时候打出来的，那一行随后由运行自己收尾——拿它去比，比到的是
    // 「备份之后发生的事」，不是恢复对不对。
    // 终局的两个结局由枚举自己定：拼在 SQL 里的副本改了名不会报错，只会让这份
    // 逐格比对读到零行——零行比零行，比完是「一致」。
    let terminal_ids: Vec<String> = sqlx::query_scalar(
        "SELECT run_id FROM backup_runs WHERE outcome IN ($1, $2) ORDER BY run_id",
    )
    .bind(cog_core::BackupOutcome::Ok.as_str())
    .bind(cog_core::BackupOutcome::Failed.as_str())
    .fetch_all(&scratch)
    .await?;
    let restored_digest: String = sqlx::query_scalar(RUNS_DIGEST_SQL)
        .bind(&terminal_ids)
        .fetch_one(&scratch)
        .await?;
    let source_digest: String = sqlx::query_scalar(RUNS_DIGEST_SQL)
        .bind(&terminal_ids)
        .fetch_one(live)
        .await?;
    drill.source_runs_matched = Some(restored_digest == source_digest);
    if drill.source_runs_matched != Some(true) {
        return Err(format!(
            "backup_runs 的 {} 行终局记录与源库不一致：装回来是 {restored_digest}，源库是 \
             {source_digest}",
            terminal_ids.len()
        )
        .into());
    }

    if !disagreements.is_empty() {
        return Err(format!(
            "{}/{} 张表的行数与清单不符：{}",
            expected_tables - matched_tables,
            expected_tables,
            disagreements.join("；")
        )
        .into());
    }
    tracing::info!(
        phase = "compare",
        elapsed_ms = compare_started.elapsed().as_millis() as u64,
        "drill: rows compared"
    );
    Ok(())
}

/// 落库前把错误文本洗干净：口令整段换掉，再交给公共脱敏。
fn scrub_error(text: &str, database_url: &str) -> String {
    // 只做一件事：把**我们自己的**数据库口令从错误文本里拿掉。那不是信息，是我们
    // 的事故——错误文本里带出连接串口令，等于把凭证写进账。
    //
    // 除此之外原样保留：通用模式扫描（`redact_secrets`）会把看起来像密钥的普通内容
    // 一起换掉，长度截断会把「后面还有一句话」变成「没有那句话」。错误文本是现场，
    // 现场不许被改写。
    match url_password(database_url) {
        Some(secret) => text.replace(&secret, "[redacted]"),
        None => text.to_string(),
    }
}

/// `cogneva backup`：CronJob 与手动共用入口。
pub async fn run_backup_from_env() -> Result<(), Box<dyn std::error::Error>> {
    cog_core::progress::start_progress_file();
    let cfg = BackupConfig::from_env()?;
    let package = run_backup(&cfg).await?;
    println!("{}", package.display());
    Ok(())
}

/// `cogneva backup-drill`：演练 CronJob 的入口。
///
/// 演练的结果先落库再决定退出码：一行「证明不了」的记录比一个失败的 Job 更有
/// 用，但两者都要有——只落库不退出非零，集群面看不到这次失败；只退出非零不落库，
/// 读数面看不到为什么。
pub async fn run_drill_from_env() -> Result<(), Box<dyn std::error::Error>> {
    // 开工就把进度文件建出来：容器外的存活探针在第一步完成之前读到的只能是「还没
    // 开始」，而它没有别的办法把「还没开始」与「一直没开始」分开。
    cog_core::progress::start_progress_file();
    let cfg = DrillConfig::from_env()?;
    if cfg.fetch_object {
        let config = crate::config_loader::load();
        let backend = crate::object_store::backend(&config)?;
        let prefix = std::env::var(crate::pg_wal_archive::BACKUP_OBJECT_PREFIX_ENV)
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| crate::pg_wal_archive::BACKUP_OBJECT_PREFIX.to_string());
        backend.ensure_ready().await?;
        match crate::pg_wal_archive::fetch_latest_backup_package(&backend, &prefix, &cfg.backup_dir)
            .await?
        {
            Some(path) => {
                tracing::info!(package = %path.display(), "演练：已从对象存储拉取最新备份包")
            }
            None => tracing::warn!("演练：对象存储里还没有上传过的备份包索引"),
        }
    }
    let live = PgPool::connect(&cfg.database_url).await?;
    let store = PostgresBackupRunStore::new(live.clone());

    // 这一跑要开一到两份包，中间那块库是同一个固定名字。锁必须盖住**整个循环**，
    // 不是每一趟：两趟之间松手的那几秒足够另一场演练插进来，把下一趟的库 DROP 掉，
    // 然后这一跑记一条与包无关的失败。拿不到锁就整场跳过——另一场做的是同一件事，
    // 重复的那一场不算失败，job 也不该因此变红。
    let _held = match claim_drill_lock(&cfg.database_url).await {
        Ok(Some(conn)) => conn,
        Ok(None) => {
            println!("另一场演练正占着临时库（会话咨询锁没取到），这一场跳过");
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };

    // 先开最新那份，再开窗口里最久没被证明的那份。顺序是判定的一部分：任何一趟
    // 失败都立刻停，于是**最后一行的结论就是这一跑的结论**——若先跑旧包、后跑最新，
    // 旧包的失败会被随后一行的绿盖住，而读数读的正是最新那一行。
    let mut targets: Vec<Option<String>> = vec![cfg.package.clone()];
    if cfg.also_unproven {
        let packages = match packages_in(&cfg.backup_dir) {
            Ok(packages) => packages,
            Err(e) => {
                // 没有第二趟的候选就不开第二趟：这一趟仍然跑最新那份，但日志要说
                // 明第二趟是因为列不出来才没跑，而不是因为卷上没有别的包。
                tracing::warn!(
                    dir = %cfg.backup_dir.display(),
                    error = %e,
                    "演练：备份卷列不出来，这一趟不挑第二份包"
                );
                Vec::new()
            }
        };
        // 最新那份已经在第一趟里开过了，不参加第二趟的候选：否则「从没成功过」
        // 的排序会永远先把刚写出来的那份挑出来（它当然从没成功过），第二趟每次都
        // 空转，旧包一份也轮不到。
        let candidates = older_than_newest(&packages);
        match least_recently_proven(&live, candidates).await? {
            Some(name) => targets.push(Some(name)),
            // 两句话分开说：卷上一份包都没有，与卷上只有最新那一份、没有第二份可开，
            // 是两件不同的事。合成一句会让读日志的人去查卷，而卷是好的。
            None if packages.is_empty() => {
                tracing::warn!("卷上没有包，这一跑没有可开的")
            }
            None => tracing::warn!("卷上只有最新那一份，第二趟没有别的可开"),
        }
    }

    for target in targets {
        let run_cfg = DrillConfig {
            package: target,
            also_unproven: false,
            ..cfg.clone()
        };
        let drill = run_drill(&run_cfg, &live).await;
        store.record_drill(&drill).await?;
        let rto_seconds = (drill.finished_at - drill.started_at).num_seconds();
        let rpo_seconds = drill
            .package_written_at
            .map(|written| (drill.finished_at - written).num_seconds());
        tracing::info!(
            drill_id = %drill.drill_id,
            outcome = if drill.ok() { "ok" } else { "failed" },
            rto_seconds,
            rpo_seconds,
            package = drill.package.as_deref().unwrap_or("-"),
            "backup drill RTO/RPO readings"
        );
        println!(
            "{} {} {}",
            drill.drill_id,
            if drill.ok() { "ok" } else { "failed" },
            drill.package.as_deref().unwrap_or("-")
        );
        if let Some(error) = &drill.error {
            return Err(format!("演练没有证明这个包可恢复：{error}").into());
        }
        if !drill.ok() {
            return Err("演练的测量没有全部对上，这一行没有留下错误文本".into());
        }
    }
    Ok(())
}

/// `cogneva restore <pkg>`：换机/重装的一次性恢复 Job 入口。
/// Prepare a physical PostgreSQL restore from the package's base backup plus
/// archived WAL: extract `base.tar.gz` into the target data directory, copy the
/// archived segments into `pg_wal/`, and write `recovery.signal` with optional
/// recovery target settings. PostgreSQL replays the WAL and promotes on start.
pub async fn run_restore_pg_physical(
    pkg: &Path,
    target: &Path,
    target_time: Option<&str>,
    overwrite: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(time) = target_time {
        if time.is_empty() || time.contains('\'') || time.contains('\n') || time.contains('\r') {
            return Err("target-time must be a single value without quotes or newlines".into());
        }
    }
    let mut guard: Option<TempTree> = None;
    let pkg_dir = if pkg.is_dir() {
        pkg.to_path_buf()
    } else {
        let root =
            std::env::temp_dir().join(format!("cogneva-pg-physical-{}", uuid::Uuid::new_v4()));
        guard = Some(TempTree(root.clone()));
        untar_package(pkg, &root)?
    };
    let _keep_guard = &guard;
    let manifest_path = pkg_dir.join(MANIFEST_FILE);
    let manifest: BackupManifest = serde_json::from_str(&std::fs::read_to_string(&manifest_path)?)?;
    verify_package_against_manifest(&pkg_dir, &manifest)?;
    let base = manifest
        .postgres_basebackup
        .as_ref()
        .ok_or("package carries no physical postgres_basebackup section")?;
    let wal = manifest
        .postgres_wal
        .as_ref()
        .filter(|w| w.files > 0)
        .ok_or("package carries no postgres_wal segments for physical recovery")?;
    if target.exists() && target.read_dir()?.next().is_some() {
        if !overwrite {
            return Err(format!(
                "physical restore target {} is not empty; pass --overwrite to replace it",
                target.display()
            )
            .into());
        }
        // Clearing the old data directory before extraction avoids leaving
        // stale relations or WAL files from the previous cluster behind.
        for entry in std::fs::read_dir(target)? {
            let path = entry?.path();
            if path.is_dir() && !path.is_symlink() {
                std::fs::remove_dir_all(&path)?;
            } else {
                std::fs::remove_file(&path)?;
            }
        }
    }
    std::fs::create_dir_all(target)?;
    let tar_path = pkg_dir
        .join(PG_BASEBACKUP_DIR)
        .join(crate::pg_wal_archive::PG_BASEBACKUP_TAR);
    let status = std::process::Command::new("tar")
        .arg("-xzf")
        .arg(&tar_path)
        .arg("-C")
        .arg(target)
        .status()?;
    if !status.success() {
        return Err(format!("tar failed extracting {}: {}", tar_path.display(), status).into());
    }
    let wal_dir = pkg_dir.join(PG_WAL_DIR);
    let target_wal = target.join("pg_wal");
    std::fs::create_dir_all(&target_wal)?;
    let mut copied = 0u64;
    for entry in std::fs::read_dir(&wal_dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !crate::pg_wal_archive::valid_wal_file_name(&name) || !entry.file_type()?.is_file() {
            continue;
        }
        std::fs::copy(entry.path(), target_wal.join(&name))?;
        copied += 1;
    }
    if copied != wal.files {
        return Err(format!(
            "copied {copied} WAL file(s) into {}, manifest declared {}",
            target_wal.display(),
            wal.files
        )
        .into());
    }
    std::fs::write(target.join("recovery.signal"), b"")?;
    let mut auto_conf = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(target.join("postgresql.auto.conf"))?;
    use std::io::Write;
    writeln!(auto_conf, "recovery_target_action = 'promote'")?;
    if let Some(time) = target_time {
        writeln!(auto_conf, "recovery_target_time = '{time}'")?;
    }
    tracing::info!(
        target = %target.display(),
        base_bytes = base.bytes,
        wal_files = copied,
        target_time = target_time.unwrap_or("end-of-wal"),
        "physical PostgreSQL restore prepared; start PostgreSQL to replay WAL"
    );
    Ok(())
}

pub async fn run_restore_pg_physical_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let overwrite = args.iter().any(|a| a == "--overwrite");
    let mut positional = Vec::new();
    let mut target_time: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--overwrite" {
            i += 1;
        } else if args[i] == "--target-time" {
            target_time = args.get(i + 1).cloned();
            if target_time.is_none() {
                return Err("--target-time needs a value".into());
            }
            i += 2;
        } else {
            positional.push(args[i].clone());
            i += 1;
        }
    }
    if positional.len() != 2 {
        return Err(
            "usage: cogneva restore-pg-physical <package.tar.zst|dir> <target-pgdata> [--target-time <rfc3339>] [--overwrite]"
                .into(),
        );
    }
    run_restore_pg_physical(
        Path::new(&positional[0]),
        Path::new(&positional[1]),
        target_time.as_deref(),
        overwrite,
    )
    .await
}

pub async fn run_restore_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let mut overwrite = false;
    let mut allow_lossy = env_bool("COGNEVA_RESTORE_ALLOW_LOSSY", false)?;
    let mut pkg = None;
    for arg in std::env::args().skip(2) {
        match arg.as_str() {
            "--overwrite" => overwrite = true,
            "--allow-lossy" => allow_lossy = true,
            other if pkg.is_none() && !other.starts_with('-') => pkg = Some(other.to_string()),
            other => {
                return Err(format!(
                    "unexpected restore argument {other:?}; usage: cogneva restore <package.tar.zst|dir> [--overwrite] [--allow-lossy]"
                )
                .into());
            }
        }
    }
    let pkg =
        pkg.ok_or("usage: cogneva restore <package.tar.zst|dir> [--overwrite] [--allow-lossy]")?;
    run_restore_with_options(Path::new(&pkg), overwrite, allow_lossy).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_capacity_rejects_an_overflowing_block_count() {
        assert_eq!(volume_capacity_from_blocks(4, 1024), Some(4096));
        assert_eq!(volume_capacity_from_blocks(u64::MAX, 2), None);
    }

    #[test]
    fn retention_keeps_at_least_the_newest_package_even_when_called_with_zero() {
        let dir = tempfile::tempdir().unwrap();
        for stamp in ["2026-10-18_01", "2026-10-18_02"] {
            std::fs::write(
                dir.path().join(format!("cogneva-backup-{stamp}.tar.zst")),
                b"x",
            )
            .unwrap();
        }
        let deleted = enforce_retention(dir.path(), 0);
        assert_eq!(deleted.len(), 1);
        assert!(dir
            .path()
            .join("cogneva-backup-2026-10-18_02.tar.zst")
            .is_file());
    }

    #[test]
    fn retention_never_keeps_zero_packages_even_with_a_zero_seed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(effective_keep_count(dir.path(), 0, 0), 1);
    }

    #[test]
    fn invalid_boolean_environment_overrides_are_errors_not_false() {
        assert!(!parse_env_bool("K", None, false).unwrap());
        assert!(parse_env_bool("K", Some(" TRUE "), false).unwrap());
        assert!(!parse_env_bool("K", Some("0"), false).unwrap());
        assert!(parse_env_bool("K", Some("tru"), false).is_err());
    }

    #[test]
    fn invalid_numeric_environment_overrides_are_errors_not_silent_defaults() {
        assert_eq!(parsed_env_or("K", None, 7u64).unwrap(), 7);
        assert_eq!(parsed_env_or("K", Some("   "), 7u64).unwrap(), 7);
        assert_eq!(parsed_env_or("K", Some(" 12 "), 7u64).unwrap(), 12);
        assert!(parsed_env_or("K", Some("not-a-number"), 7u64).is_err());
        assert!(parsed_env_or("K", Some("-1"), 7u64).is_err());
    }

    #[test]
    fn optional_environment_paths_are_trimmed_and_blank_counts_as_absent() {
        assert_eq!(trimmed_env_path(None), None);
        assert_eq!(trimmed_env_path(Some("   ")), None);
        assert_eq!(
            trimmed_env_path(Some("  /var/backups/offsite  ")),
            Some(PathBuf::from("/var/backups/offsite"))
        );
    }
    use chrono::TimeZone;

    /// 账本里那一格只留地址，不留身份：口令写成 `@` 也不会漏出来，查询串不进格。
    ///
    /// 这一条是给「备份账本随包被复制到卷外与异地」这件事守的门——一个把口令抄进
    /// 账本的实现，在这里就能被抓到，而不是等到某天有人读异地那份账本。
    #[test]
    fn the_restore_endpoint_carries_no_credentials() {
        assert_eq!(
            endpoint_of("postgres://cog_user:p%40ss@postgres:5432/cogneva?sslmode=disable"),
            "postgres:5432/cogneva"
        );
        assert_eq!(
            endpoint_of("postgres://cog_user:s3cr@t@postgres:5432/cogneva"),
            "postgres:5432/cogneva"
        );
        // 没有 scheme、没有库名：只剩地址的那一段原样交出去，不编一个库名。
        assert_eq!(endpoint_of("postgres:5432"), "postgres:5432");
    }

    /// 跨段偏差的界跟着这一趟运行自己的期限走：换期限它跟着换，没有第二个旋钮。
    ///
    /// 现场（2026-11-27）：一份合法的包各段相隔 2201 秒，被写死的 300 秒拒收。段间隔
    /// 的长短是这一趟跑了多久的函数，所以界要挂在「这一趟允许跑多久」上，而不是一个人
    /// 在小机器前面拍的数。
    #[test]
    fn the_segment_skew_bound_follows_the_run_deadline() {
        assert_eq!(segment_skew_bound(3600), 3600);
        assert_eq!(segment_skew_bound(1800), 1800);
        // 没有声明期限：界也是 0，恢复端据此拒收，而不是拿一个编出来的数替它下判。
        assert_eq!(segment_skew_bound(0), 0);
        assert_eq!(segment_skew_bound(-5), 0);
    }

    /// 没有超级用户位时外键检查是开着的，装载顺序就是唯一能让它通过的东西。
    /// 父表排在子表之后，这一趟会在第一张子表上撞外键——而这正是过去只能用
    /// 超级用户跑恢复的那条理由。
    #[test]
    fn a_restricted_role_loads_parents_before_children() {
        let tables = vec!["members".to_string(), "users".to_string()];
        let edges = vec![("members".to_string(), "users".to_string())];
        assert_eq!(
            load_order(&tables, &edges).unwrap(),
            vec!["users".to_string(), "members".to_string()]
        );
    }

    /// 表名进 `TRUNCATE` 时按标识符引用：名字里的引号翻倍，点号不做分段。
    ///
    /// 包里的表名来自数据库自己的目录，所以「带引号的名字」不是假想的输入。旧写法
    /// `format!("\"{}\"", name)` 在普通名字上与现在逐字相同，只在这一个名字上拼出一句
    /// 语法错的 SQL——而它出现在恢复路径上，那正是「这个包一定要装回去」的时刻。
    #[test]
    fn a_table_name_is_quoted_with_its_own_quotes_doubled() {
        assert_eq!(
            truncate_statement(&["users".to_string(), "weird\"name".to_string()]),
            "TRUNCATE \"users\", \"weird\"\"name\" RESTART IDENTITY CASCADE"
        );
        // 点号在表名里是普通字符：分段会把它拼成两张表，而库里只有一张。
        assert_eq!(
            truncate_statement(&["a.b".to_string()]),
            "TRUNCATE \"a.b\" RESTART IDENTITY CASCADE"
        );
    }

    fn backend(pid: i32, user: &str, signalable: bool, background: bool) -> ScratchBackend {
        ScratchBackend {
            pid,
            user: user.to_string(),
            state: "idle".to_string(),
            signalable,
            background,
        }
    }

    /// 收尾时还挂着谁，决定了「等」还是「报」。
    ///
    /// 库自己的后台进程（没有换过角色的自动清理、并行 worker）会自己走完，等它
    /// 比报一句 `permission denied` 更接近事实；别的角色的会话既掐不动也不会自己
    /// 走，等它只是把同一句错误推迟一分钟。把这两类混成一类，收尾要么永远删不掉
    /// 一个正常库，要么对一个删不掉的库空转一分钟。
    #[test]
    fn a_background_process_is_waited_for_but_a_foreign_session_is_not() {
        let background = backend(1, "(后台进程)", false, true);
        let foreign = backend(2, "other_superuser", false, false);
        let mine = backend(3, "cog_backup", true, false);

        assert!(can_still_drain(std::slice::from_ref(&background)));
        assert!(can_still_drain(&[mine, background.clone()]));
        assert!(
            !can_still_drain(std::slice::from_ref(&foreign)),
            "别人角色挂着时，等一分钟也等不走它"
        );
        assert!(
            !can_still_drain(&[]),
            "没有连接还删不掉，就不是等能解决的问题"
        );

        let waited = leftovers_text(std::slice::from_ref(&background), Duration::from_secs(55));
        assert!(
            waited.contains("后台进程") && waited.contains("55"),
            "等过就要说等过多久，否则读的人以为一次都没试：{waited}"
        );
        let foreign_text = leftovers_text(&[foreign], Duration::ZERO);
        assert!(
            foreign_text.contains("other_superuser") && foreign_text.contains("不由当前角色控制"),
            "别的角色的连接要按名字点出来，并给出结论：{foreign_text}"
        );
    }

    /// 同层按名字排：同一个包装两次走同一条路，失败的位置才不会随运行漂。
    #[test]
    fn tables_waiting_on_the_same_parent_are_ordered_by_name() {
        let tables = vec!["zeta".to_string(), "alpha".to_string(), "users".to_string()];
        let edges = vec![
            ("zeta".to_string(), "users".to_string()),
            ("alpha".to_string(), "users".to_string()),
        ];
        assert_eq!(
            load_order(&tables, &edges).unwrap(),
            vec!["users".to_string(), "alpha".to_string(), "zeta".to_string()]
        );
    }

    /// 边的一头不在包里时不算数：父表不在包里不等于装不进去，它只是不参与排序。
    #[test]
    fn an_edge_to_a_table_outside_the_package_does_not_block_the_load() {
        let tables = vec!["members".to_string()];
        let edges = vec![("members".to_string(), "users".to_string())];
        assert_eq!(
            load_order(&tables, &edges).unwrap(),
            vec!["members".to_string()]
        );
    }

    /// 环上任何一种顺序都会被外键挡住，所以要说得出是哪几张表——只说「装失败」
    /// 会让读的人以为包坏了。
    #[test]
    fn a_foreign_key_cycle_names_the_tables_it_cannot_order() {
        let tables = vec!["a".to_string(), "b".to_string(), "free".to_string()];
        let edges = vec![
            ("a".to_string(), "b".to_string()),
            ("b".to_string(), "a".to_string()),
        ];
        let cycle = load_order(&tables, &edges).unwrap_err();
        assert_eq!(cycle, vec!["a".to_string(), "b".to_string()]);
        // 环外的表照样排得出来，只是到它为止的部分不构成可以提交的顺序。
        assert!(cycle.iter().all(|table| table != "free"));
    }

    #[test]
    fn package_names_sort_by_time() {
        let a = package_name(Utc.with_ymd_and_hms(2026, 9, 14, 1, 0, 0).unwrap());
        let b = package_name(Utc.with_ymd_and_hms(2026, 9, 14, 2, 0, 0).unwrap());
        assert!(a < b, "时间戳命名必须字典序可排：{a} vs {b}");
        assert!(a.starts_with(PACKAGE_PREFIX) && a.ends_with(PACKAGE_SUFFIX));
    }

    #[test]
    fn the_offsite_observation_distinguishes_no_file_from_no_value() {
        let dir = tempfile::tempdir().unwrap();

        // 没有文件 = 没人观察过。账本留空列，规则读作「没量过」。
        assert!(read_offsite_observation(dir.path()).is_none());

        // 文件在、里面是两个 null = 观察过了，仓库里还没有快照/钥匙。
        // 这与「没量过」是两种事实，读法也不同，所以解析要成功而不是退回 None。
        std::fs::write(
            dir.path().join("observation.json"),
            r#"{"observed_at":"2026-10-19T02:30:00Z","newest_snapshot_at":null,"key_created_at":null}"#,
        )
        .unwrap();
        let observed = read_offsite_observation(dir.path()).expect("文件在就要解析出来");
        assert!(observed.newest_snapshot_at.is_none());
        assert!(observed.key_created_at.is_none());
        // 「观察过了，里面没有」与「没人观察」靠这一列分开：后者是 None。
        assert_eq!(
            observed.observed_at.unwrap().timestamp(),
            Utc.with_ymd_and_hms(2026, 10, 19, 2, 30, 0)
                .unwrap()
                .timestamp()
        );

        // 有值：带纳秒与偏移的 RFC3339 也要认，脚本归一失败时会原样写出来。
        std::fs::write(
            dir.path().join("observation.json"),
            r#"{"newest_snapshot_at":"2026-10-19T10:30:00.123456789+08:00","key_created_at":"2026-01-02T03:04:05Z"}"#,
        )
        .unwrap();
        let observed = read_offsite_observation(dir.path()).expect("文件在就要解析出来");
        // 旧文件没有 observed_at：文件在现场就说明有人看过，按 mtime 补上，
        // 否则「观察过」会被读成「没人观察」。
        assert!(observed.observed_at.is_some());
        // 比到秒：解析保留纳秒（restic 写的就是纳秒），而这里要钉的是时区
        // 归一（+08:00 → UTC）与字段落位，不是小数位的精度。
        assert_eq!(
            observed.newest_snapshot_at.unwrap().timestamp(),
            Utc.with_ymd_and_hms(2026, 10, 19, 2, 30, 0)
                .unwrap()
                .timestamp()
        );
        assert_eq!(
            observed.key_created_at.unwrap(),
            Utc.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap()
        );

        // 读不懂也算没量过，但现场要留日志——不在这里断言日志，只钉住返回值形状。
        std::fs::write(dir.path().join("observation.json"), "{not json").unwrap();
        assert!(read_offsite_observation(dir.path()).is_none());
    }

    #[test]
    fn a_drill_without_a_name_opens_the_newest_package() {
        let packages: Vec<PathBuf> = ["2026-10-18", "2026-10-19"]
            .iter()
            .map(|day| {
                PathBuf::from(format!(
                    "/backups/{PACKAGE_PREFIX}{day}-010101{PACKAGE_SUFFIX}"
                ))
            })
            .collect();
        let chosen = choose_package(&packages, None).unwrap();
        assert_eq!(
            chosen, packages[1],
            "不点名时开最新那份，行为与加这个参数之前一致"
        );
    }

    #[test]
    fn a_package_written_by_another_uid_is_a_failure_and_so_is_reading_it_as_root() {
        // 同一个专用 uid：放行。
        assert!(owner_violation(1001, 1001, "/backups/p.tar.zst").is_none());
        // 包是 root 写的、读它的是 1001：下一场演练能读就沉默，读不了就报成「包坏了」，
        // 两种都指不到真正该修的地方。
        let wrong_owner = owner_violation(0, 1001, "/backups/p.tar.zst").unwrap();
        assert!(wrong_owner.contains("uid 0"), "{wrong_owner}");
        assert!(wrong_owner.contains("uid 1001"), "{wrong_owner}");
        // 两边都是 root：属主对得上，但「只有属主可读」这时等于谁都能读。
        let all_root = owner_violation(0, 0, "/backups/p.tar.zst").unwrap();
        assert!(all_root.contains("不是隔离"), "{all_root}");
        // 读的人是 root、包属于 1001：同样不是隔离，也不能借「属主不一致」蒙过去。
        assert!(owner_violation(1001, 0, "/backups/p.tar.zst").is_some());
    }

    #[test]
    fn the_package_in_hand_has_to_be_the_one_its_name_names() {
        let started = Utc.with_ymd_and_hms(2026, 10, 20, 3, 17, 0).unwrap();
        let finished = Utc.with_ymd_and_hms(2026, 10, 20, 3, 25, 0).unwrap();
        let name = package_name(started);
        // 正常：包内时刻落在那一跑里。
        let inside = Utc.with_ymd_and_hms(2026, 10, 20, 3, 24, 0).unwrap();
        assert!(run_window_violation(&name, inside, started, finished).is_none());
        // 旧包的字节被复制成新名字：名字、大小、mtime 都对，内容里的钟停在几个月前。
        let from_an_old_run = Utc.with_ymd_and_hms(2026, 7, 1, 3, 20, 0).unwrap();
        let renamed = run_window_violation(&name, from_an_old_run, started, finished).unwrap();
        assert!(renamed.contains("名字与内容是两跑的东西"), "{renamed}");
        // 时钟粒度不算跑偏：起止边缘各一分钟以内仍然放行。
        let edge = finished + chrono::Duration::seconds(30);
        assert!(run_window_violation(&name, edge, started, finished).is_none());
    }

    #[test]
    fn the_default_pass_has_to_open_the_newest_package() {
        let packages: Vec<PathBuf> = ["2026-10-18", "2026-10-19"]
            .iter()
            .map(|day| {
                PathBuf::from(format!(
                    "/backups/{PACKAGE_PREFIX}{day}-010101{PACKAGE_SUFFIX}"
                ))
            })
            .collect();
        assert!(default_pass_must_open_the_newest(&packages[1], &packages, false).is_none());
        // 默认那一趟打开了老包：这一跑仍然可能 ok，但它证明的不是今晚那份。
        let drifted = default_pass_must_open_the_newest(&packages[0], &packages, false).unwrap();
        assert!(drifted.contains("选择规则"), "{drifted}");
        // 点名开老包是设计好的用法（第二趟），不判。
        assert!(default_pass_must_open_the_newest(&packages[0], &packages, true).is_none());
        // 卷上一份都没有时由 choose_package 报，这里不重复判。
        assert!(default_pass_must_open_the_newest(&packages[0], &[], false).is_none());
    }

    #[test]
    fn a_drill_that_cannot_match_the_key_to_the_package_refuses_to_judge() {
        // 「加密开了」最容易被误报成已生效的形状：部署里配了口令，而盘上最新那份
        // 仍是明文。写端只留一条 warn，这一跑如果照旧判绿，就没人会知道。
        assert!(encryption_effect_mismatch(true, false).is_some());
        // 反方向同样是「装不回去」：包是密文，而这台机器没有口令。
        assert!(encryption_effect_mismatch(false, true).is_some());
        // 两种对得上：都配了，或都没有——后一种是打开加密之前的老安装。
        assert!(encryption_effect_mismatch(true, true).is_none());
        assert!(encryption_effect_mismatch(false, false).is_none());

        // 只有纯函数被调用不算数：调用点读的是**盘上那份文件的头**。这里用真的
        // 文件走一遍，两个方向都问一次。
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("plain.tar.zst");
        std::fs::write(&plain, b"not an encrypted package").unwrap();
        let reason = newest_package_key_mismatch(&plain, true)
            .unwrap()
            .expect("口令在、包是明文，演练必须拒绝判绿");
        assert!(reason.contains("明文"), "reason={reason}");
        assert!(newest_package_key_mismatch(&plain, false)
            .unwrap()
            .is_none());

        let sealed = dir.path().join("sealed.tar.zst");
        let mut bytes = crate::backup_crypto::MAGIC.to_vec();
        bytes.extend_from_slice(&[0u8; 16]);
        std::fs::write(&sealed, &bytes).unwrap();
        assert!(newest_package_key_mismatch(&sealed, true)
            .unwrap()
            .is_none());
        let reason = newest_package_key_mismatch(&sealed, false)
            .unwrap()
            .expect("包是密文、这一跑没口令，演练必须拒绝判绿");
        assert!(reason.contains("密文"), "reason={reason}");
    }

    /// 一份包在写下之后被改过字节，就不是那一晚的备份了。
    ///
    /// 这一格专门挑**等长**的替换：字节数看不见它，账上那一列也不动，只有摘要能把它
    /// 说出来。真正的现场是坏块、复制被截断后补零、同名文件覆盖——三者都以「包能解开」
    /// 的样子出现，直到恢复出来才发现数据不对。
    /// 账上那一格要说得出包里装着什么，而不只是「有这么一个包」。
    ///
    /// 这一格存在的理由是它替换掉的那种读数：字节数对「整套权威面」和「一个 Secret」
    /// 给出同样的量级判断，而两者收尾都是 ok。所以断言不看有没有字段，而是逐段读回来，
    /// 并且要求「一段都没有」写成空数组而不是缺席——缺席按约定是「旧包没声明」。
    #[test]
    fn the_run_records_what_its_package_covered() {
        let mut manifest: BackupManifest = serde_json::from_str(
            r#"{
                "version": "1",
                "revision": "abc123",
                "instance_fingerprint": "fp",
                "namespace": "cogneva",
                "created_at": "2026-10-24T03:17:00Z",
                "secrets_keys": ["pg-password", "jwt-secret"]
            }"#,
        )
        .expect("最小清单能读出来");
        manifest.postgres.tables = vec![
            TableReport {
                name: "public.backup_runs".into(),
                rows: 42,
            },
            TableReport {
                name: "public.empty_table".into(),
                rows: 0,
            },
        ];
        manifest.postgres.sequences = 3;
        manifest.qdrant = vec![
            CollectionReport {
                name: "code".into(),
                snapshot: "code.snapshot".into(),
                points: Some(1024),
            },
            // 数不出来的集合也在单子上，读作 `null`：与「空的」（0）分开。
            CollectionReport {
                name: "drafts".into(),
                snapshot: "drafts.snapshot".into(),
                points: None,
            },
        ];
        manifest.objects = ObjectsReport {
            files: 7,
            bytes: 2048,
        };
        manifest.artifacts = vec![ArtifactRootReport {
            root: "app".into(),
            data_dir: "/data".into(),
            policies_present: true,
            policy_stores: vec![PolicyStoreReport {
                name: "meta_learning".into(),
                ..Default::default()
            }],
            decision_stats: None,
            workspace: None,
            workspace_checked: true,
        }];

        let value: serde_json::Value =
            serde_json::from_str(&package_coverage(&manifest)).expect("覆盖清单是 JSON");
        assert_eq!(
            value["secrets"],
            serde_json::json!(["pg-password", "jwt-secret"])
        );
        // 反例之一：行数为 0 的表必须还在单子上。「有这张表、它是空的」和「没这张表」
        // 是两件不同的事，把零当成没有就会让一次漏备读成一次正常。
        assert_eq!(
            value["postgres"]["tables"],
            serde_json::json!([["public.backup_runs", 42], ["public.empty_table", 0]])
        );
        assert_eq!(value["postgres"]["sequences"], 3);
        assert_eq!(
            value["qdrant"],
            serde_json::json!([["code", 1024], ["drafts", null]])
        );
        assert_eq!(
            value["objects"],
            serde_json::json!({"files": 7, "bytes": 2048})
        );
        assert_eq!(
            value["artifacts"],
            serde_json::json!([["app", ["meta_learning"]]])
        );

        // 另一头：一段都没有时写成空数组。读的人据此能说「这一段今天空着」，
        // 而不是「这一段没写」。
        let bare: BackupManifest = serde_json::from_str(
            r#"{
                "version": "1",
                "revision": "abc123",
                "instance_fingerprint": "fp",
                "namespace": "cogneva",
                "created_at": "2026-10-24T03:17:00Z"
            }"#,
        )
        .expect("最小清单能读出来");
        let value: serde_json::Value = serde_json::from_str(&package_coverage(&bare)).unwrap();
        assert_eq!(value["qdrant"], serde_json::json!([]));
        assert_eq!(value["artifacts"], serde_json::json!([]));
        assert_eq!(value["postgres"]["tables"], serde_json::json!([]));
    }

    #[test]
    fn a_package_whose_bytes_changed_since_it_was_written_is_not_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir
            .path()
            .join(format!("{PACKAGE_PREFIX}20261024T031700Z{PACKAGE_SUFFIX}"));
        std::fs::write(&pkg, b"first night's bytes").unwrap();
        let recorded = package_digest(&pkg).unwrap();
        assert!(
            recorded.starts_with("sha256:"),
            "算法名要跟着值走，否则换算法那天账上两种值会互相比较：{recorded}"
        );
        let again = package_digest(&pkg).unwrap();
        assert_eq!(recorded, again, "同一份字节两次算出来的摘要必须一样");
        assert!(checksum_violation("pkg", Some(&recorded), &again).is_none());

        assert_eq!(
            b"first night's bytes".len(),
            b"FIRST night's bytes".len(),
            "夹具得等长，否则这一格验的还是字节数，不是摘要"
        );
        std::fs::write(&pkg, b"FIRST night's bytes").unwrap();
        let changed = package_digest(&pkg).unwrap();
        let reason =
            checksum_violation("pkg", Some(&recorded), &changed).expect("等长的不同字节必须判红");
        assert!(
            reason.contains(&recorded) && reason.contains(&changed),
            "判词要把账上和盘上两个值都写出来，读的人才知道差在哪：{reason}"
        );

        // 这一跑压根没记摘要：没有可比的，也就什么也没证明。它不许被读成「对上了」。
        assert!(checksum_violation("pkg", None, &changed).is_none());
    }

    #[test]
    fn naming_a_package_opens_that_package() {
        // 这一条就是这次改动本身：保留窗口里的旧包必须能被人点名打开，否则
        // 「旧包也恢复得回去」永远只是一句没被验证过的话。
        let packages: Vec<PathBuf> = ["2026-10-18", "2026-10-19"]
            .iter()
            .map(|day| {
                PathBuf::from(format!(
                    "/backups/{PACKAGE_PREFIX}{day}-010101{PACKAGE_SUFFIX}"
                ))
            })
            .collect();
        let oldest = packages[0]
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let chosen = choose_package(&packages, Some(&oldest)).unwrap();
        assert_eq!(chosen, packages[0], "点名旧包就得开旧包，不能悄悄退回最新");

        // 带不带后缀都认：卷上的名字是给人抄的，抄到哪一段都该能用。
        let bare = oldest.strip_suffix(PACKAGE_SUFFIX).unwrap();
        let chosen = choose_package(&packages, Some(bare)).unwrap();
        assert_eq!(chosen, packages[0]);
    }

    #[test]
    fn naming_a_package_that_is_not_there_names_the_ones_that_are() {
        // 静默退回最新是最坏的一种：那一趟会绿，而它证明的是另一份包。
        let packages: Vec<PathBuf> = ["2026-10-18", "2026-10-19"]
            .iter()
            .map(|day| {
                PathBuf::from(format!(
                    "/backups/{PACKAGE_PREFIX}{day}-010101{PACKAGE_SUFFIX}"
                ))
            })
            .collect();
        let err = choose_package(&packages, Some("2026-01-01-010101"))
            .unwrap_err()
            .to_string();
        assert!(!err.is_empty());
        assert!(
            err.contains("2026-10-18-010101") && err.contains("2026-10-19-010101"),
            "报错要把可选的名字列出来，否则读的人只知道点什么不对：{err}"
        );

        // 卷上一份都没有时，不点名也不能凭空虚开一份。
        assert!(choose_package(&[], None).is_err());
    }

    #[test]
    fn the_second_pick_is_the_package_least_recently_proven() {
        let names: Vec<String> = ["p1", "p2", "p3"].iter().map(|s| s.to_string()).collect();
        let at = |day: u32| Utc.with_ymd_and_hms(2026, 10, day, 0, 0, 0).unwrap();

        // 一份都没成功过：选最老的（名字即时间，p1 在前）。
        assert_eq!(
            pick_least_recently_proven(&names, &BTreeMap::new()),
            Some("p1".to_string())
        );

        // p3 从没成功过，另外两份都有历史：从没成功过的优先。
        let mut proven = BTreeMap::new();
        proven.insert("p1".to_string(), at(19));
        proven.insert("p2".to_string(), at(12));
        assert_eq!(
            pick_least_recently_proven(&names, &proven),
            Some("p3".to_string()),
            "从没被证明过的一份要排在「很久以前证明过」的前面"
        );

        // 三份都有历史：取上次成功最早的那份，于是窗口里的每一份轮流被打开。
        proven.insert("p3".to_string(), at(18));
        assert_eq!(
            pick_least_recently_proven(&names, &proven),
            Some("p2".to_string())
        );

        assert_eq!(pick_least_recently_proven(&[], &proven), None);

        // 第二趟的候选永远不含最新那份：它就是第一趟要开的那一份，留在候选里
        // 会让「从没成功过」的排序每晚都先挑中它，旧包永远轮不到。
        let paths: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
        assert_eq!(older_than_newest(&paths), &paths[..2]);
        assert!(older_than_newest(&paths[..1]).is_empty());
        assert!(older_than_newest(&[]).is_empty());
    }

    #[test]
    fn the_offsite_column_compares_name_and_size() {
        // 这一列问的是「卷外那份是不是卷上最新那份」。点名开旧包时若拿被打开的那份
        // 去比，一条本来绿的规则会被判红——比较的对象是卷上最新，不是这一趟开的那份。
        let root = std::env::temp_dir().join(format!("cogneva-offsite-{}", uuid::Uuid::new_v4()));
        let vol = root.join("vol");
        let off = root.join("off");
        std::fs::create_dir_all(&vol).unwrap();
        std::fs::create_dir_all(&off).unwrap();
        let name = "cogneva-backup-20261019T031700Z.tar.zst";
        std::fs::write(vol.join(name), vec![0u8; 10]).unwrap();
        std::fs::write(off.join(name), vec![0u8; 10]).unwrap();
        assert!(same_file(&vol.join(name), &off.join(name)));

        // 同名而大小不同 = 复制写到一半。
        std::fs::write(off.join(name), vec![0u8; 4]).unwrap();
        assert!(!same_file(&vol.join(name), &off.join(name)));

        // 名字不同 = 它停在了更早的那一晚。
        let older = "cogneva-backup-20261018T031700Z.tar.zst";
        std::fs::write(vol.join(older), vec![0u8; 10]).unwrap();
        std::fs::write(off.join(older), vec![0u8; 10]).unwrap();
        assert!(!same_file(&vol.join(older), &off.join(name)));

        // 两份都读不到时不能因为「都没量到」就判成同一份。
        assert!(!same_file(
            &vol.join("cogneva-backup-missing.tar.zst"),
            &off.join("cogneva-backup-missing.tar.zst")
        ));

        cog_core::ignore_lost!(std::fs::remove_dir_all(&root));
    }

    #[test]
    fn the_window_counts_the_packages_the_second_copy_never_had() {
        // 卷外那份是今晚的，不等于窗口里每一份都有第二份：复制是后来才打开的，
        // 更早的几份从没被复制过。「是不是最新」对这一列是无害的绿。
        let root = std::env::temp_dir().join(format!("cogneva-window-{}", uuid::Uuid::new_v4()));
        let vol = root.join("vol");
        let off = root.join("off");
        std::fs::create_dir_all(&vol).unwrap();
        std::fs::create_dir_all(&off).unwrap();
        let newest = "cogneva-backup-20261019T031700Z.tar.zst";
        let middle = "cogneva-backup-20261018T031700Z.tar.zst";
        let oldest = "cogneva-backup-20261017T031700Z.tar.zst";
        for name in [newest, middle, oldest] {
            std::fs::write(vol.join(name), vec![0u8; 10]).unwrap();
        }
        std::fs::write(off.join(newest), vec![0u8; 10]).unwrap();

        let count = |vol: &std::path::Path, off: &std::path::Path| {
            missing_from_window(&packages_in(vol).unwrap(), &packages_in(off).unwrap())
        };
        assert_eq!(count(&vol, &off), 2);

        // 补上中间那份，只差最老那份。
        std::fs::write(off.join(middle), vec![0u8; 10]).unwrap();
        assert_eq!(count(&vol, &off), 1);

        // 窗口全覆盖是零，不是缺席。
        std::fs::write(off.join(oldest), vec![0u8; 10]).unwrap();
        assert_eq!(count(&vol, &off), 0);

        // 卷外比卷上多不是欠账：多出来的那份不在这窗口里。
        std::fs::write(off.join("cogneva-backup-20261016T031700Z.tar.zst"), b"x").unwrap();
        assert_eq!(count(&vol, &off), 0);

        cog_core::ignore_lost!(std::fs::remove_dir_all(&root));
    }

    #[test]
    fn the_drill_reads_its_own_package_operand() {
        let argv = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        // 调用方已经跳掉程序名，这里收到的第一个词是子命令名。
        assert_eq!(
            requested_package(argv(&["backup-drill"]).into_iter()),
            Ok((None, false))
        );
        assert_eq!(
            requested_package(argv(&["backup-drill", "--package", "p-1"]).into_iter()),
            Ok((Some("p-1".to_string()), false))
        );
        assert_eq!(
            requested_package(argv(&["backup-drill", "--also-unproven"]).into_iter()),
            Ok((None, true))
        );
        // 两件事不能在同一跑里同时要。
        assert!(requested_package(
            argv(&["backup-drill", "--package", "p-1", "--also-unproven"]).into_iter()
        )
        .is_err());
        // 拼错或多余的操作数必须报错：落回「开最新那份」会让这一趟的结论不可信。
        assert!(requested_package(argv(&["backup-drill", "--packag", "p-1"]).into_iter()).is_err());
        assert!(requested_package(argv(&["backup-drill", "--package"]).into_iter()).is_err());
    }

    #[test]
    fn the_restore_names_the_columns_the_package_carries() {
        // A package written before a column was added must still load: the
        // statement has to name the columns the CSV holds instead of letting
        // the driver map them by position against today's wider table.
        let columns = csv_columns("id,name,created_at\r\n").unwrap();
        assert_eq!(columns, vec!["id", "name", "created_at"]);

        let statement = copy_from_statement("cog_events", &columns);
        assert!(
            statement.contains("(\"id\", \"name\", \"created_at\")"),
            "the column list is what keeps an older package loadable: {statement}"
        );

        // The header comes out of the package, so it is untrusted input to a
        // statement: anything that is not a plain identifier is refused rather
        // than quoted and handed to the server.
        for header in [
            "id; DROP TABLE users",
            "id,na\"me",
            "id,,name",
            "",
            "0id",
            "Id",
            "id,id",
        ] {
            assert!(
                csv_columns(header).is_err(),
                "header {header:?} should not become a column list"
            );
        }

        // The refusal must not carry the header back out: the error lands in
        // backup_drills.error and in the package's own logs.
        let err = csv_columns("id; DROP TABLE users").unwrap_err().to_string();
        assert!(
            !err.contains("DROP"),
            "the rejected header must not be echoed: {err}"
        );
    }

    #[test]
    fn a_generated_column_is_left_out_of_the_load_rather_than_condemning_the_package() {
        // A package the old export wrote carries the generated column. Its values
        // are recomputed by the target from the same row, so the load names only
        // the writable columns -- the reason a package of this shape still
        // restores instead of being refused.
        let package = vec!["id".to_string(), "body".to_string(), "is_hot".to_string()];
        let computed = vec!["is_hot".to_string()];
        assert_eq!(
            writable_columns(&package, &computed),
            vec![&"id".to_string(), &"body".to_string()]
        );

        // Nothing to leave out is what selects the direct load instead of the
        // staging table; the two branches must be told apart by the same list.
        assert_eq!(writable_columns(&package, &[]).len(), package.len());
    }

    #[test]
    fn a_column_the_schema_dropped_stops_the_restore_instead_of_losing_its_values() {
        // Naming the package's columns fixes added columns. A column the schema
        // since *dropped* is the other direction: it has no home in the target,
        // so naming it fails loudly and skipping it silently discards data that
        // a row-count comparison cannot see. Restore must refuse and say which.
        let package = vec!["id".to_string(), "retired_at".to_string()];
        let current = vec!["id".to_string(), "created_at".to_string()];
        assert_eq!(
            columns_without_a_home(&package, &current),
            vec![&"retired_at".to_string()]
        );

        // Columns added after the package was written are supplied by defaults,
        // which is the ordinary case and must not be treated as an error.
        let older = vec!["id".to_string()];
        assert!(columns_without_a_home(&older, &current).is_empty());
    }

    #[test]
    fn a_table_the_schema_dropped_is_skipped_and_named_rather_than_condemning_the_package() {
        // 一次删表的迁移之后，保留窗口里的旧包会点出一张今天不存在的表。整包拒绝
        // 等于让那次迁移作废整个窗口；静默跳过则让这份包读起来与完整恢复一模一样。
        // 两条都不是答案：跳过它，并把名字带回去。
        let package = vec![
            "agent_performance".to_string(),
            "messages".to_string(),
            "users".to_string(),
        ];
        let current = vec!["messages".to_string(), "users".to_string()];
        assert_eq!(
            tables_without_a_home(&package, &current),
            vec![&"agent_performance".to_string()]
        );

        // 包里没被删过表时这一格必须是空的，否则每一份包都会背着一份"跳过"的记录。
        let intact = vec!["messages".to_string(), "users".to_string()];
        assert!(tables_without_a_home(&intact, &current).is_empty());
    }

    #[test]
    fn retention_keeps_newest_n_and_ignores_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut names = Vec::new();
        for day in 1..=5 {
            let name = package_name(Utc.with_ymd_and_hms(2026, 9, day, 0, 0, 0).unwrap());
            std::fs::write(dir.path().join(&name), b"x").unwrap();
            names.push(name);
        }
        std::fs::write(dir.path().join("notes.txt"), b"keep me").unwrap();

        let deleted = enforce_retention(dir.path(), 2);

        assert_eq!(deleted.len(), 3, "5 份留 2 份必须删最旧 3 份");
        for name in &names[..3] {
            assert!(!dir.path().join(name).exists(), "{name} 应被删");
        }
        for name in &names[3..] {
            assert!(dir.path().join(name).exists(), "{name} 应保留");
        }
        assert!(dir.path().join("notes.txt").exists(), "非包文件不许动");
    }

    /// 保留数是卷容量与实测包大小的函数：卷更大或包更小就多留几个；量不到卷
    /// 或一个包都还没有时，部署声明顶着。
    #[test]
    fn the_keep_count_covers_the_rpo_window_plus_one_drill_point() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let base = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let times: Vec<SystemTime> = [0u64, 10, 20, 30, 40]
            .iter()
            .map(|hours| base + Duration::from_secs(hours * 3600))
            .collect();
        assert_eq!(keep_count_for_rpo(&times, 0), None);
        assert_eq!(keep_count_for_rpo(&[], 25 * 3600), None);
        assert_eq!(keep_count_for_rpo(&times[..1], 25 * 3600), None);
        assert_eq!(keep_count_for_rpo(&times, 25 * 3600), Some(4));
        assert_eq!(keep_count_for_rpo(&times, 24 * 3600), Some(4));
        assert_eq!(keep_count_for_rpo(&times, 5 * 3600), Some(2));
        assert_eq!(keep_count_for_rpo(&times, 100 * 3600), Some(5));
    }

    #[test]
    fn the_keep_count_follows_the_volume_and_the_measured_package_size() {
        let gib = 1024u64 * 1024 * 1024;
        let sizes = [200 * 1024u64 * 1024, 100 * 1024 * 1024];
        assert_eq!(
            keep_count_for_volume(Some(2 * gib), &sizes, 7),
            2,
            "two gibibytes hold the two measured packages and nothing more"
        );
        assert_eq!(
            keep_count_for_volume(Some(4 * gib), &sizes, 7),
            2,
            "the newest always stays; a budget that fits both keeps both"
        );
        assert_eq!(
            keep_count_for_volume(Some(400 * 1024 * 1024), &sizes, 7),
            2,
            "the newest is kept even when it alone is over the budget"
        );
        assert_eq!(
            keep_count_for_volume(
                Some(gib),
                &[100 * 1024 * 1024, 100 * 1024 * 1024, 100 * 1024 * 1024],
                7
            ),
            3,
            "three measured packages in a gibibyte"
        );
        assert_eq!(
            keep_count_for_volume(None, &sizes, 7),
            7,
            "no volume reading means the declaration stands"
        );
        assert_eq!(
            keep_count_for_volume(Some(gib), &[], 7),
            7,
            "no package has been measured yet, so the seed stands"
        );
    }

    /// 保留数不变的一跑仍然是一跑：每跑收尾都写下一个新的时刻，读侧发布的
    /// `latest_finish_age_seconds` 因此每跑重置。它是这条回路的「最后一拍」。
    ///
    /// 只留 `keep_target` 的账面对「这一跑算过、算出同一个数」与「回路停了」
    /// 发布同一个数；年龄是两者之间唯一的区别。
    #[test]
    fn the_keep_beat_is_the_newest_run_finishing_even_when_the_count_stands() {
        let now = Utc.with_ymd_and_hms(2026, 11, 13, 12, 0, 0).unwrap();
        let account = |finished_at: DateTime<Utc>| cog_core::BackupAccountReading {
            latest_finish_at: Some(finished_at),
            newest_package: Some(cog_core::BackupPackageRecord {
                run_id: format!("cogneva-backup-{}", finished_at.timestamp()),
                finished_at,
                package: None,
                bytes: None,
                package_checksum: None,
                package_coverage: None,
                keep_target: 7,
                kept_after: Some(7),
                oldest_kept_at: None,
            }),
            ..Default::default()
        };
        let yesterday = account(now - chrono::Duration::hours(24));
        let just_now = account(now - chrono::Duration::minutes(5));
        assert_eq!(
            yesterday.newest_package.as_ref().map(|p| p.keep_target),
            just_now.newest_package.as_ref().map(|p| p.keep_target),
            "both runs derived the same count"
        );
        assert_eq!(
            cog_orchestrator::backup_runs::latest_finish_age_seconds(&yesterday, now),
            Some(86_400.0)
        );
        assert_eq!(
            cog_orchestrator::backup_runs::latest_finish_age_seconds(&just_now, now),
            Some(300.0),
            "the last beat moved even though the count stood"
        );
    }

    #[cfg(unix)]
    #[test]
    fn copy_tree_skips_symlinks() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        std::fs::write(src.path().join("real.txt"), b"hello").unwrap();
        std::os::unix::fs::symlink("real.txt", src.path().join("link.txt")).unwrap();
        let (files, bytes) = copy_tree(src.path(), dst.path()).unwrap();
        assert_eq!(files, 1);
        assert_eq!(bytes, 5);
        assert!(dst.path().join("real.txt").is_file());
        assert!(!dst.path().join("link.txt").exists());
    }

    #[test]
    fn copy_tree_counts_files_and_bytes() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(src.path().join("memory/raw")).unwrap();
        std::fs::write(src.path().join("memory/raw/a.json"), b"12345").unwrap();
        std::fs::write(src.path().join("top.bin"), b"12").unwrap();

        let (files, bytes) = copy_tree(src.path(), &dst.path().join("storage")).unwrap();

        assert_eq!((files, bytes), (2, 7));
        assert!(dst.path().join("storage/memory/raw/a.json").exists());
        // 源不存在不是错误：新装实例没有 raw 层。
        let (files, bytes) =
            copy_tree(&src.path().join("nonexistent"), &dst.path().join("empty")).unwrap();
        assert_eq!((files, bytes), (0, 0));
    }

    /// 「这一棵不在」与「这一棵是空的」必须分成两种事：`copy_tree` 对两者都回
    /// `(0, 0)`，所以出包前的这个判断就是唯一能把它们分开的地方——它答 `None`
    /// 时，清单里才会多出一条点名对象层的有损面。
    #[test]
    fn a_data_root_without_an_objects_subtree_says_it_has_none() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(
            local_objects_dir(data.path()),
            None,
            "没有 storage/ 子树时不能假装那是一棵空树"
        );
        std::fs::create_dir_all(data.path().join("storage/bucket")).unwrap();
        assert_eq!(
            local_objects_dir(data.path()),
            Some(data.path().join("storage")),
            "子树在盘上时就该原样交出去"
        );
    }

    #[test]
    fn an_open_credential_surface_stops_the_next_backup_and_a_clean_one_does_not() {
        let at = Utc::now();
        let mut drill = cog_core::BackupDrillRecord {
            drill_id: "drill-20261019T145214Z".into(),
            started_at: at,
            finished_at: at,
            package: Some("cogneva-backup-20261019T103951Z.tar.zst".into()),
            package_written_at: Some(at),
            package_bytes: Some(1),
            restore_source: Some("postgres:5432/cogneva".into()),
            restore_target: Some("postgres:5432/cogneva_drill".into()),
            silence_bound: None,
            segment_skew_seconds: Some(1),
            segment_skew_bound_seconds: Some(300),
            packages_on_volume: 1,
            oldest_package_at: Some(at),
            offsite_newest_at: None,
            offsite_matches_newest: None,
            offsite_missing_packages: None,
            offsite_observed_at: None,
            offsite_remote_newest_at: None,
            offsite_key_created_at: None,
            credential_violations_backup_pvc: Some(0),
            credential_violations_offsite: None,
            credential_violations_state_dir: None,
            tables_restored: Some(1),
            tables_expected: Some(1),
            rows_restored: Some(1),
            rows_expected: Some(1),
            source_runs_matched: Some(true),
            generated_columns_recomputed: Vec::new(),
            tables_without_a_home: Vec::new(),
            artifacts_expected: 0,
            artifacts_restored: 0,
            artifact_readings: Vec::new(),
            artifact_errors: Vec::new(),
            error: None,
        };

        // 量到 0 与没量过都不拦：拦的依据必须是量到的数。
        assert_eq!(credential_surface_refusal(Some(&drill)), None);
        assert_eq!(credential_surface_refusal(None), None);

        drill.credential_violations_backup_pvc = Some(2);
        drill.credential_violations_state_dir = Some(1);
        let reason = credential_surface_refusal(Some(&drill)).expect("开放权限要拦住下一份包");
        assert!(
            reason.contains("备份卷 2 条"),
            "读数要说出是哪一处：{reason}"
        );
        assert!(
            reason.contains("状态目录 1 条"),
            "读数要说出是哪一处：{reason}"
        );
        assert!(
            reason.contains("backup-drill"),
            "拦住之后要给出解除的办法：{reason}"
        );
    }

    /// 收紧之后判据要归零。拒绝原来是闭着的环：旧包上的那几条权限写者从来不修，
    /// 于是每一晚都被同一行读数拦下、包越来越旧。这里钉住出口的那一半——同一趟
    /// 运行把看得见的条目改回 0700/0600，下一趟演练量到的就是 0。
    #[cfg(unix)]
    #[test]
    fn tightening_a_surface_leaves_nothing_open_for_the_next_drill_to_find() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("backups");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pkg = dir.join("cogneva-backup-20261018T031700Z.tar.zst");
        std::fs::write(&pkg, b"x").unwrap();
        std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o644)).unwrap();
        // 判据不看松散文件，收紧也就不该动它们。
        let loose = dir.join("notes.txt");
        std::fs::write(&loose, b"x").unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(credential_violations_in(&dir), Some(2));

        tighten_one_surface(&dir).unwrap();

        assert_eq!(
            credential_violations_in(&dir),
            Some(0),
            "收紧之后这个面不该再有别人读得到的条目"
        );
        let loose_mode = std::fs::metadata(&loose).unwrap().permissions().mode() & 0o777;
        assert_eq!(loose_mode, 0o644, "判据不看的文件不该被改动");

        // 落点不存在不是错误：这个安装没有这一处。
        tighten_one_surface(&root.path().join("absent")).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn the_credential_surface_counts_each_open_entry() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("backups");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(SECRET_DIR_MODE)).unwrap();
        let pkg = dir.join("cogneva-backup-20261018T031700Z.tar.zst");
        std::fs::write(&pkg, b"x").unwrap();
        std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(SECRET_FILE_MODE)).unwrap();
        assert_eq!(credential_violations_in(&dir), Some(0), "0700/0600 是干净");

        // 各多一位组权限：目录一条、包文件一条。
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o750)).unwrap();
        std::fs::set_permissions(&pkg, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(credential_violations_in(&dir), Some(2));

        // 判据只看目录本身与顶层 *.tar.zst：松散文件不进计数。
        let loose = dir.join("notes.txt");
        std::fs::write(&loose, b"x").unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(credential_violations_in(&dir), Some(2));

        // 没有这个落点不是 0：那一格要说的是「有没有量」，不是「干净」。
        assert_eq!(credential_violations_in(&root.path().join("absent")), None);
    }

    /// 读不出来的一条不许被跳过：跳过就把这一格从「没量过」滑成 0「干净」。
    ///
    /// 判据：把 `credential_violations_from` 换回 `filter_map(|e| e.ok())`，这条会红
    /// （读到的是 `Some(0)`）。
    #[test]
    fn an_entry_that_cannot_be_read_is_not_a_clean_credential_surface() {
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert_eq!(
            credential_violations_from(0, vec![Err(denied)].into_iter()),
            None,
            "读不出来的一条要记成没量过，不是跳过之后印 0"
        );
    }

    /// 收紧时读不出来的一条也不许被跳过：跳过等于宣称这一面收紧过。
    ///
    /// 判据：把 `tighten_entries` 换回 `filter_map(|e| e.ok())`，`is_err` 会红。
    #[test]
    fn tightening_cannot_report_success_over_an_entry_it_could_not_read() {
        let denied = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        assert!(
            tighten_entries(vec![Err(denied)].into_iter()).is_err(),
            "读不出来的一条要让这一面报错，不是答 Ok"
        );
    }

    #[test]
    fn tar_round_trip_preserves_layout() {
        let staging = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(staging.path().join("pg")).unwrap();
        std::fs::write(staging.path().join("manifest.json"), b"{}").unwrap();
        std::fs::write(staging.path().join("pg/public.t.csv"), b"a,b\n1,2\n").unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let pkg = out_dir
            .path()
            .join("cogneva-backup-20260914T000000Z.tar.zst");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20260914T000000Z",
            &pkg,
            None,
        )
        .unwrap();

        let extract = tempfile::tempdir().unwrap();
        let root = untar_package(&pkg, extract.path()).unwrap();
        assert_eq!(
            std::fs::read(root.join("pg/public.t.csv")).unwrap(),
            b"a,b\n1,2\n"
        );
        assert!(root.join("manifest.json").exists());
    }

    /// 凭证不在包的闭集里：任何情况下都不该把凭证列成一种「有损面」。
    #[test]
    fn credentials_are_not_a_package_surface() {
        for bundle_present in [false, true] {
            for objects_absent in [false, true] {
                for etcd_present in [false, true] {
                    for seaweedfs_absent in [false, true] {
                        let surfaces = lossy_surfaces(
                            bundle_present,
                            objects_absent,
                            etcd_present,
                            seaweedfs_absent,
                        );
                        assert!(
                            !surfaces
                                .iter()
                                .any(|s| s.name == "credentials" || s.name == "credentials-oob"),
                            "凭证不进包是设计不是损失：{surfaces:?}"
                        );
                    }
                }
            }
        }
    }

    /// 明文包里带着凭证清单就是一份可读的凭证副本——判它的人得能从字节里看出来。
    ///
    /// 这条挡的是写端改动**之前**已经在盘上的那几份：它们的载体身份不会因为写端改了
    /// 而消失，而保留窗口让它们再躺七晚。
    #[test]
    fn a_plaintext_package_carrying_credential_manifests_is_reported() {
        use crate::backup_crypto::PackageKey;
        let staging = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(staging.path().join("secrets")).unwrap();
        std::fs::write(
            staging.path().join("secrets/cogneva-secrets-oob.yaml"),
            b"apiVersion: v1\n",
        )
        .unwrap();
        std::fs::create_dir_all(staging.path().join("pg")).unwrap();
        std::fs::write(staging.path().join("pg/public.t.csv"), b"a,b\n").unwrap();

        let out = tempfile::tempdir().unwrap();
        let plain = out.path().join("cogneva-backup-20261019T000000Z.tar.zst");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20261019T000000Z",
            &plain,
            None,
        )
        .unwrap();
        let reason = package_carrying_credentials(&plain, None)
            .unwrap()
            .expect("明文包里有 Secret 清单，必须报出来");
        assert!(reason.contains("cogneva-secrets-oob.yaml"), "{reason}");

        // 密文包同样不许带 Secret 清单：能解的人拿到的仍是全部凭证。
        let sealed = out.path().join("cogneva-backup-20261020T000000Z.tar.zst");
        let key = PackageKey::from_passphrase(b"a passphrase kept off this machine");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20261020T000000Z",
            &sealed,
            Some(&key),
        )
        .unwrap();
        let reason = package_carrying_credentials(&sealed, Some(&key))
            .unwrap()
            .expect("密文包里带 Secret 清单也必须报出来");
        assert!(reason.contains("cogneva-secrets-oob.yaml"), "{reason}");
        assert!(
            package_carrying_credentials(&sealed, None)
                .unwrap()
                .is_none(),
            "没有口令时读不开密文包，交给口令一致性守卫先报"
        );

        // 干净的业务包（没有凭证可抄）不该被拦。
        std::fs::remove_dir_all(staging.path().join("secrets")).unwrap();
        let clean = out.path().join("cogneva-backup-20261021T000000Z.tar.zst");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20261021T000000Z",
            &clean,
            None,
        )
        .unwrap();
        assert!(package_carrying_credentials(&clean, None)
            .unwrap()
            .is_none());
    }

    #[cfg(unix)]
    #[test]
    fn the_package_and_its_secret_entry_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let mode_of =
            |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;

        let staging = tempfile::tempdir().unwrap();
        let secrets = staging.path().join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let yaml = secrets.join("cogneva-secrets-oob.yaml");
        std::fs::write(&yaml, b"apiVersion: v1\n").unwrap();
        restrict_to_owner(&yaml, SECRET_FILE_MODE).unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let pkg = out_dir
            .path()
            .join("cogneva-backup-20260914T000000Z.tar.zst");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20260914T000000Z",
            &pkg,
            None,
        )
        .unwrap();
        assert_eq!(
            mode_of(&pkg),
            SECRET_FILE_MODE,
            "包里有 Secret 清单，产物不能对属主以外可读"
        );

        // 解包根目录是调用方给的，自己看着收不回：untar_package 负责把它收成 0700。
        let dest = out_dir.path().join("extract");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
        let root = untar_package(&pkg, &dest).unwrap();
        assert_eq!(mode_of(&dest), SECRET_DIR_MODE);
        assert_eq!(
            mode_of(&root.join("secrets/cogneva-secrets-oob.yaml")),
            SECRET_FILE_MODE
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_offsite_copy_is_owner_only_too() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let vol = root.path().join("vol");
        let off = root.path().join("off");
        std::fs::create_dir_all(&vol).unwrap();
        let pkg = vol.join("cogneva-backup-20261019T031700Z.tar.zst");
        std::fs::write(&pkg, vec![7u8; 32]).unwrap();

        copy_offsite(&off, &pkg, 7);

        let copy = off.join("cogneva-backup-20261019T031700Z.tar.zst");
        let mode = std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, SECRET_FILE_MODE,
            "卷外那份离开 PVC 之后同样装着 Secret 清单"
        );
        assert!(!off
            .join("cogneva-backup-20261019T031700Z.tar.zst.partial")
            .exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_published_package_is_a_complete_owner_only_copy() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let vol = root.path().join("vol");
        let out = root.path().join("exports");
        std::fs::create_dir_all(&vol).unwrap();
        let pkg = vol.join("cogneva-backup-20261027T031700Z.tar.zst");
        std::fs::write(&pkg, vec![9u8; 64]).unwrap();

        let target = publish_package(&out, &pkg).unwrap();

        assert_eq!(target.file_name().unwrap(), pkg.file_name().unwrap());
        assert_eq!(std::fs::read(&target).unwrap(), vec![9u8; 64]);
        let mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, SECRET_FILE_MODE, "包离开备份卷之后仍然是整库内容");
        // 下载端只看得到整份包：半个文件的临时名不能留在目录里。
        let leftovers: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with('.'))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[cfg(unix)]
    #[test]
    fn exporting_the_same_package_twice_is_one_file_not_two() {
        let root = tempfile::tempdir().unwrap();
        let vol = root.path().join("vol");
        let out = root.path().join("exports");
        std::fs::create_dir_all(&vol).unwrap();
        let pkg = vol.join("cogneva-backup-20261027T031700Z.tar.zst");
        std::fs::write(&pkg, vec![3u8; 16]).unwrap();

        publish_package(&out, &pkg).unwrap();
        publish_package(&out, &pkg).unwrap();

        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_package_written_before_the_copy_existed_is_copied_by_the_next_run() {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir().unwrap();
        let vol = root.path().join("vol");
        let off = root.path().join("off");
        std::fs::create_dir_all(&vol).unwrap();
        std::fs::create_dir_all(&off).unwrap();
        let names = [
            "cogneva-backup-20261017T031701Z.tar.zst",
            "cogneva-backup-20261018T031700Z.tar.zst",
            "cogneva-backup-20261019T031700Z.tar.zst",
        ];
        for (i, name) in names.iter().enumerate() {
            std::fs::write(vol.join(name), vec![i as u8; 16]).unwrap();
        }
        // 卷外复制是第三天才有的事：前两份写下时它还不存在，所以一直缺着。
        std::fs::copy(vol.join(names[2]), off.join(names[2])).unwrap();
        assert_eq!(
            missing_from_window(&packages_in(&vol).unwrap(), &packages_in(&off).unwrap()),
            2
        );

        assert_eq!(backfill_offsite(&vol, &off, 7), 2);
        // 判据就是演练那一列：补完必须回到 0，否则这条修法只是把同样的缺口留给下一晚。
        assert_eq!(
            missing_from_window(&packages_in(&vol).unwrap(), &packages_in(&off).unwrap()),
            0,
            "补完之后 offsite_missing_packages 必须读作 0"
        );
        assert_eq!(std::fs::read(off.join(names[0])).unwrap(), vec![0u8; 16]);
        let mode = std::fs::metadata(off.join(names[0]))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, SECRET_FILE_MODE, "补出来的这一份同样背着 Secret 清单");

        // 第二晚没有缺口，不该再复制一遍。
        assert_eq!(backfill_offsite(&vol, &off, 7), 0);
    }

    #[test]
    fn the_package_frame_carries_a_content_checksum() {
        let staging = tempfile::tempdir().unwrap();
        std::fs::write(staging.path().join("f"), b"x").unwrap();
        let out_dir = tempfile::tempdir().unwrap();
        let pkg = out_dir
            .path()
            .join("cogneva-backup-20260914T000000Z.tar.zst");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20260914T000000Z",
            &pkg,
            None,
        )
        .unwrap();

        // zstd frame: 4 字节 magic，第 5 字节是 Frame_Header_Descriptor，其
        // bit2(0x04) 即 Content_Checksum_flag。默认不写，这里必须为 1——否则
        // `zstd -t` 只解不校，翻转一个位仍然判通过。
        let bytes = std::fs::read(&pkg).unwrap();
        assert_eq!(&bytes[..4], &[0x28, 0xb5, 0x2f, 0xfd], "not a zstd frame");
        assert_ne!(
            bytes[4] & 0x04,
            0,
            "the zstd frame must set Content_Checksum_flag"
        );
    }

    /// 包级加密的验收：盘上的字节离开这台机器后，没有口令就只是一个不透明的文件。
    ///
    /// 四条一起量，缺一条都能让「加密了」徒有其名：字节里没有明文、按 zstd 解不开、
    /// 没钥匙解包明确被拒（而不是解出垃圾）、有钥匙能逐字节还原。
    #[test]
    fn a_package_is_not_readable_without_the_key() {
        use crate::backup_crypto::PackageKey;
        let staging = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(staging.path().join("secrets")).unwrap();
        let secret_yaml = b"apiVersion: v1\nkind: Secret\nstringData:\n  pg-password: hunter2\n";
        std::fs::write(
            staging.path().join("secrets/cogneva-secrets.yaml"),
            secret_yaml,
        )
        .unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let pkg = out_dir
            .path()
            .join("cogneva-backup-20260914T000000Z.tar.zst");
        let key = PackageKey::from_passphrase(b"a passphrase kept off this machine");
        tar_package_with_key(
            staging.path(),
            "cogneva-backup-20260914T000000Z",
            &pkg,
            Some(&key),
        )
        .unwrap();

        let bytes = std::fs::read(&pkg).unwrap();
        assert!(
            bytes.starts_with(crate::backup_crypto::MAGIC),
            "加密包有自己的文件头"
        );
        assert!(
            !bytes
                .windows(b"pg-password".len())
                .any(|w| w == b"pg-password"),
            "密文里不该出现包内的明文"
        );
        // 构造解码器不读帧头，拿它当判据会永远通过；真正要问的是「解出来了吗」。
        use std::io::Read;
        let mut decoder = zstd::Decoder::new(std::io::Cursor::new(bytes.as_slice()))
            .expect("zstd 解码器的构造本身不校验帧头");
        let mut plain = Vec::new();
        assert!(
            decoder.read_to_end(&mut plain).is_err(),
            "拿 zstd 直接解必须失败，否则「加密」只是换了个文件头"
        );

        let dest = out_dir.path().join("extract");
        let err = untar_package_with_key(&pkg, &dest, None).unwrap_err();
        assert!(
            err.to_string().contains(crate::backup_crypto::KEY_ENV),
            "没钥匙要明说是缺哪一项，不能报成包损坏：{err}"
        );

        let root = untar_package_with_key(&pkg, &dest, Some(&key)).unwrap();
        assert_eq!(
            std::fs::read(root.join("secrets/cogneva-secrets.yaml")).unwrap(),
            secret_yaml
        );
    }

    #[test]
    fn csv_rows_are_counted_by_records_not_by_newlines() {
        let dir = tempfile::tempdir().unwrap();
        // 普通两行；0 行只有表头；字段里嵌换行；字段里是成对的转义引号。
        let cases: [(&str, &[u8], i64); 4] = [
            ("plain.csv", b"a,b\n1,2\n3,4\n", 2),
            ("header-only.csv", b"a,b\n", 0),
            ("embedded-newline.csv", b"a,b\n\"x\ny\",2\n", 1),
            ("escaped-quotes.csv", b"a,b\n\"he said \"\"hi\"\"\",2\n", 1),
        ];
        for (name, body, want) in cases {
            let path = dir.path().join(name);
            std::fs::write(&path, body).unwrap();
            assert_eq!(count_csv_rows(&path).unwrap(), want, "{name}");
        }
        for (name, body) in [
            ("unterminated.csv", &b"a,b\n\"x\n"[..]),
            ("no-newline.csv", &b"a,b\n1,2"[..]),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, body).unwrap();
            assert!(count_csv_rows(&path).is_err(), "{name}");
        }
    }

    fn manifest_for(pkg: &BackupManifest) -> String {
        serde_json::to_string(pkg).unwrap()
    }

    fn sample_manifest() -> BackupManifest {
        BackupManifest {
            version: "1.0.0".into(),
            revision: "abc".into(),
            instance_fingerprint: "fp".into(),
            namespace: "cogneva".into(),
            created_at: now_rfc3339(),
            secrets_keys: vec!["cogneva-secrets/jwt-secret".into()],
            postgres: PostgresReport {
                tables: vec![TableReport {
                    name: "t".into(),
                    rows: 2,
                }],
                sequences: 1,
                large_objects: Vec::new(),
            },
            qdrant: vec![CollectionReport {
                name: "c1".into(),
                snapshot: "c1-123.snapshot".into(),
                points: Some(7),
            }],
            objects: ObjectsReport { files: 1, bytes: 5 },
            seaweedfs: None,
            artifacts: Vec::new(),
            image: "registry.example/cogneva:test".into(),
            schema_version: 1,
            lossy_surfaces: lossy_surfaces(false, true, false, true),
            segments: stamps(&[
                ("postgres", "2026-10-19T00:00:00Z"),
                ("artifacts", "2026-10-19T00:00:10Z"),
            ]),
            max_segment_skew_seconds: 300,
            evolution_bundle: None,
            etcd_snapshot: None,
            postgres_wal: None,
            postgres_basebackup: None,
            control_plane: None,
            rendered_manifests: None,
            git_mirror_lag: None,
        }
    }

    #[test]
    fn git_mirror_lag_is_read_from_the_bare_repository_stamp() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read_git_mirror_lag(None), None);
        assert_eq!(read_git_mirror_lag(Some(dir.path())), None);
        std::fs::write(
            dir.path().join("mirror-lag"),
            "mirror_lag_seconds=12\nmirrored_at=1700000000\n",
        )
        .unwrap();
        let reading = read_git_mirror_lag(Some(dir.path())).expect("reading");
        assert_eq!(reading.mirror_lag_seconds, 12);
        assert_eq!(reading.mirrored_at, Some(1_700_000_000));
        std::fs::write(
            dir.path().join("mirror-lag"),
            "mirror_lag_seconds=12\nmirrored_at=bad\n",
        )
        .unwrap();
        let malformed_time = read_git_mirror_lag(Some(dir.path())).expect("lag remains readable");
        assert_eq!(malformed_time.mirror_lag_seconds, 12);
        assert_eq!(malformed_time.mirrored_at, None);
        std::fs::write(dir.path().join("mirror-lag"), "mirror_lag_seconds=bad\n").unwrap();
        assert_eq!(read_git_mirror_lag(Some(dir.path())), None);
    }

    #[test]
    fn rendered_manifests_restore_with_matching_digest() {
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join(RENDER_DIR)).unwrap();
        let body = "apiVersion: v1\nkind: List\n";
        let src = pkg.path().join(RENDER_DIR).join(RENDER_MANIFESTS_FILE);
        std::fs::write(&src, body).unwrap();
        let digest = package_digest(&src).unwrap();
        let sha256 = digest.strip_prefix("sha256:").unwrap().to_string();
        let mut manifest = sample_manifest();
        manifest.rendered_manifests = Some(RenderedManifestReport {
            bytes: body.len() as u64,
            sha256: sha256.clone(),
        });
        let out = tempfile::tempdir().unwrap();
        std::env::set_var(RESTORE_RENDER_DIR_ENV, out.path());
        restore_rendered_manifests(pkg.path(), &manifest).unwrap();
        std::env::remove_var(RESTORE_RENDER_DIR_ENV);
        let restored = out.path().join(RENDER_MANIFESTS_FILE);
        assert_eq!(std::fs::read_to_string(&restored).unwrap(), body);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&restored).unwrap().permissions().mode() & 0o777,
                SECRET_FILE_MODE,
                "restored control-plane manifests may carry secret material"
            );
        }
        manifest.rendered_manifests = Some(RenderedManifestReport {
            bytes: body.len() as u64,
            sha256: "0".repeat(64),
        });
        assert!(restore_rendered_manifests(pkg.path(), &manifest).is_err());
        assert_eq!(
            std::fs::read_to_string(out.path().join(RENDER_MANIFESTS_FILE)).unwrap(),
            body,
            "a failed restore must leave the previously restored manifests intact"
        );
        assert!(
            !out.path()
                .join(format!("{RENDER_MANIFESTS_FILE}.partial"))
                .exists(),
            "a digest mismatch must not leave a partial manifest behind"
        );
    }

    #[test]
    fn etcd_snapshot_restores_atomically_with_owner_only_permissions() {
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join(ETCD_DIR)).unwrap();
        let body = b"etcd-snapshot-bytes";
        let source = pkg.path().join(ETCD_DIR).join("snapshot.db");
        std::fs::write(&source, body).unwrap();
        let digest = package_digest(&source).unwrap();
        let mut manifest = sample_manifest();
        manifest.etcd_snapshot = Some(EtcdSnapshotReport {
            name: "snapshot.db".into(),
            bytes: body.len() as u64,
            digest: digest.clone(),
        });
        let out = tempfile::tempdir().unwrap();
        std::env::set_var(
            RESTORE_ETCD_SNAPSHOT_DIR_ENV,
            format!("  {}  ", out.path().display()),
        );
        restore_etcd_snapshot(pkg.path(), &manifest).unwrap();
        std::env::remove_var(RESTORE_ETCD_SNAPSHOT_DIR_ENV);
        let restored = out.path().join("snapshot.db");
        assert_eq!(std::fs::read(&restored).unwrap(), body);
        assert!(!out.path().join("snapshot.db.partial").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&restored).unwrap().permissions().mode() & 0o777,
                SECRET_FILE_MODE,
                "etcd snapshot contains cluster secrets"
            );
        }
        manifest.etcd_snapshot = Some(EtcdSnapshotReport {
            name: "../escape.db".into(),
            bytes: body.len() as u64,
            digest,
        });
        let out = tempfile::tempdir().unwrap();
        std::env::set_var(RESTORE_ETCD_SNAPSHOT_DIR_ENV, out.path());
        assert!(restore_etcd_snapshot(pkg.path(), &manifest).is_err());
        std::env::remove_var(RESTORE_ETCD_SNAPSHOT_DIR_ENV);
        assert!(!out.path().parent().unwrap().join("escape.db").exists());
        manifest.etcd_snapshot = Some(EtcdSnapshotReport {
            name: "snapshot.db".into(),
            bytes: body.len() as u64,
            digest: "sha256:wrong".into(),
        });
        let out = tempfile::tempdir().unwrap();
        std::env::set_var(RESTORE_ETCD_SNAPSHOT_DIR_ENV, out.path());
        assert!(restore_etcd_snapshot(pkg.path(), &manifest).is_err());
        std::env::remove_var(RESTORE_ETCD_SNAPSHOT_DIR_ENV);
        assert!(!out.path().join("snapshot.db").exists());
        assert!(!out.path().join("snapshot.db.partial").exists());
    }

    fn write_package_like(manifest: &BackupManifest, dir: &Path) {
        std::fs::create_dir_all(dir.join("pg")).unwrap();
        std::fs::create_dir_all(dir.join("qdrant")).unwrap();
        std::fs::create_dir_all(dir.join("objects/storage")).unwrap();
        std::fs::create_dir_all(dir.join("secrets")).unwrap();
        std::fs::write(dir.join("manifest.json"), manifest_for(manifest)).unwrap();
        std::fs::write(dir.join("pg/public.t.csv"), b"a,b\n1,2\n3,4\n").unwrap();
        std::fs::write(
            dir.join("pg/sequences.sql"),
            b"SELECT setval('t_id_seq', 2, true);\n",
        )
        .unwrap();
        std::fs::write(dir.join("qdrant/c1.snapshot"), b"snap").unwrap();
        std::fs::write(dir.join("objects/storage/x.bin"), b"12345").unwrap();
        std::fs::write(
            dir.join("secrets/cogneva-secrets.yaml"),
            b"apiVersion: v1\n",
        )
        .unwrap();
    }

    #[test]
    fn a_package_that_declares_seaweedfs_must_carry_the_same_tree() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        manifest.seaweedfs = Some(ObjectsReport { files: 1, bytes: 5 });
        write_package_like(&manifest, dir.path());
        std::fs::create_dir_all(dir.path().join("seaweedfs")).unwrap();
        std::fs::write(dir.path().join("seaweedfs/x.bin"), b"12345").unwrap();
        verify_package_against_manifest(dir.path(), &manifest).unwrap();

        manifest.seaweedfs = Some(ObjectsReport { files: 1, bytes: 6 });
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("seaweedfs:"), "{err}");
    }

    #[test]
    fn a_package_that_declares_postgres_wal_must_carry_those_segments() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        manifest.postgres_wal = Some(WalArchiveReport {
            files: 1,
            bytes: 4,
            newest_segment: "000000010000000000000001".into(),
            ..Default::default()
        });
        write_package_like(&manifest, dir.path());
        std::fs::create_dir_all(dir.path().join("postgres-wal")).unwrap();
        std::fs::write(
            dir.path().join("postgres-wal/000000010000000000000001"),
            b"wal!",
        )
        .unwrap();
        verify_package_against_manifest(dir.path(), &manifest).unwrap();

        manifest.postgres_wal = Some(WalArchiveReport {
            files: 1,
            bytes: 5,
            newest_segment: "000000010000000000000001".into(),
            ..Default::default()
        });
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("postgres_wal:"), "{err}");
    }

    #[test]
    fn a_package_that_declares_a_basebackup_must_carry_that_digest() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        let bytes = b"base-tar-bytes";
        manifest.postgres_basebackup = Some(PgBasebackupReport {
            bytes: bytes.len() as u64,
            sha256: crate::put_object::sha256_hex(bytes),
            generated_at: "2026-12-16T00:00:00Z".into(),
        });
        write_package_like(&manifest, dir.path());
        std::fs::create_dir_all(dir.path().join("postgres-basebackup")).unwrap();
        std::fs::write(dir.path().join("postgres-basebackup/base.tar.gz"), bytes).unwrap();
        verify_package_against_manifest(dir.path(), &manifest).unwrap();

        manifest.postgres_basebackup.as_mut().unwrap().sha256 = "0".repeat(64);
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("postgres_basebackup:"), "{err}");
    }

    #[tokio::test]
    async fn physical_restore_extracts_base_wal_and_clears_the_old_target() {
        let dir = tempfile::tempdir().unwrap();
        let base_src = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(base_src.path().join("base/1")).unwrap();
        std::fs::write(base_src.path().join("PG_VERSION"), b"16\n").unwrap();
        std::fs::write(base_src.path().join("base/1/1"), b"file").unwrap();
        std::fs::create_dir_all(dir.path().join("postgres-basebackup")).unwrap();
        let tar_path = dir.path().join("postgres-basebackup/base.tar.gz");
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&tar_path)
            .arg("-C")
            .arg(base_src.path())
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success(), "tar fixture creation failed");
        let tar_bytes = std::fs::read(&tar_path).unwrap();
        std::fs::create_dir_all(dir.path().join("postgres-wal")).unwrap();
        let segment = "000000010000000000000001";
        std::fs::write(dir.path().join("postgres-wal").join(segment), b"wal!").unwrap();
        let mut manifest = sample_manifest();
        manifest.postgres_wal = Some(WalArchiveReport {
            files: 1,
            bytes: 4,
            newest_segment: segment.into(),
            ..Default::default()
        });
        manifest.postgres_basebackup = Some(PgBasebackupReport {
            bytes: tar_bytes.len() as u64,
            sha256: crate::put_object::sha256_hex(&tar_bytes),
            generated_at: "2026-12-16T00:00:00Z".into(),
        });
        write_package_like(&manifest, dir.path());

        let target = tempfile::tempdir().unwrap();
        std::fs::write(target.path().join("stale-file"), b"old").unwrap();
        run_restore_pg_physical(
            dir.path(),
            target.path(),
            Some("2026-12-16T00:00:00Z"),
            false,
        )
        .await
        .unwrap_err();
        run_restore_pg_physical(
            dir.path(),
            target.path(),
            Some("2026-12-16T00:00:00Z"),
            true,
        )
        .await
        .unwrap();
        assert!(!target.path().join("stale-file").exists());
        assert_eq!(
            std::fs::read_to_string(target.path().join("PG_VERSION")).unwrap(),
            "16\n"
        );
        assert_eq!(
            std::fs::read(target.path().join("pg_wal").join(segment)).unwrap(),
            b"wal!"
        );
        assert!(target.path().join("recovery.signal").exists());
        let auto = std::fs::read_to_string(target.path().join("postgresql.auto.conf")).unwrap();
        assert!(
            auto.contains("recovery_target_action = 'promote'"),
            "{auto}"
        );
        assert!(
            auto.contains("recovery_target_time = '2026-12-16T00:00:00Z'"),
            "{auto}"
        );
    }

    #[test]
    fn a_package_that_matches_its_manifest_is_accepted() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = sample_manifest();
        write_package_like(&manifest, dir.path());
        verify_package_against_manifest(dir.path(), &manifest).unwrap();
    }

    #[test]
    fn a_package_that_disagrees_with_its_manifest_is_rejected() {
        // 行数对不上：包被截断过的典型形状。
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        write_package_like(&manifest, dir.path());
        manifest.postgres.tables[0].rows = 3;
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("declared 3 row"), "{err}");

        // 声明的表不在包里。
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        write_package_like(&manifest, dir.path());
        std::fs::remove_file(dir.path().join("pg/public.t.csv")).unwrap();
        manifest.postgres.tables[0].rows = 0;
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("is not in the package"), "{err}");

        // objects 计数对不上。
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        write_package_like(&manifest, dir.path());
        manifest.objects.bytes = 6;
        assert!(verify_package_against_manifest(dir.path(), &manifest).is_err());

        // 声明的集合缺快照文件。
        let dir = tempfile::tempdir().unwrap();
        let manifest = sample_manifest();
        write_package_like(&manifest, dir.path());
        std::fs::remove_file(dir.path().join("qdrant/c1.snapshot")).unwrap();
        assert!(verify_package_against_manifest(dir.path(), &manifest).is_err());
    }

    #[test]
    fn an_older_manifest_missing_a_section_is_not_an_error() {
        // 旧格式的包：manifest 里没有 qdrant / objects / postgres 段。按原设计
        // 缺段不是错——解析要能过（serde default），核包要跳过该段而不是当成
        // 「声明为零」去拦。
        let json = r#"{"version":"0.1.0","revision":"old","instance_fingerprint":"fp",
                       "namespace":"cogneva","created_at":"2026-01-01T00:00:00Z"}"#;
        let manifest: BackupManifest = serde_json::from_str(json).unwrap();
        assert!(manifest.qdrant.is_empty());
        assert!(manifest.postgres.tables.is_empty());
        assert_eq!(manifest.objects.files, 0);

        // 一个空目录（没有 pg/qdrant/objects/secrets）不该被判非零。
        let dir = tempfile::tempdir().unwrap();
        verify_package_against_manifest(dir.path(), &manifest).unwrap();
    }

    #[test]
    fn package_instant_reads_the_clock_out_of_the_name() {
        let at = Utc.with_ymd_and_hms(2026, 10, 15, 3, 17, 0).unwrap();
        assert_eq!(package_instant(&package_name(at)), Some(at));
        // 不是包名，或者名字里没有可解的时刻：宁可没有这个数，也不要一个猜的。
        assert_eq!(package_instant("notes.txt"), None);
        assert_eq!(
            package_instant("cogneva-backup-notatimestamp.tar.zst"),
            None
        );
        assert_eq!(package_instant("other-20261015T031700Z.tar.zst"), None);
    }

    #[test]
    fn retained_state_reports_the_count_and_the_oldest_name_instant() {
        let dir = tempfile::tempdir().unwrap();
        for day in [9, 11, 10] {
            std::fs::write(
                dir.path().join(package_name(
                    Utc.with_ymd_and_hms(2026, 10, day, 3, 17, 0).unwrap(),
                )),
                b"x",
            )
            .unwrap();
        }
        std::fs::write(dir.path().join("notes.txt"), b"keep me").unwrap();

        let (kept, oldest) = retained_state(dir.path());

        assert_eq!(kept, Some(3), "非包文件不算留下的份数");
        assert_eq!(
            oldest,
            Some(Utc.with_ymd_and_hms(2026, 10, 9, 3, 17, 0).unwrap()),
            "最老的那个要按名字里的时刻算，不是按目录里读到的顺序"
        );
    }

    #[test]
    fn url_password_finds_only_what_is_there() {
        assert_eq!(
            url_password("postgres://cog_user:s3cret@postgres:5432/cogneva").as_deref(),
            Some("s3cret")
        );
        // 没有口令的 URL 没有要抹的东西，也不能凭空抹出个空串再到处替换。
        assert_eq!(
            url_password("postgres://cog_user@postgres:5432/cogneva"),
            None
        );
        assert_eq!(
            url_password("postgres://cog_user:@postgres:5432/cogneva"),
            None
        );
        assert_eq!(url_password("http://qdrant:6333"), None);
        assert_eq!(url_password("not a url"), None);
    }

    #[test]
    fn the_recorded_error_does_not_carry_the_database_password() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = BackupConfig {
            database_url: "postgres://cog_user:s3cret@postgres:5432/cogneva".into(),
            qdrant_http_url: "http://qdrant:6333".into(),
            backup_dir: dir.path().to_path_buf(),
            data_dir: dir.path().to_path_buf(),
            seaweedfs_dir: None,
            extra_data_roots: Vec::new(),
            etcd_snapshot_dir: None,
            git_remote_dir: None,
            publish_dir: None,
            wal_archive_prefix: None,
            pg_basebackup_prefix: None,
            object_prefix: None,
            seaweedfs_object_store: false,
            keep_count: 7,
            rpo_seconds: 0,
            run_deadline_seconds: DEFAULT_RUN_DEADLINE_SECONDS,
            offsite_dir: None,
            namespace: "cogneva".into(),
        };
        let err: Box<dyn std::error::Error> = Box::new(std::io::Error::other(
            "connect failed for postgres://cog_user:s3cret@postgres:5432/cogneva",
        ));

        let recorded = recordable_error(err.as_ref(), &cfg);

        assert!(
            !recorded.contains("s3cret"),
            "口令跟着行一起进备份包了：{recorded}"
        );
        assert!(
            recorded.contains("[redacted]"),
            "抹掉之后要留下痕迹，不然读的人以为错误本来就没写 URL：{recorded}"
        );
    }

    #[test]
    fn the_second_copy_is_written_and_pruned_by_the_same_count() {
        let volume = tempfile::tempdir().unwrap();
        let offsite = tempfile::tempdir().unwrap();
        for day in [16, 17] {
            let name = package_name(Utc.with_ymd_and_hms(2026, 10, day, 3, 17, 0).unwrap());
            std::fs::write(offsite.path().join(name), b"old").unwrap();
        }
        let newest = package_name(Utc.with_ymd_and_hms(2026, 10, 18, 3, 17, 0).unwrap());
        let package = volume.path().join(&newest);
        std::fs::write(&package, b"new bytes").unwrap();

        copy_offsite(offsite.path(), &package, 2);

        assert!(
            offsite.path().join(&newest).exists(),
            "第二份必须是这一晚的包"
        );
        assert_eq!(
            std::fs::read(offsite.path().join(&newest)).unwrap(),
            b"new bytes"
        );
        assert_eq!(
            packages_in(offsite.path()).unwrap().len(),
            2,
            "卷外也要按同一个份数裁，不然它只涨不落"
        );
    }

    /// 列不出来与「一个包都没有」必须是两种答案。
    ///
    /// 备份的每一个读者都从这张表往下算：保留策略数存量、账报「留了几个」、卷外
    /// 补缺比窗口。折成空表时，一次读失败会让它们各自得出一个没有发生过的结论，
    /// 而其中「留了 0 个」会随着账本落库活过写它的进程。
    #[test]
    fn a_directory_that_cannot_be_listed_is_an_error_not_an_empty_volume() {
        let dir = tempfile::tempdir().unwrap();
        // 还没有这个落点：这是空表，不是错误。
        assert!(packages_in(&dir.path().join("never-created"))
            .unwrap()
            .is_empty());

        // 路径在那儿，但不是目录：读不出来。
        let not_a_dir = dir.path().join("a-file");
        std::fs::write(&not_a_dir, b"x").unwrap();
        let error =
            packages_in(&not_a_dir).expect_err("a path that is not a directory cannot be listed");
        assert_ne!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
    }

    /// 留存数读不出来时记「没量到」，不记 0。
    ///
    /// `Some(0)` 在账上读作「这一趟跑完卷上一个包都不剩」，与一次真实的清空同形。
    #[test]
    fn an_unlistable_directory_leaves_the_retained_count_unmeasured() {
        let dir = tempfile::tempdir().unwrap();
        let not_a_dir = dir.path().join("a-file");
        std::fs::write(&not_a_dir, b"x").unwrap();

        assert_eq!(
            retained_state(&not_a_dir),
            (None, None),
            "列不出来不是留了 0 个"
        );
    }

    /// 列不出来时一份也不删：保留策略的删除不可逆，看不见卷就不动手。
    #[test]
    fn an_unlistable_directory_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let not_a_dir = dir.path().join("a-file");
        std::fs::write(&not_a_dir, b"x").unwrap();

        assert!(enforce_retention(&not_a_dir, 0).is_empty());
        assert!(not_a_dir.exists(), "看不见卷时什么都不该被删掉");
        // 保留数退回声明值，而不是「0 份能装下」算出的 1。
        assert_eq!(effective_keep_count(&not_a_dir, 7, 0), 7);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_package_metadata_keeps_the_declared_retention() {
        let dir = tempfile::tempdir().unwrap();
        for suffix in ["01", "02"] {
            let name = format!("cogneva-backup-2026-10-18_{suffix}.tar.zst");
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        std::os::unix::fs::symlink(
            dir.path().join("missing-target"),
            dir.path().join("cogneva-backup-2026-10-18_03.tar.zst"),
        )
        .unwrap();
        assert_eq!(
            effective_keep_count(dir.path(), 7, 86_400),
            7,
            "partial metadata must not shrink the derived keep count"
        );
    }

    #[test]
    fn a_half_written_copy_never_looks_like_a_package() {
        // 复制先写 `<包名>.partial` 再改名。演练是遍历目录找最新包的，一个半份
        // 文件如果匹配包名形状，就会被它当成「最新那份」去装。
        let dir = tempfile::tempdir().unwrap();
        let name = package_name(Utc.with_ymd_and_hms(2026, 10, 18, 3, 17, 0).unwrap());
        std::fs::write(dir.path().join(format!("{name}.partial")), b"half").unwrap();

        assert!(packages_in(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn with_database_swaps_only_the_path_and_keeps_the_query() {
        // 演练库和源库只差一个库名：把整条 URL 除了路径原样搬过去，连接参数
        // （sslmode、连接超时）才不会在演练那一侧悄悄变掉。
        assert_eq!(
            with_database(
                "postgres://cog_user:s3cret@postgres:5432/cogneva",
                DRILL_DATABASE
            ),
            "postgres://cog_user:s3cret@postgres:5432/cog_drill"
        );
        assert_eq!(
            with_database(
                "postgres://cog_user:s3cret@postgres:5432/cogneva?sslmode=disable",
                DRILL_DATABASE
            ),
            "postgres://cog_user:s3cret@postgres:5432/cog_drill?sslmode=disable"
        );
        // 路径为空（`/` 结尾）：库名照样要补上，不能拼出一个空库名的 URL。
        assert_eq!(
            with_database("postgres://cog_user@postgres:5432/", DRILL_DATABASE),
            "postgres://cog_user@postgres:5432/cog_drill"
        );
        // 连路径都没有：补路径。没有 `://` 的串不是 URL，原样返回——猜一个
        // 出来只会在建库的时候炸在一个更难读的地方。
        assert_eq!(
            with_database("postgres://cog_user@postgres:5432", DRILL_DATABASE),
            "postgres://cog_user@postgres:5432/cog_drill"
        );
        assert_eq!(with_database("not a url", DRILL_DATABASE), "not a url");
    }

    #[test]
    fn table_name_whitelist_blocks_injection() {
        assert!(validate_table_name("audit_logs").is_ok());
        assert!(validate_table_name("t1").is_ok());
        assert!(validate_table_name("evil\"; DROP TABLE x; --").is_err());
        assert!(validate_table_name("Upper").is_err());
        assert!(validate_table_name("").is_err());
    }

    #[test]
    fn verify_package_refuses_a_path_bearing_etcd_snapshot_name() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        manifest.etcd_snapshot = Some(EtcdSnapshotReport {
            name: "../escape.db".into(),
            bytes: 1,
            digest: "sha256:0".into(),
        });
        write_package_like(&manifest, dir.path());
        let err = verify_package_against_manifest(dir.path(), &manifest)
            .expect_err("a path-bearing snapshot name must be rejected");
        assert!(format!("{err}").contains("not a plain file name"), "{err}");
    }

    #[test]
    fn verify_package_refuses_path_bearing_wal_segment_names() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        manifest.postgres_wal = Some(WalArchiveReport {
            newest_segment: "../escape".into(),
            ..Default::default()
        });
        write_package_like(&manifest, dir.path());
        let err = verify_package_against_manifest(dir.path(), &manifest)
            .expect_err("a path-bearing WAL segment name must be rejected");
        assert!(format!("{err}").contains("not a plain file name"), "{err}");
    }

    #[test]
    fn plain_file_names_stay_inside_their_parent() {
        assert!(is_plain_file_name("snapshot.db"));
        assert!(!is_plain_file_name(""));
        assert!(!is_plain_file_name("."));
        assert!(!is_plain_file_name(".."));
        assert!(!is_plain_file_name("../escape.db"));
        assert!(!is_plain_file_name("sub/snapshot.db"));
    }

    #[test]
    fn verify_refuses_duplicate_declared_qdrant_collections() {
        let dir = tempfile::tempdir().unwrap();
        let manifest: BackupManifest = serde_json::from_value(serde_json::json!({
            "version": "test",
            "revision": "abc",
            "instance_fingerprint": "fp",
            "namespace": "cogneva",
            "created_at": "2026-01-01T00:00:00Z",
            "qdrant": [
                {"name": "notes", "snapshot": "a.snapshot", "points": 1},
                {"name": "notes", "snapshot": "b.snapshot", "points": 2}
            ]
        }))
        .unwrap();
        let error = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(error.to_string().contains("more than once"), "{error}");
    }

    #[test]
    fn qdrant_collection_names_must_be_safe_path_segments() {
        assert!(valid_qdrant_collection_name("notes_v2"));
        assert!(!valid_qdrant_collection_name("../escape"));
        assert!(!valid_qdrant_collection_name("name?query"));
        assert!(!valid_qdrant_collection_name("name with space"));
        assert!(valid_qdrant_segment("notes_v2-2026.snapshot"));
        assert!(!valid_qdrant_segment("snap?x"));
    }

    #[test]
    fn verify_refuses_duplicate_declared_large_objects() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pg/large_objects")).unwrap();
        std::fs::write(dir.path().join("pg/large_objects/7.bin"), b"abc").unwrap();
        let manifest: BackupManifest = serde_json::from_value(serde_json::json!({
            "version": "test",
            "revision": "abc",
            "instance_fingerprint": "fp",
            "namespace": "cogneva",
            "created_at": "2026-01-01T00:00:00Z",
            "postgres": {
                "tables": [],
                "sequences": 0,
                "large_objects": [
                    {"oid": 7, "bytes": 3},
                    {"oid": 7, "bytes": 3}
                ]
            }
        }))
        .unwrap();
        let error = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(
            error.to_string().contains("declared more than once"),
            "{error}"
        );
    }

    #[test]
    fn verify_refuses_unsafe_declared_table_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("pg")).unwrap();
        std::fs::write(dir.path().join("pg/public.Up.csv"), b"a\n1\n").unwrap();
        let manifest: BackupManifest = serde_json::from_value(serde_json::json!({
            "version": "test",
            "revision": "abc",
            "instance_fingerprint": "fp",
            "namespace": "cogneva",
            "created_at": "2026-01-01T00:00:00Z",
            "postgres": {
                "tables": [{"name": "Up", "rows": 1}],
                "sequences": 0,
                "large_objects": []
            }
        }))
        .unwrap();
        let error = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(error.to_string().contains("unsafe table name"), "{error}");
    }

    #[test]
    fn verify_refuses_duplicate_declared_table_names() {
        let dir = tempfile::tempdir().unwrap();
        let manifest: BackupManifest = serde_json::from_value(serde_json::json!({
            "version": "test",
            "revision": "abc",
            "instance_fingerprint": "fp",
            "namespace": "cogneva",
            "created_at": "2026-01-01T00:00:00Z",
            "postgres": {
                "tables": [{"name": "t", "rows": 0}, {"name": "t", "rows": 0}],
                "sequences": 0,
                "large_objects": []
            }
        }))
        .unwrap();
        let error = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(error.to_string().contains("more than once"), "{error}");
    }

    #[tokio::test]
    async fn restore_refuses_duplicate_artifact_roots_before_writing() {
        let manifest: BackupManifest = serde_json::from_value(serde_json::json!({
            "version": "test",
            "revision": "abc",
            "instance_fingerprint": "fp",
            "namespace": "cogneva",
            "created_at": "2026-01-01T00:00:00Z",
            "artifacts": [
                {"root": "app", "data_dir": "/data/app", "policies_present": false},
                {"root": "app", "data_dir": "/data/app", "policies_present": false}
            ]
        }))
        .unwrap();
        let target = tempfile::tempdir().unwrap();
        let error = restore_artifacts_into(
            Path::new("/tmp/package"),
            &manifest,
            &[("app".to_string(), target.path().to_path_buf())],
        )
        .await
        .expect_err("a duplicated root must be rejected before any restore write");
        assert!(error.to_string().contains("more than once"), "{error}");
    }

    #[tokio::test]
    async fn restore_refuses_missing_targets_before_writing_any_root() {
        let manifest: BackupManifest = serde_json::from_value(serde_json::json!({
            "version": "test",
            "revision": "abc",
            "instance_fingerprint": "fp",
            "namespace": "cogneva",
            "created_at": "2026-01-01T00:00:00Z",
            "artifacts": [
                {"root": "app", "data_dir": "/data/app", "policies_present": false},
                {"root": "evolution", "data_dir": "/data/evo", "policies_present": false}
            ]
        }))
        .unwrap();
        let target = tempfile::tempdir().unwrap();
        let error = restore_artifacts_into(
            Path::new("/tmp/package"),
            &manifest,
            &[("app".to_string(), target.path().to_path_buf())],
        )
        .await
        .expect_err("a missing target must be detected before restoring an earlier root");
        assert!(error.to_string().contains("evolution"), "{error}");
        assert_eq!(
            std::fs::read_dir(target.path()).unwrap().count(),
            0,
            "no root may be written when another root lacks a target"
        );
    }

    #[tokio::test]
    async fn restore_refuses_an_artifact_root_that_escapes_the_package() {
        let target = tempfile::tempdir().unwrap();
        let mut readings = Vec::new();
        let error = restore_artifact_root(
            Path::new("/tmp/package"),
            &ArtifactRootReport {
                root: "../escape".into(),
                ..ArtifactRootReport::default()
            },
            target.path(),
            &mut readings,
        )
        .await
        .expect_err("a manifest root with path segments must be refused");
        assert!(error.to_string().contains("plain path segment"), "{error}");
    }

    #[test]
    fn extra_data_roots_must_name_their_path_and_not_collide() {
        let var = cog_core::env::BACKUP_EXTRA_DATA_ROOTS;
        assert!(parse_extra_data_roots(var, None).unwrap().is_empty());
        assert!(parse_extra_data_roots(var, Some("  ".into()))
            .unwrap()
            .is_empty());
        let roots = parse_extra_data_roots(
            var,
            Some("evolution=/var/lib/cogneva-evolution-data,memory=/var/lib/memory".into()),
        )
        .unwrap();
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].0, "evolution");
        assert_eq!(roots[0].1, PathBuf::from("/var/lib/cogneva-evolution-data"));

        // 坏条目让备份失败，不静默跳过：少一个根而包照样「成功」正是换机后
        // 才发现某份状态从没进过包的形状。
        assert!(parse_extra_data_roots(var, Some("evolution".into())).is_err());
        assert!(parse_extra_data_roots(var, Some("=/var/lib/x".into())).is_err());
        assert!(parse_extra_data_roots(var, Some("app=/var/lib/x".into())).is_err());
        assert!(parse_extra_data_roots(var, Some("a=/x,a=/y".into())).is_err());
        assert!(parse_extra_data_roots(var, Some("../escape=/x".into())).is_err());
        assert!(parse_extra_data_roots(var, Some("a/b=/x".into())).is_err());
        assert!(parse_extra_data_roots(var, Some("./a=/x".into())).is_err());
    }

    /// 只填本节用得到的段：其余段空着，恢复产物层不看它们。
    /// 被杀的那一趟留下的暂存目录要被下一趟收掉；比申报期限年轻的可能是另一趟
    /// 正在写，不许动；包不是暂存。
    ///
    /// 没有这次改动这条会红：旧的 `run_backup` 只建自己的暂存目录，从不看卷上
    /// 还有谁的——2026-11-27 现场 11 个这样的目录占了约 250 GB。
    #[test]
    fn an_abandoned_staging_tree_is_swept_and_a_live_one_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let stale = dir.path().join(format!("{PACKAGE_PREFIX}20261107T031730Z"));
        std::fs::create_dir_all(&stale).unwrap();
        std::fs::File::open(&stale)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(7_200))
            .unwrap();
        let live = dir.path().join(format!("{PACKAGE_PREFIX}20261127T031730Z"));
        std::fs::create_dir_all(&live).unwrap();
        let package = dir
            .path()
            .join(format!("{PACKAGE_PREFIX}20261126T031710Z{PACKAGE_SUFFIX}"));
        std::fs::write(&package, b"package").unwrap();

        let swept = sweep_abandoned_staging(dir.path(), 3_600);
        assert_eq!(swept, 1, "one abandoned tree, exactly");
        assert!(!stale.exists(), "被杀的上一趟留下的暂存树要收掉");
        assert!(
            live.exists(),
            "比申报期限年轻的暂存目录可能是另一趟正在写，不能动"
        );
        assert!(package.exists(), "包不是暂存目录");
    }

    fn manifest_with(artifacts: Vec<ArtifactRootReport>) -> BackupManifest {
        BackupManifest {
            version: "0.1.0".into(),
            revision: "r".into(),
            instance_fingerprint: "fp".into(),
            namespace: "cogneva".into(),
            created_at: "2026-10-19T00:00:00Z".into(),
            secrets_keys: Vec::new(),
            postgres: PostgresReport::default(),
            qdrant: Vec::new(),
            objects: ObjectsReport::default(),
            seaweedfs: None,
            artifacts,
            image: String::new(),
            schema_version: 0,
            lossy_surfaces: Vec::new(),
            segments: Vec::new(),
            max_segment_skew_seconds: 0,
            evolution_bundle: None,
            etcd_snapshot: None,
            postgres_wal: None,
            postgres_basebackup: None,
            control_plane: None,
            rendered_manifests: None,
            git_mirror_lag: None,
        }
    }

    /// 代次判据：包比本二进制新，装回去会缺列——必须拒绝，不是警告。
    #[test]
    fn a_package_from_a_newer_schema_is_refused() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = "abc".into();
        manifest.schema_version = 43;
        let err = check_provenance_against(&manifest, "abc", 42, &RevAcceptance::default())
            .expect_err("更新的 schema 不能装");
        assert!(err.to_string().contains("schema"), "{err}");
    }

    /// 包更旧是正常升级路径：迁移往前跑，不该拦。
    #[test]
    fn an_older_schema_package_is_a_normal_upgrade() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = "abc".into();
        manifest.schema_version = 41;
        check_provenance_against(&manifest, "abc", 42, &RevAcceptance::default()).unwrap();
    }

    /// 同一个 rev 的包直接放行：这是日常恢复，不该要任何额外声明。
    #[test]
    fn a_package_from_the_same_revision_is_accepted() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = "abc".into();
        manifest.schema_version = 42;
        check_provenance_against(&manifest, "abc", 42, &RevAcceptance::default()).unwrap();
    }

    /// 跨代恢复默认拒绝，且错误里要说清怎么显式接受。
    #[test]
    fn a_package_from_another_revision_needs_an_explicit_accept() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = "0000000-not-this-binary".into();
        manifest.schema_version = 42;
        let err = check_provenance_against(&manifest, "abc", 42, &RevAcceptance::default())
            .expect_err("跨代默认要拦");
        assert!(
            err.to_string()
                .contains("COGNEVA_RESTORE_ACCEPT_REV_MISMATCH"),
            "错误里要点名那个开关：{err}"
        );
    }

    #[test]
    fn a_package_without_a_revision_needs_an_explicit_accept() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = String::new();
        manifest.schema_version = 42;
        let err = check_provenance_against(&manifest, "abc", 42, &RevAcceptance::default())
            .expect_err("缺少 rev 不能绕过代次核对");
        assert!(
            err.to_string()
                .contains("COGNEVA_RESTORE_ACCEPT_REV_MISMATCH"),
            "错误里要点名那个开关：{err}"
        );
        let accepted = RevAcceptance {
            explicit: true,
            ..RevAcceptance::default()
        };
        check_provenance_against(&manifest, "abc", 42, &accepted).unwrap();
    }

    /// 包比源码旧是正常的升级路径：脚本在宿主上证明了「包 rev 是本源的祖先」，
    /// 二进制核对证明点名的两个 rev 就是眼前的这一对，放行，不要人再按一次开关。
    #[test]
    fn a_package_from_an_ancestor_revision_is_accepted_without_a_manual_accept() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = "abc".into();
        manifest.schema_version = 42;
        let acceptance = RevAcceptance {
            explicit: false,
            ancestry_package: Some("abc".into()),
            ancestry_source: Some("def".into()),
        };
        check_provenance_against(&manifest, "def", 42, &acceptance).unwrap();
    }

    /// 证明是从另一次恢复上抄来的（rev 与眼前的包或二进制对不上）时不算数。
    #[test]
    fn an_ancestry_proof_for_other_revisions_is_not_a_proof() {
        let mut manifest = manifest_with(Vec::new());
        manifest.revision = "abc".into();
        manifest.schema_version = 42;
        let stale_source = RevAcceptance {
            explicit: false,
            ancestry_package: Some("abc".into()),
            ancestry_source: Some("011".into()),
        };
        assert!(check_provenance_against(&manifest, "def", 42, &stale_source).is_err());
        let wrong_package = RevAcceptance {
            explicit: false,
            ancestry_package: Some("000".into()),
            ancestry_source: Some("def".into()),
        };
        assert!(check_provenance_against(&manifest, "def", 42, &wrong_package).is_err());
    }

    #[test]
    fn equal_mtime_etcd_snapshots_have_a_deterministic_winner() {
        let dir = tempfile::tempdir().unwrap();
        let snapshots = dir.path().join("snapshots");
        std::fs::create_dir_all(&snapshots).unwrap();
        let same = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        for name in ["a-snapshot", "b-snapshot"] {
            let path = snapshots.join(name);
            std::fs::write(&path, name).unwrap();
            filetime_set(&path, same);
        }
        let into = dir.path().join("pkg-etcd");
        let report = copy_etcd_snapshot(Some(&snapshots), &into)
            .unwrap()
            .expect("one snapshot wins deterministically");
        assert_eq!(report.name, "a-snapshot");
    }

    /// The newest snapshot is the recovery point; an absent or empty directory is
    /// "the package does not carry one", never a zero-byte snapshot.
    #[test]
    fn the_etcd_snapshot_taken_is_the_newest_one_and_absence_is_not_zero() {
        let dir = tempfile::tempdir().unwrap();
        let snapshots = dir.path().join("snapshots");
        std::fs::create_dir_all(&snapshots).unwrap();
        let into = dir.path().join("pkg-etcd");

        // No directory configured, and an empty one: both are absence.
        assert!(copy_etcd_snapshot(None, &into).unwrap().is_none());
        assert!(copy_etcd_snapshot(Some(&snapshots), &into)
            .unwrap()
            .is_none());

        let older = snapshots.join("etcd-snapshot-old");
        std::fs::write(&older, b"old").unwrap();
        let newer = snapshots.join("etcd-snapshot-new");
        std::fs::write(&newer, b"newer bytes").unwrap();
        // mtimes decide, not names: set them explicitly so the test does not
        // depend on how fast the two writes happened.
        let old_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        let new_time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(2_000);
        filetime_set(&older, old_time);
        filetime_set(&newer, new_time);

        let report = copy_etcd_snapshot(Some(&snapshots), &into)
            .unwrap()
            .expect("a snapshot should be copied");
        assert_eq!(report.name, "etcd-snapshot-new");
        assert_eq!(report.bytes, b"newer bytes".len() as u64);
        assert_eq!(
            std::fs::read(into.join(&report.name)).unwrap(),
            b"newer bytes"
        );
        assert!(report.digest.starts_with("sha256:"));
    }

    fn filetime_set(path: &Path, at: std::time::SystemTime) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(at))
            .unwrap();
    }

    /// 有损面每一条都要能回答「丢了什么、为什么可丢」；只有名字的条目等于把
    /// 问题留给下一个读包的人。
    #[test]
    fn every_lossy_surface_says_what_is_lost_and_why_it_is_ok() {
        // 两种取值都要说得清：带了就不该再把那一格列成损失，没带才是。
        for bundle_present in [false, true] {
            for objects_absent in [false, true] {
                for etcd_present in [false, true] {
                    let surfaces =
                        lossy_surfaces(bundle_present, objects_absent, etcd_present, true);
                    assert!(!surfaces.is_empty());
                    for s in &surfaces {
                        assert!(!s.name.is_empty());
                        assert!(!s.lost.is_empty(), "{} 没写丢了什么", s.name);
                        assert!(
                            !s.acceptable_because.is_empty(),
                            "{} 没写为什么可丢",
                            s.name
                        );
                    }
                    let named = surfaces.iter().any(|s| s.name == "evolution-bare-repo");
                    assert_eq!(named, !bundle_present, "bundle_present={bundle_present}");
                    let named = surfaces.iter().any(|s| s.name == "objects");
                    assert_eq!(named, objects_absent, "objects_absent={objects_absent}");
                    let named = surfaces.iter().any(|s| s.name == "etcd-snapshot");
                    assert_eq!(named, !etcd_present, "etcd_present={etcd_present}");
                    let named = surfaces.iter().any(|s| s.name == "seaweedfs");
                    assert!(named, "the absent SeaweedFS segment must be named");
                    // 只有「换机后得有人去做」的面是这样；其余都是平台自己长回来，
                    // 收尾那句话只点这一份名单。
                    let mut expected: Vec<&str> = Vec::new();
                    if !bundle_present {
                        expected.push("evolution-bare-repo");
                    }
                    if objects_absent {
                        expected.push("objects");
                    }
                    expected.push("seaweedfs");
                    if !etcd_present {
                        expected.push("etcd-snapshot");
                    }
                    let follow_up: Vec<&str> = surfaces
                        .iter()
                        .filter(|s| s.recovery == SurfaceRecovery::NeedsFollowUp)
                        .map(|s| s.name.as_str())
                        .collect();
                    assert_eq!(
                        follow_up, expected,
                        "bundle_present={bundle_present} objects_absent={objects_absent} \
                         etcd_present={etcd_present}"
                    );
                }
            }
        }
    }

    /// 老包里的有损面没有 `recovery` 这一格。缺省必须读成「要人去看」：没声明过的
    /// 面被判成自己会长回来，就是静默放过——而那正是这张表存在的原因。
    #[test]
    fn a_surface_from_an_older_package_is_not_treated_as_self_rebuilding() {
        let surface: LossySurface = serde_json::from_str(
            r#"{"name":"objects","lost":"对象层","acceptable_because":"按约定找 storage/"}"#,
        )
        .unwrap();
        assert_eq!(surface.recovery, SurfaceRecovery::NeedsFollowUp);
    }

    /// 收尾那句话要按「换机后谁得动手」分开读。全部照列会让它每次都亮（nats / redis /
    /// meilisearch 每次恢复都缺席），一个都不列则「对象层没带」与「什么都带回来了」同形。
    #[test]
    fn the_restore_summary_names_only_the_surfaces_that_need_follow_up() {
        // 老包没有这一格：读出来就是一句完成。
        let mut manifest = sample_manifest();
        manifest.lossy_surfaces.clear();
        assert_eq!(restore_summary(&manifest), "restore complete");

        // 基础那几项（含数据根下不带走的子目录）都自己长回来，外加包带了对象与快照：
        // 收尾不该点名任何东西。
        manifest.lossy_surfaces = lossy_surfaces(true, false, true, false);
        assert!(!manifest.lossy_surfaces.is_empty());
        assert_eq!(restore_summary(&manifest), "restore complete");

        // 没带对象层、没带控制面快照：两样都必须被点名，顺序照清单。
        manifest.lossy_surfaces = lossy_surfaces(true, true, false, true);
        let summary = restore_summary(&manifest);
        let objects = summary
            .find("objects")
            .unwrap_or_else(|| panic!("{summary}"));
        let etcd = summary
            .find("etcd-snapshot")
            .unwrap_or_else(|| panic!("{summary}"));
        assert!(objects < etcd, "{summary}");
        for rebuilt in ["nats", "redis", "meilisearch", "cluster-registry"] {
            assert!(
                !summary.contains(rebuilt),
                "{rebuilt} 自己长回来，不该进收尾：{summary}"
            );
        }
    }

    /// 清单说带了 bundle，包里却没有那一份：核包阶段就要停，别等种的时候才发现。
    #[test]
    fn a_package_that_declares_a_bundle_without_the_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = sample_manifest();
        manifest.evolution_bundle = Some(EvolutionBundleReport {
            bytes: 12,
            refs: 1,
            head: "refs/heads/main".into(),
            commit: "abc".into(),
        });
        write_package_like(&manifest, dir.path());
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("evolution.bundle"), "{err}");

        std::fs::create_dir_all(dir.path().join("git")).unwrap();
        std::fs::write(dir.path().join("git/evolution.bundle"), b"0123456789ab").unwrap();
        verify_package_against_manifest(dir.path(), &manifest).unwrap();

        // 字节数对不上同样是坏：恢复端要靠它确认「种回去的是出包那一份」。
        std::fs::write(dir.path().join("git/evolution.bundle"), b"short").unwrap();
        let err = verify_package_against_manifest(dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("package holds 5"), "{err}");
    }

    /// 打包与种子走一遍真 git：打出来的是完整历史，种进空仓后 ref 与 HEAD 都在；
    /// 再种一次不改变任何东西（可重入的恢复会再跑这一段）。
    #[test]
    fn an_evolution_bundle_round_trips_into_a_fresh_bare_repo() {
        let src = tempfile::tempdir().unwrap();
        let src_path = src.path();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(src_path)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "t"]);
        run(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        std::fs::write(src_path.join("a"), b"a").unwrap();
        run(&["add", "a"]);
        run(&["commit", "-qm", "a", "--", "a"]);
        run(&["branch", "evolution/one"]);
        let head_commit = run(&["rev-parse", "HEAD"]);

        // 备份读到的是进化用的 bare 仓（`/git-remote` 那一卷），不是检出的工作区。
        let bare = tempfile::tempdir().unwrap();
        let clone = std::process::Command::new("git")
            .args(["clone", "-q", "--bare"])
            .arg(src_path)
            .arg(bare.path())
            .output()
            .unwrap();
        assert!(
            clone.status.success(),
            "git clone --bare: {}",
            String::from_utf8_lossy(&clone.stderr)
        );

        let out = tempfile::tempdir().unwrap();
        let report = bundle_evolution(Some(bare.path()), out.path())
            .unwrap()
            .expect("有提交的仓必须打得出 bundle");
        assert!(report.bytes > 0);
        assert_eq!(report.refs, 2, "main 与 evolution/one 两个 ref");
        assert_eq!(report.head, "refs/heads/main");
        assert_eq!(report.commit, head_commit);

        let bundle = out.path().join("evolution.bundle");
        let target = tempfile::tempdir().unwrap();
        seed_evolution_bundle_into(&bundle, &report, target.path()).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(target.path())
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert_eq!(git(&["rev-parse", "refs/heads/main"]), head_commit);
        assert_eq!(git(&["rev-parse", "refs/heads/evolution/one"]), head_commit);
        assert_eq!(git(&["symbolic-ref", "HEAD"]), "refs/heads/main");

        // 第二遍：同一份包再种一次，ref 与 HEAD 原样。
        seed_evolution_bundle_into(&bundle, &report, target.path()).unwrap();
        assert_eq!(git(&["rev-parse", "refs/heads/main"]), head_commit);
        assert_eq!(git(&["symbolic-ref", "HEAD"]), "refs/heads/main");
    }

    /// 包里带着远端跟踪 ref 时，声明数与种进去的数不是一个数：日志里那个收货
    /// 读数必须是后者，否则「种回 N 个 ref」在一份只带了一个远端跟踪 ref 的包上
    /// 也是 N，而目标仓里一个 ref 都没有。
    #[test]
    fn a_bundle_with_a_remote_tracking_ref_says_what_it_seeded_not_what_was_declared() {
        let src = tempfile::tempdir().unwrap();
        let src_path = src.path();
        let run = |dir: &std::path::Path, args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        run(src_path, &["init", "-q"]);
        run(src_path, &["config", "user.email", "t@example.com"]);
        run(src_path, &["config", "user.name", "t"]);
        run(src_path, &["symbolic-ref", "HEAD", "refs/heads/main"]);
        std::fs::write(src_path.join("a"), b"a").unwrap();
        run(src_path, &["add", "a"]);
        run(src_path, &["commit", "-qm", "a", "--", "a"]);
        let head_commit = run(src_path, &["rev-parse", "HEAD"]);

        let bare = tempfile::tempdir().unwrap();
        let clone = std::process::Command::new("git")
            .args(["clone", "-q", "--bare"])
            .arg(src_path)
            .arg(bare.path())
            .output()
            .unwrap();
        assert!(clone.status.success());
        // `bundle create --all` 会把它一起打进去，而种子只种 heads/tags。
        run(
            bare.path(),
            &["update-ref", "refs/remotes/origin/main", &head_commit],
        );

        let out = tempfile::tempdir().unwrap();
        let report = bundle_evolution(Some(bare.path()), out.path())
            .unwrap()
            .expect("有提交的仓必须打得出 bundle");
        assert_eq!(report.refs, 2, "main 与那个远端跟踪 ref 都在清单里");

        let bundle = out.path().join("evolution.bundle");
        let target = tempfile::tempdir().unwrap();
        let counts = seed_evolution_bundle_into(&bundle, &report, target.path()).unwrap();
        assert_eq!(counts.created, 1);
        assert_eq!(counts.outside, 1, "远端跟踪 ref 带了也不种");
        assert_eq!(counts.seeded(), 1, "种进去的是一个 ref，不是清单上的两个");
        let refs = run(target.path(), &["for-each-ref", "--format=%(refname)"]);
        assert_eq!(refs.lines().collect::<Vec<_>>(), vec!["refs/heads/main"]);
    }

    fn manifest_with_segments(segments: Vec<SegmentStamp>, bound: u64) -> BackupManifest {
        let mut manifest = manifest_with(Vec::new());
        manifest.segments = segments;
        manifest.max_segment_skew_seconds = bound;
        manifest
    }

    fn stamps(times: &[(&str, &str)]) -> Vec<SegmentStamp> {
        times
            .iter()
            .map(|(name, at)| SegmentStamp {
                name: name.to_string(),
                at: at.to_string(),
            })
            .collect()
    }

    /// 相隔太久的几段不是「同一份数据」：恢复端要按包自己声明的界拒收。
    #[test]
    fn a_package_whose_segments_are_far_apart_is_refused() {
        let manifest = manifest_with_segments(
            stamps(&[
                ("postgres", "2026-10-19T00:00:00Z"),
                ("objects", "2026-10-19T00:20:00Z"),
            ]),
            300,
        );
        let err = check_segment_skew(&manifest).unwrap_err();
        assert!(err.contains("1200"), "错误里要点出差了多少秒：{err}");
        assert!(err.contains("postgres"), "错误里要点出是哪两段：{err}");
        assert!(err.contains("objects"), "错误里要点出是哪两段：{err}");
    }

    #[test]
    fn a_package_whose_segments_are_close_is_accepted() {
        let manifest = manifest_with_segments(
            stamps(&[
                ("postgres", "2026-10-19T00:00:00Z"),
                ("artifacts", "2026-10-19T00:01:30Z"),
            ]),
            300,
        );
        assert!(check_segment_skew(&manifest).is_ok());
    }

    /// 旧格式没有分段表：当年没声明，不是「相隔 0 秒」——不判，也不拦。
    #[test]
    fn a_package_without_segment_stamps_is_not_judged() {
        let manifest = manifest_with_segments(Vec::new(), 0);
        assert!(check_segment_skew(&manifest).is_ok());
    }

    /// 成对的声明只出现一半，读不出该按什么判：拒绝，不默认给一个界。
    #[test]
    fn a_package_that_declares_segments_without_a_bound_is_refused() {
        let manifest = manifest_with_segments(stamps(&[("postgres", "2026-10-19T00:00:00Z")]), 0);
        assert!(check_segment_skew(&manifest).is_err());
    }

    /// 时刻读不出来＝声明不可读，不能当成「没有偏差」放过去。
    #[test]
    fn a_segment_stamp_that_does_not_parse_is_refused() {
        let manifest = manifest_with_segments(stamps(&[("postgres", "不是时刻")]), 300);
        assert!(check_segment_skew(&manifest).is_err());
    }

    /// 引擎把决策统计写在哪，备份就去哪取——这条接线没有任何东西核过。
    ///
    /// 写方按数据根基拼一条路径落盘，备份方按数据根再拼一条路径取。备份侧取
    /// 文件用的是 `is_file()`：两个名字一旦不一样，它不报错、不告警，只是那一段
    /// 证据整段不进包，而「包里没带」与「本来就没有」在清单上同形——换机之后
    /// 调参证据全丢，谁也不会在备份那一刻知道。所以这里不比对字符串，而是让
    /// 引擎真的写下一次决策，再问备份有没有取到。
    #[tokio::test]
    async fn the_engine_writes_decision_stats_where_the_backup_looks() {
        let data = tempfile::tempdir().unwrap();
        let engine = cog_reflection::MetaLearningEngine::with_durable_state(
            std::sync::Arc::new(cog_reflection::InMemoryRecorder::new()),
            cog_reflection::DecisionStatsSnapshot::new(cog_reflection::decision_stats_path(
                data.path(),
            )),
        )
        .await;
        let group = cog_core::DecisionGroupKey::by_task_type("backup-wiring");
        engine
            .record(
                cog_core::DecisionCategory::PgeMode,
                &group,
                "adopt",
                cog_core::DecisionOutcome::Success,
            )
            .await
            .unwrap();
        let written = cog_reflection::decision_stats_path(data.path());
        assert!(
            written.is_file(),
            "引擎没有落在它自己声明的位置上：{}",
            written.display()
        );

        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("app", data.path(), staging.path())
            .await
            .unwrap();
        assert!(
            report.decision_stats.is_some(),
            "备份没取到引擎刚写下的那份决策统计——它按另一条路径找，而那边 is_file() \
             为假时不报错"
        );
        assert!(
            staging
                .path()
                .join("artifacts/app")
                .join(cog_reflection::DATA_SUBDIR)
                .join(cog_reflection::DECISION_STATS_FILE)
                .is_file(),
            "包的产物层里没有那份统计表"
        );
    }

    /// 进程把策略库建在哪，备份就去哪抄——这条接线同样没有任何东西核过。
    ///
    /// 备份侧判的是 `is_dir()`：两侧的目录名一旦分家，它不报错，只是整棵策略树
    /// 不进包，清单上 `policies_present` 与「这个根本来没有策略库」同形。恢复端
    /// 不会核对一个没被声明的东西，于是换机之后策略链从零开始，而备份那一刻的
    /// 读数全绿。
    #[tokio::test]
    async fn the_store_the_process_builds_is_the_tree_the_backup_copies() {
        let data = tempfile::tempdir().unwrap();
        let store = cog_reflection::PolicyStore::new(cog_reflection::policies_path(data.path()));
        store
            .save_new_version(
                cog_reflection::META_LEARNING_POLICY,
                serde_json::json!({"min_samples": 40}),
                "t",
            )
            .await
            .unwrap();
        let written =
            cog_reflection::policies_path(data.path()).join(cog_reflection::META_LEARNING_POLICY);
        assert!(
            written.is_dir(),
            "策略库没有落在它自己声明的位置上：{}",
            written.display()
        );

        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("app", data.path(), staging.path())
            .await
            .unwrap();
        assert!(
            report.policies_present,
            "备份没找到进程刚建的策略库——它按另一个目录名找，而那边 is_dir() 为假时不报错"
        );
        assert_eq!(
            report.policy_stores.len(),
            1,
            "包里带的策略库条数与盘上不符：{:?}",
            report.policy_stores
        );
        assert!(staging
            .path()
            .join("artifacts/app")
            .join(cog_reflection::POLICIES_SUBDIR)
            .is_dir());
    }

    #[tokio::test]
    async fn the_workspace_the_editor_serves_is_the_workspace_the_backup_carries() {
        let data = tempfile::tempdir().unwrap();
        // 源树按编辑器那一侧的取法建：工作区根在部署里可能被
        // `COGNEVA_WORKSPACE_ROOT` 挪走，备份要跟着挪，不能自己拼一个目录名。
        let user = cog_gateway::ide::workspace_root(data.path())
            .join("6f1c2a44-0000-0000-0000-000000000001");
        std::fs::create_dir_all(&user).unwrap();
        std::fs::write(user.join("draft.md"), b"hi").unwrap();

        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("app", data.path(), staging.path())
            .await
            .unwrap();
        let workspace = report.workspace.expect(
            "备份没取到编辑器正在用的那棵树：它按另一个目录找，而那边 is_dir() 为假时不报错，\
             包照样生成、清单里也没有这一项",
        );
        assert_eq!(workspace.files, 1, "包里的工作区文件数与源树不符");
        assert!(
            staging
                .path()
                .join("artifacts/app")
                .join(cog_gateway::ide::WORKSPACE_SUBDIR)
                .join("6f1c2a44-0000-0000-0000-000000000001/draft.md")
                .is_file(),
            "包的产物层里没有那份草稿"
        );
    }

    /// 恢复侧要真的把产物层写回去：只把包放进目录不算恢复。
    #[tokio::test]
    async fn restore_writes_back_policies_and_decision_stats() {
        let pkg = tempfile::tempdir().unwrap();
        let source = pkg.path().join("artifacts/evolution");
        let live = tempfile::tempdir().unwrap();
        let data = live.path().join("data");
        let store = cog_reflection::PolicyStore::new(data.join("policies"));
        store
            .save_new_version(
                "meta_learning.mode",
                serde_json::json!({"min_samples": 40}),
                "t",
            )
            .await
            .unwrap();
        std::fs::create_dir_all(data.join("meta_learning")).unwrap();
        std::fs::write(
            data.join("meta_learning/decision_stats.json"),
            serde_json::json!({"version": 1, "groups": [{"counts": {"a": [3, 2]}}]}).to_string(),
        )
        .unwrap();
        std::fs::write(
            data.join("policies/meta_learning.mode/000002.json.tmp"),
            "{}",
        )
        .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", &data, staging.path())
            .await
            .unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/evolution"), &source).unwrap();
        let manifest = manifest_with(vec![report]);

        // 目标根一开始是空的：写回这件事本身就是被测对象。
        let target = tempfile::tempdir().unwrap();
        let readings = restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("evolution".to_string(), target.path().to_path_buf())],
        )
        .await
        .unwrap();

        assert_eq!(readings.len(), 2, "每个库一行、每份统计一行：{readings:?}");
        let restored = cog_reflection::PolicyStore::new(target.path().join("policies"));
        assert!(restored.verify_chain("meta_learning.mode").await.unwrap());
        assert!(target
            .path()
            .join("policies/meta_learning.mode/ACTIVE")
            .exists());
        assert!(target
            .path()
            .join("meta_learning/decision_stats.json")
            .exists());
        assert!(
            !target
                .path()
                .join("policies/meta_learning.mode/000002.json.tmp")
                .exists(),
            "暂存目录不能变成正式目录里的一部分"
        );
        assert!(
            std::fs::read_dir(target.path()).unwrap().all(|e| !e
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".restore-")),
            "暂存目录用完要删掉"
        );
    }

    /// 编辑器工作区是数据根下唯一没有第二条重建路径的子树：用户在编辑器里新建的
    /// 文件只有这一份。它没有进包时，备份照样绿、恢复演练照样绿，换机后那棵树
    /// 就静默没了——所以这里从「数据根里的文件」一路测到「恢复端写回去的那一份」。
    #[tokio::test]
    async fn the_editor_workspace_travels_in_the_package_and_comes_back_whole() {
        let pkg = tempfile::tempdir().unwrap();
        let live = tempfile::tempdir().unwrap();
        let data = live.path().join("data");
        let user = data.join("workspace/6f1c2a44-0000-0000-0000-000000000001");
        std::fs::create_dir_all(user.join("notes")).unwrap();
        std::fs::write(user.join("notes/todo.md"), "# 待办\n\n- 一件\n").unwrap();
        std::fs::write(user.join("scratch.txt"), "草稿").unwrap();

        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("app", &data, staging.path())
            .await
            .unwrap();
        let workspace = report
            .workspace
            .as_ref()
            .expect("数据根里有 workspace/ 时清单必须声明它");
        assert_eq!(workspace.files, 2);
        assert_eq!(
            workspace.bytes,
            "# 待办\n\n- 一件\n".len() as u64 + "草稿".len() as u64
        );

        let source = pkg.path().join("artifacts/app");
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/app"), &source).unwrap();
        let manifest = manifest_with(vec![report]);

        let target = tempfile::tempdir().unwrap();
        let readings = restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("app".to_string(), target.path().to_path_buf())],
        )
        .await
        .unwrap();

        assert!(
            readings.iter().any(|line| line.contains("工作区")),
            "恢复读数里要点出工作区这一份：{readings:?}"
        );
        assert_eq!(
            std::fs::read_to_string(
                target
                    .path()
                    .join("workspace/6f1c2a44-0000-0000-0000-000000000001/notes/todo.md")
            )
            .unwrap(),
            "# 待办\n\n- 一件\n"
        );
        assert_eq!(
            std::fs::read_to_string(
                target
                    .path()
                    .join("workspace/6f1c2a44-0000-0000-0000-000000000001/scratch.txt")
            )
            .unwrap(),
            "草稿"
        );
    }

    /// 清单说这个根有工作区、包里却没有那一棵树：恢复必须停，而不是写回一个空
    /// 目录——空目录与「用户什么都没写」在盘上长得一模一样。
    #[tokio::test]
    async fn a_package_that_declares_a_workspace_without_the_tree_is_refused() {
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join("artifacts/app")).unwrap();
        let manifest = manifest_with(vec![ArtifactRootReport {
            root: "app".to_string(),
            data_dir: "/var/lib/cogneva-data".to_string(),
            workspace: Some(WorkspaceReport { files: 1, bytes: 4 }),
            ..Default::default()
        }]);
        let target = tempfile::tempdir().unwrap();
        let err = restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("app".to_string(), target.path().to_path_buf())],
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("workspace"),
            "错误里要点出缺的是哪一段：{err}"
        );
    }

    /// 写回成功与「新进程加载了这一份」不是同一件事：恢复端要把包里的版本与证据
    /// 规模留在数据根里，新进程开机时才有可对的标准。
    #[tokio::test]
    async fn restore_leaves_the_new_process_something_to_check_against() {
        let pkg = tempfile::tempdir().unwrap();
        let source = pkg.path().join("artifacts/evolution");
        let live = tempfile::tempdir().unwrap();
        let data = live.path().join("data");
        let store = cog_reflection::PolicyStore::new(data.join("policies"));
        store
            .save_new_version(
                "meta_learning.mode",
                serde_json::json!({"min_samples": 40}),
                "t",
            )
            .await
            .unwrap();
        std::fs::create_dir_all(data.join("meta_learning")).unwrap();
        std::fs::write(
            data.join("meta_learning/decision_stats.json"),
            serde_json::json!({"version": 1, "groups": [{"counts": {"a": [3, 2]}}]}).to_string(),
        )
        .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", &data, staging.path())
            .await
            .unwrap();
        let declared_store = report.policy_stores[0].clone();
        let declared_trials = report.decision_stats.as_ref().unwrap().trials;
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/evolution"), &source).unwrap();
        let manifest = manifest_with(vec![report]);

        let target = tempfile::tempdir().unwrap();
        restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("evolution".to_string(), target.path().to_path_buf())],
        )
        .await
        .unwrap();

        let path = cog_reflection::RestoreExpectation::path_in(target.path());
        let raw = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("恢复端没有留下交接单 {}：{e}", path.display()));
        let expectation: cog_reflection::RestoreExpectation = serde_json::from_slice(&raw).unwrap();
        assert_eq!(expectation.package_created_at, manifest.created_at);
        assert_eq!(expectation.package_revision, manifest.revision);
        assert_eq!(expectation.policy_stores.len(), 1);
        assert_eq!(expectation.policy_stores[0].name, declared_store.name);
        assert_eq!(
            expectation.policy_stores[0].active_version, declared_store.active_version,
            "单子上的版本必须就是包里声明的那个，不能另算一个"
        );
        assert_eq!(
            expectation.decision_trials,
            Some(declared_trials),
            "证据规模也要留下，否则「少了」这件事在进程侧没有标准"
        );
    }

    /// 包里这一根什么都没带：没有可对的对象，不该留一张空单子让新进程去核对。
    #[tokio::test]
    async fn a_root_that_carries_nothing_leaves_no_hand_over() {
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join("artifacts/app")).unwrap();
        let manifest = manifest_with(vec![ArtifactRootReport {
            root: "app".into(),
            data_dir: "/var/lib/cogneva".into(),
            policies_present: false,
            policy_stores: Vec::new(),
            decision_stats: None,
            workspace: None,
            workspace_checked: true,
        }]);
        let target = tempfile::tempdir().unwrap();
        restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("app".to_string(), target.path().to_path_buf())],
        )
        .await
        .unwrap();
        assert!(!cog_reflection::RestoreExpectation::path_in(target.path()).exists());
    }

    /// 演练的往返面：包里的统计写回一个空根之后，写者还得能接着往里记，且原有
    /// 历史原样留着。只验「包里那份读得回」的演练，对这件事是瞎的。
    #[tokio::test]
    async fn decision_roundtrip_writes_back_a_tree_the_engine_keeps_using() {
        let pkg = tempfile::tempdir().unwrap();
        let source = pkg.path().join("artifacts/evolution");
        let data = tempfile::tempdir().unwrap();
        let store = cog_reflection::PolicyStore::new(data.path().join("policies"));
        store
            .save_new_version(
                "meta_learning.mode",
                serde_json::json!({"min_samples": 40}),
                "t",
            )
            .await
            .unwrap();
        std::fs::create_dir_all(data.path().join("meta_learning")).unwrap();
        std::fs::write(
            data.path().join("meta_learning/decision_stats.json"),
            serde_json::json!({
                "version": 1,
                "groups": [{"category": "pge_mode", "key": "bugfix", "counts": {"pipeline": [7, 5]}}]
            })
            .to_string(),
        )
        .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", data.path(), staging.path())
            .await
            .unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/evolution"), &source).unwrap();
        let manifest = manifest_with(vec![report]);

        let line = decision_roundtrip(pkg.path(), &manifest).await.unwrap();
        assert!(line.contains("decision_roundtrip=ok"), "{line}");
        assert!(
            line.contains("历史试验数=7"),
            "读数要带上原有的试验数，否则「原样留住」无从核对：{line}"
        );
    }

    /// 反例：读得回但引擎不认识的统计（少了 category/key 的老形状）。按「组数与
    /// 试验数」数得过去，可写者拿到它只能从空开始——往返必须判红。
    #[tokio::test]
    async fn decision_roundtrip_refuses_stats_the_engine_cannot_load() {
        let pkg = tempfile::tempdir().unwrap();
        let source = pkg.path().join("artifacts/evolution");
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(data.path().join("meta_learning")).unwrap();
        std::fs::write(
            data.path().join("meta_learning/decision_stats.json"),
            serde_json::json!({"version": 1, "groups": [{"counts": {"a": [3, 2]}}]}).to_string(),
        )
        .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", data.path(), staging.path())
            .await
            .unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/evolution"), &source).unwrap();
        let manifest = manifest_with(vec![report]);

        let err = decision_roundtrip(pkg.path(), &manifest).await.unwrap_err();
        assert!(
            err.to_string().contains("原有历史没有原样留住"),
            "要把「写者读不回来」点出来：{err}"
        );
    }

    /// 包里有清单没声明的库：不许静默写进去。没有声明就没有可比的对象，
    /// 写进去等于让恢复端替备份端补一条它从没做过的判断。
    #[tokio::test]
    async fn a_store_the_manifest_does_not_declare_blocks_the_restore() {
        let pkg = tempfile::tempdir().unwrap();
        let source = pkg.path().join("artifacts/evolution");
        let source_data = tempfile::tempdir().unwrap();
        let store = cog_reflection::PolicyStore::new(source_data.path().join("policies"));
        store
            .save_new_version("meta_learning.mode", serde_json::json!({"n": 1}), "t")
            .await
            .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", source_data.path(), staging.path())
            .await
            .unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/evolution"), &source).unwrap();
        // 清单之后又冒出来一个库：备份端没读过它，恢复端不能替它签字。
        std::fs::create_dir_all(source.join("policies/surprise.mode")).unwrap();

        let target = tempfile::tempdir().unwrap();
        let err = restore_artifacts_into(
            pkg.path(),
            &manifest_with(vec![report]),
            &[("evolution".to_string(), target.path().to_path_buf())],
        )
        .await
        .expect_err("多出来的库没有声明");
        assert!(err.to_string().contains("策略库"), "{err}");
    }

    /// 包里的 ACTIVE 指不到版本时，恢复必须失败，且**不能**把现网那份覆盖掉。
    #[tokio::test]
    async fn a_broken_package_leaves_the_live_store_untouched() {
        let pkg = tempfile::tempdir().unwrap();
        let source = pkg.path().join("artifacts/evolution");
        let source_data = tempfile::tempdir().unwrap();
        let store = cog_reflection::PolicyStore::new(source_data.path().join("policies"));
        store
            .save_new_version("meta_learning.mode", serde_json::json!({"n": 1}), "t")
            .await
            .unwrap();
        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", source_data.path(), staging.path())
            .await
            .unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::rename(staging.path().join("artifacts/evolution"), &source).unwrap();

        // 现场：包已经解开了，但 ACTIVE 指向一个没有的版本。
        std::fs::write(source.join("policies/meta_learning.mode/ACTIVE"), "9").unwrap();

        let manifest = manifest_with(vec![report]);

        let target = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(target.path().join("policies/meta_learning.mode")).unwrap();
        std::fs::write(
            target.path().join("policies/meta_learning.mode/ACTIVE"),
            "keep me",
        )
        .unwrap();

        let err = restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("evolution".to_string(), target.path().to_path_buf())],
        )
        .await
        .expect_err("ACTIVE 指向不存在的版本不能恢复成功");
        assert!(
            err.to_string().contains("ACTIVE"),
            "要点名缺的是 ACTIVE：{err}"
        );
        assert_eq!(
            std::fs::read_to_string(target.path().join("policies/meta_learning.mode/ACTIVE"))
                .unwrap(),
            "keep me",
            "验不过的包不许动现网那一份"
        );
    }

    /// 包里有一个根、恢复端给不出目标路径：整次失败，不静默少写一个根。
    #[tokio::test]
    async fn a_packaged_root_without_a_target_path_fails_the_restore() {
        let pkg = tempfile::tempdir().unwrap();
        let manifest = manifest_with(vec![ArtifactRootReport {
            root: "evolution".into(),
            data_dir: "/var/lib/cogneva-evolution-data".into(),
            policies_present: false,
            policy_stores: Vec::new(),
            decision_stats: None,
            workspace: None,
            workspace_checked: true,
        }]);
        let err = restore_artifacts_into(
            pkg.path(),
            &manifest,
            &[("app".to_string(), pkg.path().join("data"))],
        )
        .await
        .expect_err("包里的根必须有目标路径");
        assert!(err.to_string().contains("COGNEVA_RESTORE_EXTRA_DATA_ROOTS"));
    }

    /// 包只收持久件：版本 JSON 与 ACTIVE，写到一半的 `.tmp` 不进包；读回的数
    /// 要与文件一致，否则演练没有可比的对象。
    #[tokio::test]
    async fn artifacts_carry_versions_and_decision_stats_but_not_tmp_files() {
        let root = tempfile::tempdir().unwrap();
        let data = root.path().join("data");
        let store = data.join("policies").join("meta_learning.mode");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(
            store.join("000001.json"),
            serde_json::json!({
                "name": "meta_learning.mode",
                "version": 1,
                "payload": {"min_samples": 40},
                "parent_hash": "genesis",
                "hash": "abc",
                "created_at": "2026-10-19T00:00:00Z",
                "reason": "test"
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(store.join("ACTIVE"), "1").unwrap();
        std::fs::write(store.join("000002.json.tmp"), "{}").unwrap();
        std::fs::create_dir_all(data.join("meta_learning")).unwrap();
        std::fs::write(
            data.join("meta_learning/decision_stats.json"),
            serde_json::json!({"version": 1, "groups": [{"counts": {"a": [3, 2]}}]}).to_string(),
        )
        .unwrap();

        let staging = tempfile::tempdir().unwrap();
        let report = collect_artifact_root("evolution", &data, staging.path())
            .await
            .unwrap();
        assert_eq!(report.root, "evolution");
        assert!(report.policies_present);
        assert_eq!(report.policy_stores.len(), 1);
        let policies = &report.policy_stores[0];
        assert_eq!(policies.versions, 1);
        assert_eq!(policies.head_version, 1);
        assert_eq!(policies.head_hash, "abc");
        assert_eq!(policies.active_version, 1);
        assert!(policies.problem.is_none());
        let stats = report.decision_stats.as_ref().unwrap();
        assert_eq!(stats.groups, 1);
        assert_eq!(stats.trials, 3);

        let copied = staging
            .path()
            .join("artifacts/evolution/policies/meta_learning.mode");
        assert!(copied.join("000001.json").exists());
        assert!(copied.join("ACTIVE").exists());
        assert!(
            !copied.join("000002.json.tmp").exists(),
            "写到一半的临时文件不是版本"
        );
    }

    /// 演练读回：链、head、active 都要与清单对上；删掉 ACTIVE 必须翻红，
    /// 而不是「文件都解开了所以算恢复」。
    #[tokio::test]
    async fn artifact_readback_fails_when_active_disappears() {
        let root = tempfile::tempdir().unwrap();
        let policies = root.path().join("policies");
        let store = cog_reflection::PolicyStore::new(&policies);
        store
            .save_new_version(
                "meta_learning.mode",
                serde_json::json!({"min_samples": 40}),
                "t",
            )
            .await
            .unwrap();
        let report = describe_policy_stores(&policies).await.unwrap();
        let reported = &report[0];
        assert!(verify_one_store(&store, "evolution", reported)
            .await
            .is_ok());

        std::fs::remove_file(policies.join("meta_learning.mode").join("ACTIVE")).unwrap();
        let err = verify_one_store(&store, "evolution", reported)
            .await
            .expect_err("ACTIVE 没了不能读成恢复成功");
        assert!(err.contains("ACTIVE"), "错误要点名缺的是 ACTIVE：{err}");
    }

    // ------------------------------------------------------------------
    // Decision stats exported from the table
    // ------------------------------------------------------------------

    fn table_cell(
        category: &str,
        key: &str,
        decision: &str,
        a: i64,
        s: i64,
    ) -> cog_core::DecisionStatCell {
        cog_core::DecisionStatCell {
            category: category.to_string(),
            group_key: key.to_string(),
            decision: decision.to_string(),
            attempts: a,
            successes: s,
        }
    }

    fn exported(body: &str) -> serde_json::Value {
        serde_json::from_str(body).expect("the export is JSON")
    }

    /// The file on the volume can be older than the table: the table is the
    /// author, so where both describe a cell the table's count wins.
    #[test]
    fn the_export_takes_the_tables_count_where_the_file_is_behind() {
        let file = r#"{"version":1,"groups":[{"category":"pge_mode","key":"bugfix","counts":{"pipeline":[3,2]}}]}"#;
        let body = merge_decision_stats(
            Some(file),
            &[table_cell("pge_mode", "bugfix", "pipeline", 9, 7)],
        )
        .expect("a row on either side is enough to export");
        let doc = exported(&body);
        assert_eq!(
            doc["groups"][0]["counts"]["pipeline"],
            serde_json::json!([9, 7])
        );
        assert_eq!(decision_stats_counts(&body).unwrap(), (1, 9));
    }

    /// The other direction matters just as much: evidence the table has not
    /// been raised to yet (recorded while the database was down) must not be
    /// dropped by an export that only looked at the table.
    #[test]
    fn the_export_keeps_a_file_count_the_table_has_not_caught_up_to() {
        let file = r#"{"version":1,"groups":[{"category":"pge_mode","key":"bugfix","counts":{"pipeline":[12,9],"roundtable":[4,1]}}]}"#;
        let body = merge_decision_stats(
            Some(file),
            &[table_cell("pge_mode", "bugfix", "pipeline", 5, 4)],
        )
        .expect("the file alone is enough");
        let doc = exported(&body);
        assert_eq!(
            doc["groups"][0]["counts"]["pipeline"],
            serde_json::json!([12, 9])
        );
        assert_eq!(
            doc["groups"][0]["counts"]["roundtable"],
            serde_json::json!([4, 1])
        );
        assert_eq!(decision_stats_counts(&body).unwrap(), (1, 16));
    }

    /// A group only the table knows has to appear, and the export stays sorted
    /// so that the same evidence always produces the same bytes.
    #[test]
    fn the_export_adds_groups_from_both_sides_deterministically() {
        let file = r#"{"version":1,"groups":[{"category":"pge_mode","key":"feature","counts":{"pipeline":[2,1]}}]}"#;
        let cells = [
            table_cell("pge_mode", "bugfix", "pipeline", 6, 5),
            table_cell("pge_mode", "feature", "pipeline", 1, 0),
        ];
        let first = merge_decision_stats(Some(file), &cells).expect("both sides have evidence");
        let second = merge_decision_stats(Some(file), &cells).expect("same input");
        assert_eq!(first, second, "the export must not depend on hash order");
        let doc = exported(&first);
        assert_eq!(doc["groups"].as_array().unwrap().len(), 2);
        assert_eq!(decision_stats_counts(&first).unwrap(), (2, 8));
    }

    #[test]
    fn malformed_decision_stats_counts_are_an_error_not_zero() {
        let body = r#"{"version":1,"groups":[{"category":"pge_mode","key":"bugfix","counts":{"pipeline":"bad"}}]}"#;
        assert!(decision_stats_counts(body).is_err());
    }

    /// Nothing on either side is not an empty export: the package leaves the
    /// file out and the manifest records no decision-stats reading, rather than
    /// claiming a section that has nothing in it.
    #[test]
    fn nothing_anywhere_exports_nothing() {
        assert!(merge_decision_stats(None, &[]).is_none());
        assert!(merge_decision_stats(Some("not json"), &[]).is_none());
        assert!(merge_decision_stats(Some(r#"{"version":1,"groups":[]}"#), &[]).is_none());
    }

    /// A single unreadable cell is skipped, not fatal: one bad pair must not
    /// cost the whole export the evidence that is still readable.
    #[test]
    fn a_broken_cell_does_not_take_the_rest_of_the_export_with_it() {
        let file = r#"{"version":1,"groups":[{"category":"pge_mode","key":"bugfix","counts":{"pipeline":[4,3],"broken":"nope"}}]}"#;
        let body = merge_decision_stats(Some(file), &[]).expect("the readable cell still exports");
        let doc = exported(&body);
        assert_eq!(
            doc["groups"][0]["counts"]["pipeline"],
            serde_json::json!([4, 3])
        );
        assert!(doc["groups"][0]["counts"].get("broken").is_none());
    }

    /// 只会说 Qdrant 快照接口那几句话的端点：建快照、下载、删快照，外加一个集合
    /// 信息——最后这句的正文由用例给，要测的正是「数不出来」与「0 个点」分不分得开。
    async fn serve_qdrant(info: &'static str) -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut head = Vec::new();
                    let mut chunk = [0u8; 512];
                    loop {
                        match socket.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => head.extend_from_slice(&chunk[..n]),
                        }
                        if head.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    let request = String::from_utf8_lossy(&head);
                    let line = request.lines().next().unwrap_or_default();
                    let body = if line.starts_with("POST ") {
                        r#"{"result":{"name":"c1.snap"}}"#
                    } else if line.starts_with("GET ") && line.contains("/snapshots/") {
                        "snapshot-bytes"
                    } else if line.starts_with("DELETE ") {
                        r#"{"result":true}"#
                    } else {
                        info
                    };
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    cog_core::ignore_lost!(socket.write_all(response.as_bytes()).await);
                    cog_core::ignore_lost!(socket.shutdown().await);
                });
            }
        });
        (format!("http://{addr}"), handle)
    }

    /// 收一条 warn 的消息正文：这一格读不到时，屏幕上是哪句话。
    #[derive(Clone, Default)]
    struct WarnText(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    struct MessageField(String);

    impl tracing::field::Visit for MessageField {
        fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for WarnText {
        fn on_event(
            &self,
            event: &tracing::Event<'_>,
            _ctx: tracing_subscriber::layer::Context<'_, S>,
        ) {
            if *event.metadata().level() != tracing::Level::WARN {
                return;
            }
            let mut field = MessageField(String::new());
            event.record(&mut field);
            self.0.lock().unwrap().push(field.0);
        }
    }

    /// 集合信息里没有 `points_count`：快照仍然是一份好快照（包不该为这一格丢掉），
    /// 但清单里这一格必须记作「数不出来」，而且在屏幕上说得出是哪一件没读到。
    ///
    /// 没有这一条，`unwrap_or(0)` 会把「没读到」写成「这个集合是空的」——读这份包
    /// 覆盖了什么的人，会以为向量层本来就没有数据。
    #[test]
    fn a_collection_whose_point_count_could_not_be_read_is_not_recorded_as_empty() {
        use tracing_subscriber::layer::SubscriberExt as _;
        let warns = WarnText::default();
        let captured = warns.clone();
        let subscriber = tracing_subscriber::registry().with(warns);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let report = tracing::subscriber::with_default(subscriber, || {
            runtime.block_on(async {
                let (base, server) = serve_qdrant(r#"{"result":{"status":"green"}}"#).await;
                let dir = tempfile::tempdir().unwrap();
                let qdrant = QdrantHttp::new(&base).unwrap();
                let report = qdrant
                    .snapshot_collection("c1", dir.path())
                    .await
                    .expect("快照本身是好的，数不出来只影响那一格");
                assert!(
                    dir.path().join("c1.snapshot").exists(),
                    "快照已经下下来了，不该因为点数没读到就丢掉"
                );
                server.abort();
                report
            })
        });
        assert_eq!(report.points, None, "读不到的点数不许折成 0");
        let said = captured.0.lock().unwrap().clone();
        assert!(
            said.iter().any(|m| m.contains("点数没读到")),
            "数不出来这件事没有在日志里说出名字：{said:?}"
        );
    }

    /// 反例：0 个点是量到的读数，不是「量不到」。一个永远记 `None` 的「修法」
    /// 也必须在这里红，否则这条改动把一次真空集合读成了读不到。
    #[tokio::test]
    async fn an_empty_collection_is_still_counted_as_zero() {
        let (base, server) = serve_qdrant(r#"{"result":{"points_count":0}}"#).await;
        let dir = tempfile::tempdir().unwrap();
        let qdrant = QdrantHttp::new(&base).unwrap();
        let report = qdrant.snapshot_collection("c1", dir.path()).await.unwrap();
        assert_eq!(report.points, Some(0));
        server.abort();
    }

    /// 集合清单读不到：答了 200 却没有 `result.collections`，这一趟备份必须停下，
    /// 而不是打出一个「qdrant 是空的」的包——清单会把这句话抄进这一跑的账里，读的人
    /// 会以为这个部署没有向量数据，而真相是它一份都没备到。
    ///
    /// 没有这一条，`unwrap_or_default()` 会把「没问到」写成「一个集合都没有」。
    #[tokio::test]
    async fn a_collection_list_nobody_could_read_refuses_the_backup() {
        let (base, server) = serve_qdrant(r#"{"result":{"status":"green"}}"#).await;
        let qdrant = QdrantHttp::new(&base).unwrap();
        let error = qdrant
            .collection_names()
            .await
            .expect_err("没有 result.collections 不是「没有集合」");
        assert!(error.to_string().contains("result.collections"), "{error}");
        server.abort();
    }

    /// 条目没有名字：丢掉它，包里就少一整个集合，而清单还写着这份包覆盖了什么。
    #[tokio::test]
    async fn a_collection_entry_without_a_name_refuses_the_backup() {
        let (base, server) =
            serve_qdrant(r#"{"result":{"collections":[{"name":"kept"},{"id":7}]}}"#).await;
        let qdrant = QdrantHttp::new(&base).unwrap();
        let error = qdrant
            .collection_names()
            .await
            .expect_err("没有名字的条目不是一个能快照的集合");
        assert!(error.to_string().contains("has no name"), "{error}");
        server.abort();
    }

    /// 反例：真的一个集合都没有时备份照常跑。一个永远报错的「修法」也必须在这里红，
    /// 否则这条改动让任何部署都备不成份。
    #[tokio::test]
    async fn a_deployment_with_no_collections_still_backs_up() {
        let (base, server) = serve_qdrant(r#"{"result":{"collections":[]}}"#).await;
        let qdrant = QdrantHttp::new(&base).unwrap();
        let names = qdrant.collection_names().await.unwrap();
        assert!(names.is_empty(), "{names:?}");
        server.abort();
    }

    /// 顺序按服务端给的来：清单里排出来的是同一份，读的人按它对账。
    #[tokio::test]
    async fn the_collection_list_keeps_the_servers_order() {
        let (base, server) =
            serve_qdrant(r#"{"result":{"collections":[{"name":"beta"},{"name":"alpha"}]}}"#).await;
        let qdrant = QdrantHttp::new(&base).unwrap();
        let names = qdrant.collection_names().await.unwrap();
        assert_eq!(names, vec!["beta".to_string(), "alpha".to_string()]);
        server.abort();
    }
    /// 空库的演练照常；非空且没有显式接受时点名将被覆盖的表与行数。
    #[test]
    fn a_restore_over_filled_tables_is_refused_until_accepted() {
        let counts = vec![("alerts".to_string(), 3), ("nothing".to_string(), 0)];
        let refusal = overwrite_refusal(&counts, false).expect("非空目标必须拒绝");
        assert!(refusal.contains("alerts (3)"), "{refusal}");
        assert!(!refusal.contains("nothing"), "空表不该被点名：{refusal}");
        assert!(overwrite_refusal(&counts, true).is_none());
        assert!(overwrite_refusal(&[("nothing".to_string(), 0)], false).is_none());
    }

    fn complete_lossless_manifest() -> BackupManifest {
        let mut manifest = sample_manifest();
        manifest.artifacts = vec![ArtifactRootReport {
            root: "app".into(),
            data_dir: "/var/lib/cogneva-data".into(),
            policies_present: false,
            workspace: Some(WorkspaceReport { files: 1, bytes: 4 }),
            workspace_checked: true,
            ..Default::default()
        }];
        manifest.evolution_bundle = Some(EvolutionBundleReport {
            bytes: 12,
            refs: 1,
            head: "refs/heads/main".into(),
            commit: "abc".into(),
        });
        manifest.etcd_snapshot = Some(EtcdSnapshotReport {
            name: "snapshot.db".into(),
            bytes: 8,
            digest: String::new(),
        });
        manifest.rendered_manifests = Some(RenderedManifestReport {
            bytes: 1,
            sha256: String::new(),
        });
        manifest.lossy_surfaces = lossy_surfaces(true, false, true, false);
        manifest
    }

    fn materialize_complete_package(manifest: &mut BackupManifest, dir: &Path) {
        write_package_like(manifest, dir);
        let body = "a,b\n1,2\n3,4\n".as_bytes();
        std::fs::create_dir_all(dir.join("git")).unwrap();
        std::fs::write(dir.join("git/evolution.bundle"), b"0123456789ab").unwrap();
        std::fs::create_dir_all(dir.join("etcd")).unwrap();
        let etcd = b"etcddata";
        std::fs::write(dir.join("etcd/snapshot.db"), etcd).unwrap();
        manifest.etcd_snapshot = Some(EtcdSnapshotReport {
            name: "snapshot.db".into(),
            bytes: etcd.len() as u64,
            digest: package_digest(&dir.join("etcd/snapshot.db")).unwrap(),
        });
        std::fs::create_dir_all(dir.join("render")).unwrap();
        std::fs::write(dir.join("render/manifests.yaml"), b"apiVersion: v1\n").unwrap();
        manifest.rendered_manifests = Some(RenderedManifestReport {
            bytes: b"apiVersion: v1\n".len() as u64,
            sha256: package_digest(&dir.join("render/manifests.yaml"))
                .unwrap()
                .strip_prefix("sha256:")
                .unwrap()
                .to_string(),
        });
        std::fs::create_dir_all(dir.join("artifacts/app/workspace")).unwrap();
        std::fs::write(dir.join("artifacts/app/workspace/w.txt"), b"work").unwrap();
        let _ = body;
        std::fs::write(dir.join("manifest.json"), manifest_for(manifest)).unwrap();
    }

    /// A23: 缺任何不可重建权威面都拒绝无损恢复；只有显式 allow_lossy 才继续。
    #[test]
    fn a_package_missing_an_authoritative_surface_is_refused() {
        let mut manifest = complete_lossless_manifest();
        assert!(
            authoritative_surface_gaps(&manifest).is_empty(),
            "{:?}",
            authoritative_surface_gaps(&manifest)
        );
        assert!(lossless_restore_refusal(&manifest, false).is_none());

        // Missing each authority is named and refused by default.
        for (remove, label) in [
            ("objects", "objects"),
            ("workspace", "workspace"),
            ("evolution", "evolution-bare-repo"),
            ("etcd", "etcd-snapshot"),
            ("rendered", "rendered-manifests"),
            ("postgres", "postgres"),
            ("qdrant", "qdrant"),
        ] {
            let mut broken = manifest.clone();
            match remove {
                "objects" => broken.objects = ObjectsReport::default(),
                "workspace" => {
                    broken.artifacts[0].workspace = None;
                    broken.artifacts[0].workspace_checked = false;
                }
                "evolution" => broken.evolution_bundle = None,
                "etcd" => broken.etcd_snapshot = None,
                "rendered" => broken.rendered_manifests = None,
                "postgres" => broken.postgres = PostgresReport::default(),
                "qdrant" => broken.qdrant.clear(),
                _ => unreachable!(),
            }
            let gaps = authoritative_surface_gaps(&broken);
            assert!(
                gaps.iter().any(|g| g.contains(label)),
                "remove={remove}: gaps={gaps:?}"
            );
            let refusal = lossless_restore_refusal(&broken, false)
                .unwrap_or_else(|| panic!("remove={remove} must be refused"));
            assert!(refusal.contains("refusing lossy restore"), "{refusal}");
            assert!(refusal.contains(label), "{refusal}");
            assert!(
                lossless_restore_refusal(&broken, true).is_none(),
                "explicit override must be possible"
            );
        }

        // A lossy surface naming an authoritative segment also refuses.
        let mut broken = manifest.clone();
        broken.lossy_surfaces.push(LossySurface {
            name: "seaweedfs".into(),
            lost: "wiki and raw objects".into(),
            acceptable_because: "not carried".into(),
            recovery: SurfaceRecovery::NeedsFollowUp,
        });
        assert!(authoritative_surface_gaps(&broken)
            .iter()
            .any(|g| g == "seaweedfs"));
        assert!(lossless_restore_refusal(&broken, false).is_some());
        manifest.lossy_surfaces.clear();
    }

    /// A24: object namespace incl. wiki docs is copied into the package and
    /// restored byte-for-byte; a wiki page survives both local and SeaweedFS legs.
    #[tokio::test]
    async fn a_package_carries_and_restores_wiki_documents() {
        let fake = std::sync::Arc::new(FakeObjects::default());
        let backend: std::sync::Arc<dyn cog_core::ObjectBackend> = fake.clone();
        backend
            .put("wiki/concepts/auth.md", b"# Auth\n\nwiki body")
            .await
            .unwrap();
        backend.put("raw/blob.bin", b"raw-bytes").await.unwrap();
        let staged = tempfile::tempdir().unwrap();
        let report = copy_object_store_objects(&backend, staged.path())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(staged.path().join("wiki/concepts/auth.md")).unwrap(),
            b"# Auth\n\nwiki body"
        );
        assert_eq!(
            std::fs::read(staged.path().join("raw/blob.bin")).unwrap(),
            b"raw-bytes"
        );
        assert_eq!(report.files, 2);

        // Local object subtree restore (single-profile/data-dir path).
        let pkg = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(pkg.path().join("objects")).unwrap();
        let (files, bytes) = copy_tree(staged.path(), &pkg.path().join("objects/storage")).unwrap();
        let mut manifest = sample_manifest();
        manifest.objects = ObjectsReport { files, bytes };
        let data_dir = tempfile::tempdir().unwrap();
        restore_application_objects(pkg.path(), data_dir.path(), &manifest).unwrap();
        assert_eq!(
            std::fs::read(data_dir.path().join("storage/wiki/concepts/auth.md")).unwrap(),
            b"# Auth\n\nwiki body"
        );

        // SeaweedFS restore leg puts the same wiki page back and verifies counts.
        let sea_pkg = tempfile::tempdir().unwrap();
        copy_tree(staged.path(), &sea_pkg.path().join("seaweedfs")).unwrap();
        manifest.seaweedfs = Some(report);
        let target = tempfile::tempdir().unwrap();
        std::env::set_var(RESTORE_SEAWEEDFS_DIR_ENV, target.path());
        restore_seaweedfs(sea_pkg.path(), &manifest).await.unwrap();
        std::env::remove_var(RESTORE_SEAWEEDFS_DIR_ENV);
        assert_eq!(
            std::fs::read(target.path().join("wiki/concepts/auth.md")).unwrap(),
            b"# Auth\n\nwiki body"
        );

        // A partial local object restore is refused, not reported as success.
        let partial = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(partial.path().join("objects/storage")).unwrap();
        std::fs::write(partial.path().join("objects/storage/only.txt"), b"x").unwrap();
        let err =
            restore_application_objects(partial.path(), data_dir.path(), &manifest).unwrap_err();
        assert!(err.to_string().contains("objects:"), "{err}");
    }

    /// A25: every SelfRebuilding surface in the manifest has an executable
    /// rebuild path and verification; no surface is merely labelled.
    #[test]
    fn a_restore_rebuilds_every_self_rebuilding_surface() {
        let manifest = complete_lossless_manifest();
        let plan = self_rebuilding_surface_plan(&manifest).unwrap();
        for expected in [
            "nats",
            "redis",
            "meilisearch",
            "cluster-registry",
            "git-mirror",
            "raw-logs",
            "warehouse",
            "landing",
            "git-workdir",
            "pending-changes",
            "eval",
            "context-spill",
        ] {
            assert!(
                plan.iter()
                    .any(|line| line.starts_with(&format!("{expected}:"))),
                "missing rebuild plan for {expected}: {plan:?}"
            );
        }
        // Every discardable subdir declared in DATA_ROOT_SUBDIRS has a path too.
        for row in DATA_ROOT_SUBDIRS
            .iter()
            .filter(|row| row.class == SubdirClass::Discardable)
        {
            assert!(
                REBUILDABLE_SURFACES.iter().any(|s| s.name == row.name),
                "{} is discardable but has no rebuild path",
                row.name
            );
        }
        // An unknown SelfRebuilding surface must fail the restore gate.
        let mut broken = manifest.clone();
        broken.lossy_surfaces.push(LossySurface {
            name: "mystery-consumer".into(),
            lost: "x".into(),
            acceptable_because: "y".into(),
            recovery: SurfaceRecovery::SelfRebuilding,
        });
        let err = self_rebuilding_surface_plan(&broken).unwrap_err();
        assert!(err.contains("mystery-consumer"), "{err}");
    }

    /// A26: package + public source revision can rebuild every authoritative
    /// surface losslessly; no old cluster volume or manual file is assumed.
    #[test]
    fn a_blank_cluster_restores_losslessly_from_package_and_public_repo() {
        let pkg = tempfile::tempdir().unwrap();
        let mut manifest = complete_lossless_manifest();
        manifest.revision = "0123456789abcdef0123456789abcdef01234567".into();
        materialize_complete_package(&mut manifest, pkg.path());
        verify_package_against_manifest(pkg.path(), &manifest).unwrap();
        assert!(
            authoritative_surface_gaps(&manifest).is_empty(),
            "{:?}",
            authoritative_surface_gaps(&manifest)
        );
        assert!(lossless_restore_refusal(&manifest, false).is_none());
        assert!(self_rebuilding_surface_plan(&manifest).is_ok());
        // Rendered manifests digest and revision are enough to identify the
        // public-repo source side; no editable host file is referenced.
        assert_eq!(manifest.revision.len(), 40);
        assert!(manifest.rendered_manifests.is_some());
        let restored_data = tempfile::tempdir().unwrap();
        restore_application_objects(pkg.path(), restored_data.path(), &manifest).unwrap();
        assert_eq!(
            std::fs::read(restored_data.path().join("storage/x.bin")).unwrap(),
            b"12345"
        );
    }

    #[derive(Default)]
    struct FakeObjects {
        objects: std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>,
    }

    #[async_trait::async_trait]
    impl cog_core::ObjectBackend for FakeObjects {
        async fn put(&self, key: &str, data: &[u8]) -> cog_core::SFResult<String> {
            self.objects
                .lock()
                .unwrap()
                .insert(key.to_string(), data.to_vec());
            Ok(format!("fake://{key}"))
        }
        async fn get(&self, key: &str) -> cog_core::SFResult<Option<Vec<u8>>> {
            Ok(self.objects.lock().unwrap().get(key).cloned())
        }
        async fn delete(&self, key: &str) -> cog_core::SFResult<()> {
            self.objects.lock().unwrap().remove(key);
            Ok(())
        }
        async fn presign_url(&self, key: &str, _e: u64) -> cog_core::SFResult<String> {
            Ok(format!("fake://{key}"))
        }
        async fn exists(&self, key: &str) -> cog_core::SFResult<bool> {
            Ok(self.objects.lock().unwrap().contains_key(key))
        }
        async fn list(&self, prefix: Option<&str>) -> cog_core::SFResult<Vec<String>> {
            let prefix = prefix.unwrap_or("");
            Ok(self
                .objects
                .lock()
                .unwrap()
                .keys()
                .filter(|k| k.starts_with(prefix))
                .cloned()
                .collect())
        }
    }

    #[tokio::test]
    async fn the_s3_backup_copies_application_objects_without_the_backup_namespaces() {
        let fake = std::sync::Arc::new(FakeObjects::default());
        let backend: std::sync::Arc<dyn cog_core::ObjectBackend> = fake.clone();
        backend.put("raw/a", b"one").await.unwrap();
        backend.put("raw/b", b"two").await.unwrap();
        backend
            .put("pg-wal/cogneva-pg2/segment", b"wal")
            .await
            .unwrap();
        backend
            .put("pg-basebackup/cogneva-pg2/base.tar.gz", b"base")
            .await
            .unwrap();
        backend
            .put("backup-packages/latest.json", b"index")
            .await
            .unwrap();
        let dest = tempfile::tempdir().unwrap();
        let report = copy_object_store_objects(&backend, dest.path())
            .await
            .unwrap();
        assert_eq!(report.files, 2);
        assert_eq!(report.bytes, 6);
        assert_eq!(std::fs::read(dest.path().join("raw/a")).unwrap(), b"one");
        assert_eq!(std::fs::read(dest.path().join("raw/b")).unwrap(), b"two");
        assert!(!dest.path().join("pg-wal").exists());
        assert!(!dest.path().join("pg-basebackup").exists());
        assert!(!dest.path().join("backup-packages").exists());
    }
}
