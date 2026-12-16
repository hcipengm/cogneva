//! Where a Redis connection comes from.
//!
//! A deployment can either name redis directly (a URL) or let the sentinels
//! name the current master. The second form is asked again on every reconnect:
//! a sentinel failover moves the master to another host, and a process that
//! remembers the first answer keeps writing to a demoted replica. The endpoint
//! is therefore a source of clients, never a cached client.
//!
//! The sentinel list and the master name are deployment-level facts, read once
//! from `COGNEVA_REDIS_SENTINELS` (comma separated `host:port`) and
//! `COGNEVA_REDIS_MASTER_NAME`. The credentials and db number come from the
//! redis URL the deployment already carries, so there is one place to set them.

use std::str::FromStr;

/// A source of Redis clients.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// Connect to this URL directly.
    Url(String),
    /// Ask the sentinels which host is the master.
    Sentinel {
        sentinels: Vec<String>,
        master: String,
        username: Option<String>,
        password: Option<String>,
        db: i64,
    },
}

impl Endpoint {
    /// Build the endpoint the deployment declares: sentinels when their list is
    /// configured, the URL otherwise.
    pub fn from_env(url: &str) -> Self {
        let sentinels = std::env::var(cog_core::env::REDIS_SENTINELS).ok();
        let master = std::env::var(cog_core::env::REDIS_MASTER_NAME).ok();
        Self::from_settings(url, sentinels.as_deref(), master.as_deref())
    }

    /// The same decision, with the deployment facts passed in: tests read this
    /// instead of mutating the process environment, which is one variable
    /// shared by every test thread and made an unrelated mock pick sentinel
    /// mode for the length of the test that set it.
    pub fn from_settings(url: &str, sentinels: Option<&str>, master: Option<&str>) -> Self {
        let sentinels: Vec<String> = sentinels
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|entry| !entry.is_empty())
            .map(str::to_string)
            .collect();
        if sentinels.is_empty() {
            return Endpoint::Url(url.to_string());
        }
        let master = master
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("cogneva-master")
            .to_string();
        let (username, password, db) = match redis::ConnectionInfo::from_str(url) {
            Ok(info) => (info.redis.username, info.redis.password, info.redis.db),
            Err(_) => (None, None, 0),
        };
        Endpoint::Sentinel {
            sentinels,
            master,
            username,
            password,
            db,
        }
    }

    /// Check the URL parses without opening a connection. Every storage
    /// constructor still has to reject a malformed declaration at build time;
    /// asking a sentinel would be a network attempt, and a face that can only
    /// be built against a live sentinel is a face a process loses when it
    /// starts one second early.
    pub fn validate(url: &str) -> redis::RedisResult<()> {
        redis::ConnectionInfo::from_str(url).map(|_| ())
    }

    /// A client for the master as of this call. In sentinel mode this asks the
    /// sentinels every time, which is what makes a failover visible.
    pub async fn client(&self) -> redis::RedisResult<redis::Client> {
        match self {
            Endpoint::Url(url) => redis::Client::open(url.as_str()),
            Endpoint::Sentinel {
                sentinels,
                master,
                username,
                password,
                db,
            } => {
                let (host, port) = lookup_master(sentinels, master).await?;
                let info = redis::ConnectionInfo {
                    addr: redis::ConnectionAddr::Tcp(host, port),
                    redis: redis::RedisConnectionInfo {
                        db: *db,
                        username: username.clone(),
                        password: password.clone(),
                        ..Default::default()
                    },
                };
                redis::Client::open(info)
            }
        }
    }
}

/// Ask each sentinel in turn which host is the master. First answer wins; a
/// sentinel that is down or answers for an unknown master is skipped, so one
/// lost sentinel does not make redis unreachable for this process.
async fn lookup_master(sentinels: &[String], master: &str) -> redis::RedisResult<(String, u16)> {
    let mut last: Option<redis::RedisError> = None;
    for sentinel in sentinels {
        let client = match redis::Client::open(format!("redis://{sentinel}/")) {
            Ok(client) => client,
            Err(e) => {
                last = Some(e);
                continue;
            }
        };
        // 一次查询也要走可重建的构造：sentinel 查询用的是同一个预算形状，
        // 直接拿多路复用连接在这个工作区里是禁止的（连接死掉不会换）。
        match crate::redis::connect::connect_with(
            &client,
            crate::redis::connect::RedisConnectBudget::from_env(),
        )
        .await
        {
            Ok(mut connection) => {
                let answer: redis::RedisResult<(String, u16)> = redis::cmd("SENTINEL")
                    .arg("GET-MASTER-ADDR-BY-NAME")
                    .arg(master)
                    .query_async(&mut connection)
                    .await;
                match answer {
                    Ok((host, port)) if !host.is_empty() => return Ok((host, port)),
                    Ok(_) => {
                        last = Some(redis::RedisError::from((
                            redis::ErrorKind::ResponseError,
                            "sentinel does not know the master",
                        )))
                    }
                    Err(e) => last = Some(e),
                }
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| {
        redis::RedisError::from((
            redis::ErrorKind::InvalidClientConfig,
            "no sentinel address is configured",
        ))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// The sentinel list is a deployment fact; the credentials and db come from
    /// the URL the deployment already carries, so both spellings agree.
    #[test]
    fn sentinels_take_over_from_the_url_only_when_declared() {
        assert_eq!(
            Endpoint::from_settings("redis://:pw@redis:6379/2", None, None),
            Endpoint::Url("redis://:pw@redis:6379/2".into())
        );

        assert_eq!(
            Endpoint::from_settings(
                "redis://user:pw@redis:6379/2",
                Some("10.0.0.1:26379, 10.0.0.2:26379"),
                Some("cogneva-master"),
            ),
            Endpoint::Sentinel {
                sentinels: vec!["10.0.0.1:26379".into(), "10.0.0.2:26379".into()],
                master: "cogneva-master".into(),
                username: Some("user".into()),
                password: Some("pw".into()),
                db: 2,
            }
        );
    }

    #[tokio::test]
    async fn a_url_endpoint_opens_the_client_it_names() {
        let endpoint = Endpoint::Url("redis://127.0.0.1:6379".into());
        assert!(endpoint.client().await.is_ok());
    }

    /// The deployment facts are read from the two names the chart injects;
    /// credentials and db still come from the URL. This is the only place the
    /// environment is read, so a constructor that opens a raw client bypasses
    /// the whole failover contract.
    #[test]
    fn from_env_reads_the_declared_sentinels() {
        let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        std::env::set_var(
            cog_core::env::REDIS_SENTINELS,
            "redis-sentinel.cogneva.svc:26379",
        );
        std::env::set_var(cog_core::env::REDIS_MASTER_NAME, "cogneva-master");

        assert_eq!(
            Endpoint::from_env("redis://:pw@redis:6379/2"),
            Endpoint::Sentinel {
                sentinels: vec!["redis-sentinel.cogneva.svc:26379".into()],
                master: "cogneva-master".into(),
                username: None,
                password: Some("pw".into()),
                db: 2,
            }
        );

        std::env::remove_var(cog_core::env::REDIS_SENTINELS);
        std::env::remove_var(cog_core::env::REDIS_MASTER_NAME);
    }

    /// The bypasses named in D4 all construct through this module. A later
    /// `redis::Client::open(redis_url)` in one of these files would silently
    /// reintroduce the fixed-endpoint failure after a sentinel promotion.
    #[test]
    fn every_storage_constructor_goes_through_the_endpoint() {
        let sources = [
            ("redis/kv.rs", include_str!("kv.rs")),
            ("redis/backend.rs", include_str!("backend.rs")),
            ("redis/registry.rs", include_str!("registry.rs")),
            ("dlq.rs", include_str!("../dlq.rs")),
            ("plugin.rs", include_str!("../plugin.rs")),
            (
                "backends/redis_state.rs",
                include_str!("../backends/redis_state.rs"),
            ),
            ("wal/mod.rs", include_str!("../wal/mod.rs")),
        ];
        for (name, source) in sources {
            assert!(
                !source.contains("redis::Client::open"),
                "{name} opens a raw URL client; construct it through Endpoint::from_env"
            );
        }

        for (name, source) in &sources[1..] {
            assert!(
                source.contains("Endpoint::from_env")
                    || source.contains("RedisConnection::from_url_with_budget"),
                "{name} does not name the sentinel-aware endpoint"
            );
        }
        assert!(
            sources[0].1.contains("Endpoint::validate")
                && sources[0].1.contains("RedisConnection::from_url_with_budget"),
            "redis/kv.rs no longer validates the URL and hands the endpoint to the reconnecting channel"
        );
    }
}
