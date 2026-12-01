//! 存储压力事实的载荷。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoragePressureRaisedFact {
    pub triggered: String,
    pub unread: String,
    pub readings: String,
    pub at_millis: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoragePressureDecidedFact {
    pub decision: String,
    pub reason: String,
    pub at_millis: u64,
    #[serde(skip)]
    pub actor: String,
}
