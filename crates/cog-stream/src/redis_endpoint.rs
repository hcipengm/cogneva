//! Where a Redis connection comes from.
//!
//! A deployment can either name redis directly (a URL) or let the sentinels
//! name the current master. The second form is asked again on every reconnect:
//! a sentinel failover moves the master to another host, and a process that
//! remembers the first answer keeps writing to a demoted replica. The endpoint
//! is therefore a source of clients, never a cached client.
//!
//! Twin of the storage crate's endpoint (a shared home for it is the eventual
//! shape; both crates own a redis feature and must not depend on each other).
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
        match crate::redis::connect_with(&client, cog_core::config::RedisConnectBudget::from_env())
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
            Err(e) => {
                last = Some(redis::RedisError::from((
                    redis::ErrorKind::IoError,
                    "sentinel lookup could not connect",
                    e.to_string(),
                )))
            }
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
}
