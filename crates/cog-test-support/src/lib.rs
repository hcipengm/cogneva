//! 跨 crate 的夹具约定：同一个外部服务、同一条读取规则，不要在每个 crate 里各写一遍。
//!
//! 这里的每一条都曾经是散在各 crate 的 `tests/` 里的抄件。它们不是「各自的测试数据」——
//! 它们说的是同一件事：这台机器上用哪个 PostgreSQL、哪个 Redis，没有的时候是停还是跳过，
//! 以及一个用例怎么从那个库里切出一块只属于自己、用完就删的空间。抄件之间没有东西比较，
//! 一边改了措辞或改了「没有就停 / 没有就跳过」这条规矩，另一边不会红：两边都还是绿的，
//! 只是绿的来源不同。
//!
//! 判据在 `crates/cogneva/tests/the_fixture_reading_steps_are_written_once_test.rs`：
//! 这个 crate 里定义过的函数体，不许在任何一份夹具里再出现一遍。

use std::path::{Path, PathBuf};

use sqlx::Connection as _;

mod backends;
mod change_candidates;
mod event_stream;
mod literals;
mod message;
mod metrics;
mod orchestrator;
mod state;
mod task_ledger;

pub use backends::{MemoryObjectBackend, MemoryVectorBackend};
pub use change_candidates::MemoryCandidateStore;
pub use event_stream::event_stream;
pub use literals::{literal_values, literals_in, standalone_numbers, Literal};
pub use message::MemoryMessageBackend;
pub use metrics::MemoryMetricsBackend;
pub use orchestrator::TaskGraphStub;
pub use state::MemoryStateBackend;
pub use task_ledger::{clear_task_ledger, clear_task_ledger_for, purge_task};

/// 下面那几个入口读的名字。一条名字只在这里拼写一次。
///
/// 拼第二遍的地方不会因为拼错而红：`env::var` 读一个没人设置的名字，与「本来就没配」
/// 在调用点上完全同形，旋钮静默失效。所以名字是常量，函数只读常量。
const DATABASE_URL_ENV: &str = cog_core::env::ENV_TEST_DATABASE_URL;
const REDIS_URL_ENV: &str = cog_core::env::ENV_TEST_REDIS_URL;

/// 这些用例要用的那个 PostgreSQL：一次性的库，由 `COGNEVA_TEST_DATABASE_URL` 指定。
///
/// 没设就停，不回落默认地址——这些用例会建表、写行、删数据，落到一台恰好跑着
/// PostgreSQL 的机器上，比干脆不跑更糟。
pub fn database_url() -> String {
    let raw = std::env::var(DATABASE_URL_ENV).expect(
        "set COGNEVA_TEST_DATABASE_URL to a throwaway PostgreSQL database before \
         running these tests",
    );
    checked_database_url(raw)
}

/// 那个 URL 能不能拿来跑用例；不能就停在这里。
///
/// 单独一个入口是因为护栏必须能被判：`database_url()` 读环境变量，而进程里改环境变量
/// 与并行跑的用例共用一份，测不了。判的这一个是纯函数，删掉护栏那一行它就红。
///
/// 「一次性的库」这句话此前没有任何东西校验过，而这两个地址长得一模一样：配错一次，
/// 用例建的 Schema、写的行、删掉的键就全落在真数据上。2026-10-29 就是这个形状——一条
/// 用例按名字逐键删掉的，正是线上那张表里的行，事后只能靠一列写者身份把碎片认回来。
///
/// 库名不是指纹，可它是 URL 里唯一能把「这台实例的库」与「跑完就丢的库」分开的东西。
/// 按名字拒掉一个已知的错配，比事后辨认哪些行是谁写的便宜。它挡不住有人配成别的
/// 名字——那需要让用例自建库，是另一件事。
fn checked_database_url(raw: String) -> String {
    use std::str::FromStr as _;
    let named_platform = sqlx::postgres::PgConnectOptions::from_str(&raw)
        .ok()
        .and_then(|options| options.get_database().map(str::to_string))
        .is_some_and(|database| database == PLATFORM_DATABASE);
    if named_platform {
        panic!(
            "{DATABASE_URL_ENV} points at the platform's own database \
             `{PLATFORM_DATABASE}`: these suites create schemas, write rows and delete \
             keys, so a throwaway database is the only thing they may run against"
        );
    }
    raw
}

/// 平台自己在连的那个库名：所有业务 Pod 的 `COGNEVA_DATABASE_URL` 都指向它。
const PLATFORM_DATABASE: &str = "cogneva";

/// 这些用例要用的那个 Redis，没设就用开发机上的默认端口。
///
/// 回落在这里是对的而落库地址那里是错的，因为两者的失败方式不同：这些用例只读写自己
/// 那一轮生成的 session id，连到一台开发机自带的 Redis 上最多是读不到别人的数据；
/// 而建表、删行的用例落到一台不是为此准备的库上，删掉的是真东西。
pub fn redis_url() -> String {
    std::env::var(REDIS_URL_ENV).unwrap_or_else(|_| "redis://127.0.0.1:6379".into())
}

/// 同上，但没设就停：这些用例会删键，必须落在调用方点名的那个实例上，不能靠猜。
pub fn redis_url_required() -> String {
    std::env::var(REDIS_URL_ENV)
        .expect("set COGNEVA_TEST_REDIS_URL to a throwaway Redis before running this test")
}

/// 一块用完就自己消失的临时目录。
///
/// 名字由 `label` 与本次的进程号拼成，所以并行跑的用例不会踩到彼此的路径；也正因为
/// 名字里带着进程号，进程退出之后没有任何东西会回来收拾它——一次全量单测会给每个
/// 用到它的用例留下一份几十兆的副本，而单测、构建和集群在这台机器上共用同一块盘。
/// 所以清理挂在 `Drop` 上：作用域结束就删，用例 panic 也删，不靠谁记得收尾。
///
/// `label` 由调用方说，它只决定目录名的前半截。同一次运行里两处用同一个 `label` 会
/// 落到同一个路径上（先建的被后建的覆盖），所以它要带上用例自己的名字。
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    /// 建目录。同名旧目录先删掉：上一轮若是被 SIGKILL 打断、`Drop` 没跑成，留着的那份
    /// 会让本轮读到上一轮写进去的字节。
    pub fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("cog-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the scratch dir is creatable");
        Self(dir)
    }

    /// 目录本身，离开作用域之前一直存在。
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl std::ops::Deref for ScratchDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        // 删不掉不算失败：用例的结论说的是被测代码，不是收尾时磁盘上还剩什么。
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 一次用例独占的那个 schema：名字由 `label` 加上本次的进程号、纳秒数与一格序号拼成。
///
/// `label` 由调用方说，它只是这个名字的前半截——谁建的 schema 谁按名字删它，所以这个
/// 标签是调用方自己的事实，不在这里替它们编一个。它会被直接拼进 DDL，因此必须是合法的
/// 标识符片段（全小写字母与下划线）。
pub async fn own_schema(url: &str, label: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let schema = own_schema_name(label, std::process::id(), nanos, seq);
    let mut admin = sqlx::PgConnection::connect(url)
        .await
        .expect("the throwaway database is reachable");
    sqlx::query(&format!("CREATE SCHEMA {schema}"))
        .execute(&mut admin)
        .await
        .expect("the probe schema is created");
    schema
}

/// 名字本身，与建库分开——这样「同一纳秒取两次名」可以直接判，而不必先有一个库。
///
/// 序号那一格是补上来的：时钟只保证「不同时刻的数不同」，不保证「同一进程里两次取名字
/// 不会拿到同一个时刻」。2026-11-03 的 CI 上两个用例正是撞在同一纳秒上，`CREATE SCHEMA`
/// 撞名、整条 Test 作业红、主线被扣住——一次纯粹的读时钟在并发下不是唯一键。
fn own_schema_name(label: &str, pid: u32, nanos: u128, seq: u64) -> String {
    format!("{label}_{pid}_{nanos}_{seq}")
}

/// 删掉 [`own_schema`] 建的那一个。
///
/// 删不掉不算失败：用例的结论说的是被测代码，不是收尾时数据库还在不在。
pub async fn drop_schema(url: &str, schema: &str) {
    if let Ok(mut admin) = sqlx::PgConnection::connect(url).await {
        if let Err(err) = sqlx::query(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE"))
            .execute(&mut admin)
            .await
        {
            eprintln!("schema {schema} was not dropped: {err}");
        }
    }
}

/// 连到 `schema` 上的池，`search_path` 指过去，所以用例里的表名不用带前缀。
pub async fn schema_pool(url: &str, schema: &str) -> sqlx::PgPool {
    sqlx::PgPool::connect_with(schema_options(url, schema))
        .await
        .expect("the throwaway database is reachable")
}

/// 同上，但连接数由调用方给。
///
/// 单独一个入口而不给 [`schema_pool`] 加参数：要同时占住多个连接的用例（判锁的那几个）
/// 关心的是「还差一个连接时会怎样」，不关心这件事的用例不该为了签名齐整去写一个默认值。
pub async fn schema_pool_with(url: &str, schema: &str, max_connections: u32) -> sqlx::PgPool {
    sqlx::pool::PoolOptions::new()
        .max_connections(max_connections)
        .connect_with(schema_options(url, schema))
        .await
        .expect("the throwaway database is reachable")
}

fn schema_options(url: &str, schema: &str) -> sqlx::postgres::PgConnectOptions {
    use std::str::FromStr as _;
    sqlx::postgres::PgConnectOptions::from_str(url)
        .expect("the test database URL parses")
        .options([("search_path", schema)])
}

/// 把一段 schema 文本直接交给数据库跑的 runner。
///
/// 生产上跑建表语句的那个 runner 有锁等待上限、退避重放，并在失败时报出等在哪张表上
/// ——那是它要对付「旧副本还在服务」这件事。用例这边没有旧副本：库是一次性的，
/// 表是这一轮刚切的 schema 里的，跑不完只说明语句写错了。所以夹具给的是不带上限的那个，
/// 语义差着一件事：**用这个 runner 的用例测不到锁等待行为**，那条行为在
/// `crates/cog-storage/tests/schema_lock_bound.rs` 里对着真的 runner 量。
///
/// 它存在是因为其余 crate 的用例不能为了建一张表去依赖存储层：那是生产 crate，
/// 用例伸手进去，就会长出一条「测试替契约把关」的边进来。
pub struct SchemaTextRunner {
    pool: sqlx::PgPool,
}

impl SchemaTextRunner {
    pub fn new(pool: sqlx::PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait::async_trait]
impl cog_core::SchemaRunner for SchemaTextRunner {
    async fn apply_schema(&self, ddl: &str) -> cog_core::SFResult<()> {
        sqlx::raw_sql(ddl)
            .execute(&self.pool)
            .await
            .map_err(|e| cog_core::SFError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(test)]
mod schema_name_tests {
    use super::own_schema_name;

    /// 同一进程、同一纳秒取两次名字，仍然要是两个名字。
    ///
    /// 判的正是并发下读时钟不是唯一键这件事：两个线程各自 `SystemTime::now()`，读到的是
    /// 同一个时刻，而进程号一样、`label` 一样——名字就撞了，`CREATE SCHEMA` 报 23505，
    /// 一条与这次改动毫无关系的作业因此变红。把时钟钉死在这里，就等于把那次撞车搬到了
    /// 每一条 `cargo test` 里：去掉序号那一格，这条当场红。
    #[test]
    fn two_names_taken_in_the_same_nanosecond_are_still_two_names() {
        let nanos = 1_793_664_758_110_285_517_u128;
        let a = own_schema_name("exchange_retention_test", 32342, nanos, 0);
        let b = own_schema_name("exchange_retention_test", 32342, nanos, 1);
        assert_ne!(a, b, "同一纳秒取两次名字时，唯一把它们分开的就是序号那一格");
        assert!(
            a.len() <= 63 && b.len() <= 63,
            "标识符超过 63 字节会被 PostgreSQL 截断，截断之后两个名字又可能相等：{a}"
        );
    }
}

#[cfg(test)]
mod scratch_dir_tests {
    use super::{checked_database_url, ScratchDir};

    /// 指向平台自己那个库就让用例停下，指向一次性库就放行。
    ///
    /// 两半都要判：只判「拒」的写法在把护栏删掉之后照样绿，只判「放行」的写法在一律
    /// 拒绝时也照样绿，而一律拒绝会让每条活库用例在 CI 上停住——那是最容易被整段删掉的
    /// 形状。
    #[test]
    fn a_url_pointing_at_the_platforms_own_database_is_refused() {
        let refused = std::panic::catch_unwind(|| {
            checked_database_url("postgres://u:p@127.0.0.1:5432/cogneva".to_string())
        });
        assert!(
            refused.is_err(),
            "the platform's own database is not a throwaway one"
        );
        let with_params = std::panic::catch_unwind(|| {
            checked_database_url("postgres://u:p@127.0.0.1:5432/cogneva?sslmode=disable".into())
        });
        assert!(
            with_params.is_err(),
            "a query string does not hide which database it is"
        );
        for throwaway in [
            "postgres://u:p@127.0.0.1:5432/cogneva_itest",
            "postgres://u:p@127.0.0.1:5432/postgres",
        ] {
            assert_eq!(
                checked_database_url(throwaway.to_string()),
                throwaway,
                "a throwaway database is handed back unchanged"
            );
        }
    }

    /// 目录活着的时候能用，出了作用域什么都不留。
    ///
    /// 判的是 `Drop` 上真的挂了清理。这个类型存在的全部理由就是「没人回来收拾的那一份
    /// 要被收拾掉」，而把清理删掉、或者退回成返回一个 `PathBuf`，用例照样全绿——绿的是
    /// 被测模块，漏的是每个用例几十兆的残留，而残留只有下一轮扫盘时才会显形。
    #[test]
    fn a_scratch_dir_leaves_nothing_behind_when_it_goes_out_of_scope() {
        let path;
        {
            let dir = ScratchDir::new("scratch-dir-contract");
            std::fs::write(dir.path().join("payload"), b"x").expect("the payload is written");
            assert!(
                dir.join("payload").is_file(),
                "the dir is usable while it is alive"
            );
            path = dir.path().to_path_buf();
        }
        assert!(!path.exists(), "{} survived its scope", path.display());
    }
}
