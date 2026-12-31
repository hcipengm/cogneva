//! 集群内恢复的状态契约。
//!
//! 恢复 Job 会先缩掉网关与其它写者，所以恢复进行中页面会断线。进度不能只靠
//! 进程内的状态或日志猜：网关重新起来之后、以及失败后重跑时，读到的必须是同一份
//! 落在数据卷上的事实。这里只声明文件形状与原子读写，上传、启动 Job 和恢复编排
//! 各自持有其中一段写权限。

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};

use crate::atomic_write::{write_json, Durability};
use crate::{SFError, SFResult};

pub const RESTORE_DIR: &str = "exports/restore";
pub const RESTORE_STATE_FILE: &str = "state.json";
// cap: fixed — 分块上传的协议块：浏览器与服务端共用同一份声明，块大小必须小于网关请求体上限
pub const RESTORE_UPLOAD_CHUNK_BYTES: usize = 8 * 1024 * 1024;
pub const RESTORE_JOB_LABEL_KEY: &str = "cogneva.io/backup-restore";
pub const RESTORE_JOB_LABEL_VALUE: &str = "manual";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestorePhase {
    Uploaded,
    Starting,
    Quiescing,
    Restoring,
    Resuming,
    Verifying,
    Complete,
    Failed,
}

impl RestorePhase {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Complete | Self::Failed)
    }
}

/// 一次恢复在数据卷上的持久状态。
///
/// `original_replicas` 在缩容之前写入，并在后续重跑中原样保留：上一次失败留下的
/// 0 副本不是原始数，把它读回成原始数会让重跑永远放不出业务。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreState {
    pub package: String,
    pub package_bytes: u64,
    #[serde(default)]
    pub package_sha256: Option<String>,
    pub phase: RestorePhase,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub original_replicas: BTreeMap<String, u32>,
    #[serde(default)]
    pub standby_was_suspended: bool,
    pub updated_at: String,
}

impl RestoreState {
    pub fn new(package: String, package_bytes: u64, package_sha256: Option<String>) -> Self {
        Self {
            package,
            package_bytes,
            package_sha256,
            phase: RestorePhase::Uploaded,
            job: None,
            error: None,
            message: None,
            original_replicas: BTreeMap::new(),
            standby_was_suspended: false,
            updated_at: now(),
        }
    }

    pub fn dir() -> PathBuf {
        crate::paths::data_path(RESTORE_DIR)
    }

    pub fn path() -> PathBuf {
        Self::dir().join(RESTORE_STATE_FILE)
    }

    pub fn load() -> SFResult<Option<Self>> {
        let path = Self::path();
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(SFError::IO(format!("read {}: {error}", path.display())));
            }
        };
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| SFError::IO(format!("parse {}: {error}", path.display())))
    }

    pub fn save(&mut self) -> SFResult<()> {
        self.updated_at = now();
        write_json(&Self::path(), self, Durability::SurvivesPowerLoss)
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_phase_round_trips_through_its_wire_name() {
        let json = serde_json::to_string(&RestorePhase::Complete).unwrap();
        assert_eq!(json, "\"complete\"");
        assert_eq!(
            serde_json::from_str::<RestorePhase>(&json).unwrap(),
            RestorePhase::Complete
        );
    }

    #[test]
    fn a_new_state_keeps_the_uploaded_bytes_and_starts_with_no_original_replicas() {
        let state = RestoreState::new("cogneva-backup-x.tar.zst".into(), 42, Some("abc".into()));
        assert_eq!(state.phase, RestorePhase::Uploaded);
        assert!(state.original_replicas.is_empty());
        assert_eq!(state.package_bytes, 42);
    }
}
