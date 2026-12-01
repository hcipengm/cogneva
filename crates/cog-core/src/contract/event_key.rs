//! 签名钥匙事实的载荷。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyIssuedFact {
    pub key_id: String,
    pub purpose: String,
    #[serde(rename = "public_key")]
    pub public_key_b64: String,
    pub fingerprint: String,
    #[serde(skip)]
    pub actor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRotatedFact {
    pub key_id: String,
    pub previous_key_id: String,
    #[serde(rename = "public_key")]
    pub public_key_b64: String,
    pub fingerprint: String,
    pub overlap_until: Option<String>,
    #[serde(skip)]
    pub actor: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyRevokedFact {
    pub reason: String,
    #[serde(skip)]
    pub key_id: String,
    #[serde(skip)]
    pub actor: String,
}
