//! 擦除事实的载荷。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactedFact {
    #[serde(rename = "body_oid")]
    pub oid: Option<u32>,
    pub artifact: Option<String>,
    pub sha256: String,
    pub bytes: u64,
    pub reason: String,
    #[serde(skip)]
    pub actor: String,
}
