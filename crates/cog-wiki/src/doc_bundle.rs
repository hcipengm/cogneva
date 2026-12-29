//! The design-document bundle a host-side projector builds from the private
//! document repository and feeds into the runtime.
//!
//! The runtime never needs the private repository's path or credentials: the
//! projector reads that repository where it lives and sends this bundle (one
//! JSON document per projection run) into the runtime. Every entry is
//! self-verifying: its declared sha256 must equal the exact bytes it carries,
//! its path must stay under one of the allowed document roots, and one path
//! may appear only once in a bundle.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use cog_core::{SFError, SFResult};

use crate::design_doc::safe_doc_path;

/// Bundle format version. Unknown versions are refused rather than guessed.
// cap: fixed — 协议版本号：文件格式的版本由这个包自己的 schema 约定，不是可衡量后调整的界
// keep: 删掉后未知版本的分包没法被拒收，跨版本内容会被当成同一种格式解析
pub const BUNDLE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleDocument {
    /// Repository-relative path (same spelling as `Task.design_docs.doc_path`).
    pub doc_path: String,
    /// Revision of the private repository this document was read at.
    pub source_rev: String,
    /// Lowercase hex sha256 of `content`'s exact bytes.
    pub sha256: String,
    /// The document's exact UTF-8 bytes.
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesignDocBundle {
    pub version: u32,
    pub documents: Vec<BundleDocument>,
}

impl DesignDocBundle {
    /// Parse and validate a bundle from its exact JSON bytes.
    pub fn parse(bytes: &[u8]) -> SFResult<Self> {
        let bundle: DesignDocBundle = serde_json::from_slice(bytes).map_err(|e| {
            SFError::Validation(format!("design-doc bundle is not valid JSON: {e}"))
        })?;
        if bundle.version != BUNDLE_VERSION {
            return Err(SFError::Validation(format!(
                "design-doc bundle version {} is not supported (expected {BUNDLE_VERSION})",
                bundle.version
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for doc in &bundle.documents {
            safe_doc_path(&doc.doc_path)?;
            if doc.source_rev.trim().is_empty() {
                return Err(SFError::Validation(format!(
                    "design-doc bundle entry {} has no source_rev",
                    doc.doc_path
                )));
            }
            let actual: String = Sha256::digest(doc.content.as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            if actual != doc.sha256 {
                return Err(SFError::Validation(format!(
                    "design-doc bundle entry {} has sha256 {}, but its bytes hash to {actual}",
                    doc.doc_path, doc.sha256
                )));
            }
            if !seen.insert(doc.doc_path.clone()) {
                return Err(SFError::Validation(format!(
                    "design-doc bundle carries {} more than once",
                    doc.doc_path
                )));
            }
        }
        Ok(bundle)
    }

    /// Serialize deterministically for the projector and its tests.
    pub fn to_json(&self) -> SFResult<String> {
        serde_json::to_string(self).map_err(|e| {
            SFError::Validation(format!("design-doc bundle cannot be serialized: {e}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> DesignDocBundle {
        let content = "hello design";
        DesignDocBundle {
            version: BUNDLE_VERSION,
            documents: vec![BundleDocument {
                doc_path: "specs/one.md".into(),
                source_rev: "abc123".into(),
                sha256: Sha256::digest(content.as_bytes())
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect(),
                content: content.into(),
            }],
        }
    }

    #[test]
    fn a_well_formed_bundle_parses() {
        let text = bundle().to_json().unwrap();
        let parsed = DesignDocBundle::parse(text.as_bytes()).unwrap();
        assert_eq!(parsed.documents.len(), 1);
    }

    #[test]
    fn a_bundle_with_modified_bytes_is_refused() {
        let mut broken = bundle();
        broken.documents[0].content = "tampered".into();
        let text = serde_json::to_string(&broken).unwrap();
        assert!(DesignDocBundle::parse(text.as_bytes()).is_err());
    }

    #[test]
    fn a_bundle_with_a_duplicate_or_unsafe_path_is_refused() {
        let mut duplicate = bundle();
        duplicate.documents.push(duplicate.documents[0].clone());
        let text = serde_json::to_string(&duplicate).unwrap();
        assert!(DesignDocBundle::parse(text.as_bytes()).is_err());

        let mut unsafe_path = bundle();
        unsafe_path.documents[0].doc_path = "../outside.md".into();
        let text = serde_json::to_string(&unsafe_path).unwrap();
        assert!(DesignDocBundle::parse(text.as_bytes()).is_err());
    }

    #[test]
    fn an_unknown_version_is_refused() {
        let mut future = bundle();
        future.version = BUNDLE_VERSION + 1;
        let text = serde_json::to_string(&future).unwrap();
        assert!(DesignDocBundle::parse(text.as_bytes()).is_err());
    }
}
