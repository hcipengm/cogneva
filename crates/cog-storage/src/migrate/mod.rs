//! SQL migration runner used by the `cog-migrate` binary and tests.
//! The runner reads migration files from a directory and applies the ones
//! that have not yet been recorded in the `schema_migrations` table. Files
//! must be named `NNN_<name>.up.sql` (or `.down.sql`) — the leading number
//! determines ordering. The runner is idempotent and re-runnable.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use sqlx::{Executor, PgPool, Row};
use tracing::{info, warn};

/// Database driver supported by the migrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Driver {
    Postgres,
    Mysql,
}

impl std::str::FromStr for Driver {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        match s.to_lowercase().as_str() {
            "postgres" | "postgresql" | "pg" => Ok(Driver::Postgres),
            "mysql" | "mariadb" => Ok(Driver::Mysql),
            other => Err(anyhow!("unsupported driver: {other}")),
        }
    }
}

impl Driver {
    fn migrations_subdir(&self) -> &'static str {
        match self {
            Driver::Postgres => "postgres",
            Driver::Mysql => "mysql",
        }
    }
}

/// A single discovered migration file.
#[derive(Debug, Clone)]
pub struct Migration {
    pub version: i64,
    pub name: String,
    pub path: PathBuf,
    pub direction: Direction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Discover migrations under `migrations_dir/<driver>/`. Returns up-migrations
/// sorted ascending by version. Down-migrations are kept for cli use but are
/// not returned from this fn.
pub fn discover_up_migrations(migrations_dir: &Path, driver: Driver) -> Result<Vec<Migration>> {
    let dir = migrations_dir.join(driver.migrations_subdir());
    if !dir.exists() {
        return Err(anyhow!(
            "migrations directory does not exist: {}",
            dir.display()
        ));
    }

    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir).with_context(|| format!("read_dir {}", dir.display()))? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        if let Some(m) = parse_migration_filename(&file_name, &path) {
            if m.direction == Direction::Up {
                out.push(m);
            }
        }
    }
    out.sort_by_key(|m| m.version);
    Ok(out)
}

fn parse_migration_filename(name: &str, path: &Path) -> Option<Migration> {
    // Expect format: NNN_label.{up,down}.sql
    let stem = name.strip_suffix(".sql")?;
    let (rest, direction) = if let Some(r) = stem.strip_suffix(".up") {
        (r, Direction::Up)
    } else {
        let r = stem.strip_suffix(".down")?;
        (r, Direction::Down)
    };

    let mut split = rest.splitn(2, '_');
    let version_str = split.next()?;
    let label = split.next().unwrap_or("");
    let version: i64 = version_str.parse().ok()?;
    Some(Migration {
        version,
        name: label.to_string(),
        path: path.to_path_buf(),
        direction,
    })
}

/// Whether an up-migration opts into replay after restoring an older package.
///
/// The declaration is a fixed header line in the migration itself, so the fact
/// is stated in the same file as the SQL it describes. Only the leading comment
/// block is read; a string mentioned in the SQL body can never opt a migration in.
fn restore_replay_declared(path: &Path) -> Result<bool> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("read migration {}", path.display()))?;
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() {
            continue;
        }
        if !trimmed.starts_with("--") {
            break;
        }
        let comment = trimmed.trim_start_matches('-').trim();
        if let Some(value) = comment.strip_prefix("restore-replay:") {
            return Ok(value.trim().eq_ignore_ascii_case("true"));
        }
    }
    Ok(false)
}

/// Top-level migrator object. Holds the connection details only — open the
/// pool inside `apply_*` so callers can choose lazy vs eager connect.
pub struct Migrator {
    pub migrations_dir: PathBuf,
}

/// Where the migration scripts live, anchored on the application directory.
///
/// The scripts ship with the image under that directory. Resolving them against
/// the process working directory instead made a workload that starts elsewhere
/// skip the entire run without failing — while connecting to the same database
/// as the workload that did migrate. An empty `app_dir` leaves the relative path
/// unchanged, which is all a caller that never set one can support.
pub fn migrations_dir(app_dir: &str) -> PathBuf {
    const RELATIVE: &str = "crates/cog-storage/migrations";
    if app_dir.is_empty() {
        return PathBuf::from(RELATIVE);
    }
    Path::new(app_dir).join(RELATIVE)
}

impl Migrator {
    pub fn new(migrations_dir: impl Into<PathBuf>) -> Self {
        Self {
            migrations_dir: migrations_dir.into(),
        }
    }

    /// Apply pending up-migrations against the given URL, dispatching by driver.
    pub async fn run(&self, database_url: &str) -> Result<()> {
        let driver = detect_driver(database_url)?;
        match driver {
            Driver::Postgres => self.run_postgres(database_url, false).await,
            Driver::Mysql => self.run_mysql(database_url, false).await,
        }
    }

    /// Same as [`Self::run`] but only logs the SQL it *would* apply.
    pub async fn run_dry(&self, database_url: &str) -> Result<()> {
        let driver = detect_driver(database_url)?;
        match driver {
            Driver::Postgres => self.run_postgres(database_url, true).await,
            Driver::Mysql => self.run_mysql(database_url, true).await,
        }
    }

    /// Replay every declared data-repair migration after a restore.
    ///
    /// A restore copies an older package's rows into the current target schema,
    /// whose `schema_migrations` table already records every migration as
    /// applied. A package can also carry rows written in an older shape after
    /// that migration was recorded, so version comparison cannot decide
    /// whether the repair is still needed. Only up-migrations that explicitly
    /// declare `-- restore-replay: true` run here; the declaration is the
    /// promise that the repair is idempotent and never drops preserved retired
    /// data. Schema migrations themselves stay recorded and are not re-applied.
    pub async fn replay_after_restore(&self, database_url: &str) -> Result<usize> {
        let driver = detect_driver(database_url)?;
        let discovered = discover_up_migrations(&self.migrations_dir, driver)?;
        let migrations = select_restore_replay_migrations(&discovered)?;
        if migrations.is_empty() {
            info!("no restore-replay migrations are declared");
            return Ok(0);
        }
        info!(
            migrations = migrations.len(),
            "replaying data migrations after restore"
        );
        match driver {
            Driver::Postgres => self.replay_postgres(database_url, &migrations).await?,
            Driver::Mysql => self.replay_mysql(database_url, &migrations).await?,
        }
        Ok(migrations.len())
    }

    async fn run_postgres(&self, url: &str, dry_run: bool) -> Result<()> {
        let migrations = discover_up_migrations(&self.migrations_dir, Driver::Postgres)?;
        if migrations.is_empty() {
            warn!(
                "no Postgres migrations found under {}",
                self.migrations_dir.display()
            );
            return Ok(());
        }
        info!("found {} postgres migrations", migrations.len());

        if dry_run {
            for m in &migrations {
                info!("[dry-run] would apply postgres {}: {}", m.version, m.name);
            }
            return Ok(());
        }

        let pool = open_postgres_migration_pool(url).await?;

        // Two replicas start together and both discover the same pending
        // migration. Serialise the whole run on one session so only one of
        // them performs DDL; the other waits, then re-reads schema_migrations
        // and finds it applied.
        let mut lock_conn = pool
            .acquire()
            .await
            .with_context(|| "acquire postgres migration lock connection")?;
        sqlx::query("SELECT pg_advisory_lock(hashtext('cogneva_migrations'))")
            .execute(&mut *lock_conn)
            .await
            .with_context(|| "take the postgres migration lock")?;

        let outcome = async {
            pool.execute(
                r#"
                CREATE TABLE IF NOT EXISTS schema_migrations (
                    version BIGINT PRIMARY KEY,
                    name    VARCHAR(255) NOT NULL,
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                );
                "#,
            )
            .await
            .with_context(|| "create schema_migrations failed")?;

            for m in &migrations {
                let row = sqlx::query("SELECT 1 FROM schema_migrations WHERE version = $1")
                    .bind(m.version)
                    .fetch_optional(&pool)
                    .await?;
                if row.is_some() {
                    continue;
                }
                apply_postgres_migration(&pool, m, true).await?;
            }
            Ok(())
        }
        .await;

        let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('cogneva_migrations'))")
            .execute(&mut *lock_conn)
            .await;
        outcome
    }

    async fn replay_postgres(&self, url: &str, migrations: &[Migration]) -> Result<()> {
        let pool = open_postgres_migration_pool(url).await?;
        let mut lock_conn = pool
            .acquire()
            .await
            .with_context(|| "acquire postgres migration lock connection")?;
        sqlx::query("SELECT pg_advisory_lock(hashtext('cogneva_migrations'))")
            .execute(&mut *lock_conn)
            .await
            .with_context(|| "take the postgres migration lock")?;
        let outcome = async {
            for m in migrations {
                apply_postgres_migration(&pool, m, false).await?;
            }
            Ok(())
        }
        .await;
        let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext('cogneva_migrations'))")
            .execute(&mut *lock_conn)
            .await;
        outcome
    }

    async fn replay_mysql(&self, url: &str, migrations: &[Migration]) -> Result<()> {
        let pool = sqlx::MySqlPool::connect(url)
            .await
            .with_context(|| "connect to mysql failed")?;
        for m in migrations {
            let sql = std::fs::read_to_string(&m.path)
                .with_context(|| format!("read migration {}", m.path.display()))?;
            info!("replaying mysql migration {}: {}", m.version, m.name);
            for stmt in split_sql_statements(&sql) {
                if stmt.trim().is_empty() {
                    continue;
                }
                pool.execute(stmt.as_str())
                    .await
                    .with_context(|| format!("replay migration {} stmt", m.version))?;
            }
        }
        Ok(())
    }

    async fn run_mysql(&self, url: &str, dry_run: bool) -> Result<()> {
        let migrations = discover_up_migrations(&self.migrations_dir, Driver::Mysql)?;
        if migrations.is_empty() {
            warn!(
                "no MySQL migrations found under {}",
                self.migrations_dir.display()
            );
            return Ok(());
        }
        info!("found {} mysql migrations", migrations.len());

        if dry_run {
            for m in &migrations {
                info!("[dry-run] would apply mysql {}: {}", m.version, m.name);
            }
            return Ok(());
        }

        let pool = sqlx::MySqlPool::connect(url)
            .await
            .with_context(|| "connect to mysql failed")?;

        pool.execute(
            r#"
            CREATE TABLE IF NOT EXISTS schema_migrations (
                version BIGINT PRIMARY KEY,
                name    VARCHAR(255) NOT NULL,
                applied_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            ) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
            "#,
        )
        .await
        .with_context(|| "create schema_migrations failed")?;

        for m in migrations {
            let row = sqlx::query("SELECT 1 FROM schema_migrations WHERE version = ?")
                .bind(m.version)
                .fetch_optional(&pool)
                .await?;
            if row.is_some() {
                continue;
            }
            let sql = std::fs::read_to_string(&m.path)
                .with_context(|| format!("read migration {}", m.path.display()))?;
            info!("applying mysql migration {}: {}", m.version, m.name);
            // MySQL pool.execute treats the input as one statement; some
            // migration files include several statements. Split on `;` at
            // statement boundaries before sending.
            for stmt in split_sql_statements(&sql) {
                if stmt.trim().is_empty() {
                    continue;
                }
                pool.execute(stmt.as_str())
                    .await
                    .with_context(|| format!("apply migration {} stmt", m.version))?;
            }
            sqlx::query("INSERT IGNORE INTO schema_migrations (version, name) VALUES (?, ?)")
                .bind(m.version)
                .bind(&m.name)
                .execute(&pool)
                .await?;
        }
        Ok(())
    }

    /// List which versions are applied vs pending. Useful for tooling/tests.
    pub async fn status(&self, database_url: &str) -> Result<Vec<MigrationStatus>> {
        let driver = detect_driver(database_url)?;
        let migrations = discover_up_migrations(&self.migrations_dir, driver)?;
        let applied: Vec<i64> = match driver {
            Driver::Postgres => {
                let pool = sqlx::PgPool::connect(database_url).await?;
                pool.execute(
                    "CREATE TABLE IF NOT EXISTS schema_migrations (version BIGINT PRIMARY KEY, name VARCHAR(255) NOT NULL, applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW())",
                ).await?;
                sqlx::query("SELECT version FROM schema_migrations")
                    .fetch_all(&pool)
                    .await?
                    .into_iter()
                    .map(|r| r.try_get::<i64, _>("version").unwrap_or(0))
                    .collect()
            }
            Driver::Mysql => {
                let pool = sqlx::MySqlPool::connect(database_url).await?;
                pool.execute(
                    "CREATE TABLE IF NOT EXISTS schema_migrations (version BIGINT PRIMARY KEY, name VARCHAR(255) NOT NULL, applied_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP) ENGINE=InnoDB",
                ).await?;
                sqlx::query("SELECT version FROM schema_migrations")
                    .fetch_all(&pool)
                    .await?
                    .into_iter()
                    .map(|r| r.try_get::<i64, _>("version").unwrap_or(0))
                    .collect()
            }
        };

        Ok(migrations
            .into_iter()
            .map(|m| MigrationStatus {
                applied: applied.contains(&m.version),
                version: m.version,
                name: m.name,
            })
            .collect())
    }
}

fn select_restore_replay_migrations(migrations: &[Migration]) -> Result<Vec<Migration>> {
    let mut selected = Vec::new();
    for migration in migrations {
        if restore_replay_declared(&migration.path)? {
            selected.push(migration.clone());
        }
    }
    Ok(selected)
}

async fn open_postgres_migration_pool(url: &str) -> Result<PgPool> {
    sqlx::postgres::PgPoolOptions::new()
        .after_release(|conn, _| {
            Box::pin(async move {
                // A migration attempt that expired while waiting for a lock may
                // have left its transaction aborted and its session settings
                // armed. Clear both before the pooled connection serves another
                // caller.
                let rolled_back = sqlx::query("ROLLBACK").execute(&mut *conn).await.is_ok();
                let unlocked = sqlx::query("SELECT pg_advisory_unlock_all()")
                    .execute(&mut *conn)
                    .await
                    .is_ok();
                let wait_cleared = sqlx::query("SET lock_timeout = '0'")
                    .execute(&mut *conn)
                    .await
                    .is_ok();
                let name_cleared = sqlx::query("SET application_name = ''")
                    .execute(&mut *conn)
                    .await
                    .is_ok();
                Ok(rolled_back && unlocked && wait_cleared && name_cleared)
            })
        })
        .connect(url)
        .await
        .with_context(|| "connect to postgres failed")
}

async fn apply_postgres_migration(
    pool: &PgPool,
    m: &Migration,
    record_applied: bool,
) -> Result<()> {
    let sql = std::fs::read_to_string(&m.path)
        .with_context(|| format!("read migration {}", m.path.display()))?;
    // A script without its own transaction control is wrapped so an attempt
    // that hits the lock timeout gives back every statement it already ran.
    // Without that, a timeout halfway through a multi-statement migration would
    // leave a partial schema that no replay could distinguish.
    let statement = if has_top_level_transaction_control(&sql) {
        sql
    } else {
        format!("BEGIN;\n{sql}\nCOMMIT;")
    };
    if record_applied {
        info!("applying postgres migration {}: {}", m.version, m.name);
    } else {
        info!(
            "replaying postgres migration {} after restore: {}",
            m.version, m.name
        );
    }
    let subject = format!("migration {} ({})", m.version, m.name);
    let mut attempt = 0;
    loop {
        attempt += 1;
        let final_attempt = attempt == crate::schema_ddl::ATTEMPTS;
        let wait = if final_attempt {
            crate::schema_ddl::FINAL_WAIT
        } else {
            crate::schema_ddl::LOCK_WAIT
        };
        // Session-level rather than SET LOCAL: migration files carry their own
        // BEGIN/COMMIT blocks, so a SET LOCAL before the file would end at the
        // first COMMIT while later blocks ran unbounded. The pool's
        // after_release resets both settings before the connection is reused.
        let batch = format!(
            "SET application_name = '{MIGRATION_APP_NAME}';\n\
             SET lock_timeout = '{wait}';\n{statement}"
        );
        let mut waited_on: Vec<String> = Vec::new();
        let attempt_result = if final_attempt {
            let attempt_future = sqlx::raw_sql(&batch).execute(pool);
            tokio::pin!(attempt_future);
            let mut ticker =
                tokio::time::interval(Duration::from_millis(crate::schema_ddl::LOCK_SAMPLE_MS));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    outcome = &mut attempt_future => break outcome.map(|_| ()),
                    // select-sleep: pace — 取消的是等待本身：一拍只采样一次 pg_locks，重来即可
                    _ = ticker.tick() => {
                        for waited in migration_unheld_locks(pool.clone()).await {
                            if !waited_on.contains(&waited) {
                                waited_on.push(waited);
                            }
                        }
                    }
                }
            }
        } else {
            sqlx::raw_sql(&batch).execute(pool).await.map(|_| ())
        };
        match attempt_result {
            Ok(()) => break,
            Err(error) if crate::schema_ddl::is_lock_wait_expiry(&error) && !final_attempt => {
                warn!(
                    migration = m.version,
                    attempt,
                    error = %error,
                    "migration did not get its locks; giving them back and retrying"
                );
                tokio::time::sleep(crate::schema_ddl::pause_before(attempt)).await;
            }
            Err(error) if crate::schema_ddl::is_lock_wait_expiry(&error) => {
                return Err(anyhow!(crate::schema_ddl::blocked_message(
                    &subject, &waited_on, &error
                )));
            }
            Err(error) => return Err(anyhow!("{subject} failed: {error}")),
        }
    }
    if record_applied {
        sqlx::query(
            "INSERT INTO schema_migrations (version, name) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        )
        .bind(m.version)
        .bind(&m.name)
        .execute(pool)
        .await?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct MigrationStatus {
    pub version: i64,
    pub name: String,
    pub applied: bool,
}

/// Whether the script opens or closes a transaction at the top level.
///
/// Transaction keywords inside line comments, block comments, string literals
/// and dollar-quoted bodies (PL/pgSQL `BEGIN ... END` blocks) are ignored so
/// the runner only wraps scripts that have no transaction of their own.
fn has_top_level_transaction_control(script: &str) -> bool {
    let bytes = script.as_bytes();
    let mut index = 0;
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let flush = |word: &mut String, words: &mut Vec<String>| {
        if !word.is_empty() {
            words.push(std::mem::take(word).to_ascii_uppercase());
        }
    };
    while index < bytes.len() {
        let rest = &script[index..];
        if rest.starts_with("--") {
            flush(&mut word, &mut words);
            index += rest.find('\n').unwrap_or(rest.len());
            continue;
        }
        if rest.starts_with("/*") {
            flush(&mut word, &mut words);
            index += rest.find("*/").map(|end| end + 2).unwrap_or(rest.len());
            continue;
        }
        if bytes[index] == b'\'' {
            flush(&mut word, &mut words);
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\'' {
                    if bytes.get(index + 1) == Some(&b'\'') {
                        index += 2;
                        continue;
                    }
                    index += 1;
                    break;
                }
                index += 1;
            }
            continue;
        }
        if bytes[index] == b'$' {
            if let Some(tag_end) = rest[1..].find('$').map(|position| position + 1) {
                let tag = &rest[..=tag_end];
                if tag[1..tag.len() - 1]
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                {
                    flush(&mut word, &mut words);
                    let body_start = index + tag.len();
                    if let Some(close) = script[body_start..].find(tag) {
                        index = body_start + close + tag.len();
                    } else {
                        index = bytes.len();
                    }
                    continue;
                }
            }
        }
        let byte = bytes[index];
        if byte.is_ascii_alphanumeric() || byte == b'_' {
            word.push(byte as char);
        } else {
            flush(&mut word, &mut words);
        }
        index += 1;
    }
    flush(&mut word, &mut words);
    words
        .iter()
        .any(|word| matches!(word.as_str(), "BEGIN" | "START" | "COMMIT" | "ROLLBACK"))
}

/// The session name the runner gives its attempts, so the final lock wait
/// can name the relation and the blocking session without guessing which
/// pooled connection is running the migration.
const MIGRATION_APP_NAME: &str = "cog_migrate";

async fn migration_unheld_locks(pool: PgPool) -> Vec<String> {
    sqlx::query_scalar(
        r#"
        SELECT format(
                   '%s%s',
                   COALESCE(c.relname, 'unknown relation'),
                   COALESCE(
                       ' blocked by ' || (
                           SELECT string_agg(
                                      format(
                                          'pid %s %s/%s/%s: %s',
                                          a.pid,
                                          COALESCE(a.application_name, '?'),
                                          COALESCE(a.state, '?'),
                                          COALESCE(a.wait_event_type || ':' || a.wait_event, '?'),
                                          left(regexp_replace(COALESCE(a.query, ''), '\s+', ' ', 'g'), 100)
                                      ),
                                      '; '
                                  )
                             FROM pg_stat_activity a
                            WHERE a.pid = ANY(pg_blocking_pids(l.pid))
                       ),
                       ''
                   )
               )
          FROM pg_locks l
          JOIN pg_stat_activity w ON w.pid = l.pid
          LEFT JOIN pg_class c ON c.oid = l.relation
         WHERE w.application_name = $1 AND NOT l.granted
         LIMIT 5
        "#,
    )
    .bind(MIGRATION_APP_NAME)
    .fetch_all(&pool)
    .await
    .unwrap_or_default()
}

/// Detect driver from a URL. Returns Postgres for `postgres://` /
/// `postgresql://` and Mysql for `mysql://` / `mariadb://`.
pub fn detect_driver(url: &str) -> Result<Driver> {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
        Ok(Driver::Postgres)
    } else if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
        Ok(Driver::Mysql)
    } else {
        Err(anyhow!("cannot detect driver from URL prefix: {}", url))
    }
}

/// Naive SQL splitter: splits on `;` at top level. Avoids splitting inside
/// single-quoted strings. Sufficient for our migration files which do not
/// contain `;` inside quoted strings.
fn split_sql_statements(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut in_single = false;
    let mut chars = sql.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_single = !in_single;
                buf.push(c);
            }
            '-' if !in_single => {
                if let Some(&'-') = chars.peek() {
                    // line comment: skip until newline
                    while let Some(&n) = chars.peek() {
                        chars.next();
                        if n == '\n' {
                            break;
                        }
                    }
                    buf.push(' ');
                } else {
                    buf.push(c);
                }
            }
            ';' if !in_single => {
                if !buf.trim().is_empty() {
                    out.push(buf.trim().to_string());
                }
                buf.clear();
            }
            _ => buf.push(c),
        }
    }
    if !buf.trim().is_empty() {
        out.push(buf.trim().to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_filename_up() {
        let m = parse_migration_filename(
            "020_raw_log_index.up.sql",
            Path::new("/tmp/020_raw_log_index.up.sql"),
        )
        .expect("should parse");
        assert_eq!(m.version, 20);
        assert_eq!(m.name, "raw_log_index");
        assert_eq!(m.direction, Direction::Up);
    }

    #[test]
    fn parse_filename_down() {
        let m =
            parse_migration_filename("001_users.down.sql", Path::new("/tmp/001_users.down.sql"))
                .expect("should parse");
        assert_eq!(m.version, 1);
        assert_eq!(m.direction, Direction::Down);
    }

    #[test]
    fn parse_filename_invalid() {
        assert!(parse_migration_filename("README.md", Path::new("/tmp/README.md")).is_none());
    }

    /// The scripts must resolve the same way whatever the process working
    /// directory is, so a configured application directory has to be an
    /// absolute anchor rather than a prefix the caller happens to start in.
    #[test]
    fn migrations_dir_anchors_on_the_application_directory() {
        assert_eq!(
            migrations_dir("/opt/cogneva"),
            Path::new("/opt/cogneva/crates/cog-storage/migrations")
        );
        // No application directory configured: nothing to anchor on, so the
        // relative path is returned unchanged instead of being invented.
        assert_eq!(
            migrations_dir(""),
            Path::new("crates/cog-storage/migrations")
        );
    }

    #[test]
    fn detect_driver_works() {
        assert_eq!(
            detect_driver("postgres://u:p@h/d").unwrap(),
            Driver::Postgres
        );
        assert_eq!(
            detect_driver("postgresql://u:p@h/d").unwrap(),
            Driver::Postgres
        );
        assert_eq!(detect_driver("mysql://u:p@h/d").unwrap(), Driver::Mysql);
        assert_eq!(detect_driver("mariadb://u:p@h/d").unwrap(), Driver::Mysql);
        assert!(detect_driver("oracle://u@h/d").is_err());
    }

    #[test]
    fn split_sql_simple() {
        let sql = "CREATE TABLE a (id INT); CREATE TABLE b (id INT);";
        let parts = split_sql_statements(sql);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].starts_with("CREATE TABLE a"));
    }

    #[test]
    fn split_sql_keeps_quoted_semicolons() {
        let sql = "INSERT INTO t (s) VALUES ('a; b'); SELECT 1;";
        let parts = split_sql_statements(sql);
        assert_eq!(parts.len(), 2);
        assert!(parts[0].contains("'a; b'"));
    }

    #[test]
    fn discover_workspace_postgres_migrations() {
        let dir = std::env::current_dir()
            .unwrap()
            .join("crates/cog-storage/migrations");
        if !dir.exists() {
            // Cargo runs tests from the package directory; recover.
            let alt = std::env::current_dir().unwrap().join("migrations");
            if alt.exists() {
                let migrations = discover_up_migrations(&alt, Driver::Postgres).unwrap();
                assert!(!migrations.is_empty());
                return;
            }
        }
        if dir.exists() {
            let migrations = discover_up_migrations(&dir, Driver::Postgres).unwrap();
            assert!(!migrations.is_empty());
        }
    }

    #[test]
    fn restore_replay_is_read_only_from_the_leading_comment_block() {
        let dir = tempfile::tempdir().unwrap();
        let declared = dir.path().join("194_declared.up.sql");
        std::fs::write(
            &declared,
            "-- Migration: 194\n-- restore-replay: true\nSELECT 1;\n",
        )
        .unwrap();
        let mentioned = dir.path().join("195_mentioned.up.sql");
        std::fs::write(&mentioned, "SELECT 1;\n-- restore-replay: true\n").unwrap();
        let disabled = dir.path().join("196_disabled.up.sql");
        std::fs::write(&disabled, "-- restore-replay: false\nSELECT 1;\n").unwrap();

        assert!(restore_replay_declared(&declared).unwrap());
        assert!(!restore_replay_declared(&mentioned).unwrap());
        assert!(!restore_replay_declared(&disabled).unwrap());
    }

    #[test]
    fn restore_replay_selects_every_declared_migration() {
        let dir = tempfile::tempdir().unwrap();
        let migration = |version, declared| Migration {
            version,
            name: format!("m{version}"),
            path: {
                let path = dir.path().join(format!("{version}.up.sql"));
                std::fs::write(
                    &path,
                    if declared {
                        "-- restore-replay: true\nSELECT 1;\n"
                    } else {
                        "SELECT 1;\n"
                    },
                )
                .unwrap();
                path
            },
            direction: Direction::Up,
        };
        let discovered = vec![
            migration(190, true),
            migration(191, true),
            migration(192, false),
            migration(193, true),
            migration(194, true),
        ];
        let selected: Vec<i64> = select_restore_replay_migrations(&discovered)
            .unwrap()
            .into_iter()
            .map(|m| m.version)
            .collect();
        assert_eq!(selected, vec![190, 191, 193, 194]);
    }
}
