//! 启动时装载原则密封包：验签、核哈希、解包，然后把索引留在进程里。
//!
//! 装载与取材分开：这里只把**索引**（每条原则的 slug、载体哈希、门路径、主题）
//! 读进内存，不花任何模型 token；正文按批取用是生成侧的事。未配置或装载失败时
//! 语料为空——生成侧拿不到未经验签的内容，这是失败关闭，不是静默降级。

use std::sync::{Arc, OnceLock};

use cog_core::PrincipleBundle;

static CORPUS: OnceLock<Arc<PrincipleBundle>> = OnceLock::new();

/// 装好的语料；`None` 是没配置或没装成。
pub fn corpus() -> Option<Arc<PrincipleBundle>> {
    CORPUS.get().cloned()
}

pub use cog_core::{paths_in, select_for_paths};

/// 此刻能验包的钥匙：已签发或已轮换，且没被吊销；轮换带重叠期的，过了重叠期就不再验。
pub fn candidate_keys(
    rows: &[cog_core::KeyRow],
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<String> {
    rows.iter()
        .filter(|row| row.state == "issued" || row.state == "rotated")
        .filter(|row| match row.overlap_until.as_deref() {
            Some(until) => chrono::DateTime::parse_from_rfc3339(until)
                .map(|time| time.with_timezone(&chrono::Utc) > now)
                .unwrap_or(true),
            None => true,
        })
        .map(|row| row.public_key_b64.clone())
        .filter(|key| !key.is_empty())
        .collect()
}

/// 验过这个包的是哪一把钥（按公钥对回 key id）。
///
/// 有了这一格，吊销一把钥之前就能回答「哪些包会因此再也验不过」——今天装载路径
/// 只记「验过了」，没记「是谁验的」，吊销的影响面就只能靠猜。
pub fn verifier_key_id(rows: &[cog_core::KeyRow], public_key_b64: &str) -> Option<String> {
    rows.iter()
        .find(|row| row.public_key_b64 == public_key_b64)
        .map(|row| row.key_id.clone())
}

/// 三个环境变量：包在对象存储里的 key、包原文的 sha256、发布公钥（base64）。
pub const BUNDLE_KEY_ENV: &str = "COGNEVA_PRINCIPLE_BUNDLE_KEY";
pub const BUNDLE_SHA_ENV: &str = "COGNEVA_PRINCIPLE_BUNDLE_SHA256";
pub const BUNDLE_PUBKEY_ENV: &str = "COGNEVA_PRINCIPLE_BUNDLE_PUBKEY";

/// 按环境变量装载一次。返回装进来的原则条数；`None` 是没配置。
/// 密封包里的原则 → 账上的声明行。只做字段搬运，不补不猜。
///
/// 包是签过名的正本：装载器验签、核 sha256 之后，把每一条按原样落成声明行；
/// 账因此是包的投影，而不是某个宿主推送客户端的内存副本。
pub fn readings_from_bundle(bundle: &PrincipleBundle) -> Vec<cog_core::PrincipleReading> {
    bundle
        .principles
        .iter()
        .map(|p| cog_core::PrincipleReading {
            slug: p.slug.clone(),
            themes: p.themes.clone(),
            applies_to_paths: p.applies_to_paths.clone(),
            cross_cutting: p.cross_cutting,
            source: p.source.clone(),
            lead: Some(p.lead.clone()),
            body: Some(p.body.clone()),
            carrier_path: Some(p.carrier_path.clone()),
            carrier_sha256: Some(p.carrier_sha256.clone()),
            host_gate: p.host_gate.clone(),
            where_red: p.where_red.clone(),
            check_kind: p
                .check_kind
                .as_deref()
                .and_then(cog_core::PrincipleCheckKind::parse),
            priority: p.priority.as_deref().and_then(|word| {
                cog_core::ChangePriority::ALL
                    .into_iter()
                    .find(|band| band.as_str() == word)
            }),
        })
        .collect()
}

/// 包里点了名、账上却没有的 slug：装载器写完之后立刻读回答的那一问。
///
/// 没有它，「验过的包装进了语料」与「每一行都到了账上」是两件事，而第二件才是
/// N106 的验收：声明只从包来，包里的每一条都要能被账读到。少的那几条在这里点名。
pub fn missing_from_bundle(bundle: &PrincipleBundle, present: &[String]) -> Vec<String> {
    let have: std::collections::HashSet<&str> = present.iter().map(String::as_str).collect();
    bundle
        .principles
        .iter()
        .map(|p| p.slug.as_str())
        .filter(|slug| !have.contains(slug))
        .map(str::to_string)
        .collect()
}

/// 把验过的包物化成账上的声明行；写不进去只记一条 warn，语料照装。
async fn declare_bundle(bundle: &PrincipleBundle) {
    use cog_core::PrincipleLedgerStore as _;
    let Ok(database) = std::env::var(cog_core::env::DATABASE_URL) else {
        return;
    };
    let pool = match sqlx::PgPool::connect(&database).await {
        Ok(pool) => pool,
        Err(error) => {
            tracing::warn!(error = %error, "principle bundle verified but the ledger is unreachable");
            return;
        }
    };
    let store = cog_storage::PostgresPrincipleLedgerStore::new(pool);
    let readings = readings_from_bundle(bundle);
    match store.declare(&readings).await {
        Ok(moved) => {
            tracing::info!(
                principles = readings.len(),
                moved,
                "principle bundle declared"
            );
            // 写完之后读回：包里每一条都要在账上，「投过」与「账上有」是两件事。
            match store.slugs().await {
                Ok(slugs) => {
                    let missing = missing_from_bundle(bundle, &slugs);
                    if missing.is_empty() {
                        tracing::info!(
                            slug_count = slugs.len(),
                            "every declared principle is on the account"
                        );
                    } else {
                        tracing::error!(
                            missing = missing.len(),
                            first = %missing[0],
                            "principle bundle declared but the account is missing slugs"
                        );
                    }
                }
                Err(error) => tracing::warn!(
                    error = %error,
                    "principle bundle declared but the account could not be read back"
                ),
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "principle bundle verified but its declarations did not land")
        }
    }
}

pub async fn load_and_install() -> Result<Option<usize>, Box<dyn std::error::Error>> {
    let (Ok(key), Ok(sha), Ok(pubkey)) = (
        std::env::var(BUNDLE_KEY_ENV),
        std::env::var(BUNDLE_SHA_ENV),
        std::env::var(BUNDLE_PUBKEY_ENV),
    ) else {
        return Ok(None);
    };
    // 候选钥匙：流上没被吊销的那几把；环境里点名的那把也加上（首次部署时流上还
    // 没有密钥事实）。验包时逐个试，验过即用。
    let mut candidates: Vec<String> = vec![pubkey.clone()];
    let mut key_rows: Vec<cog_core::KeyRow> = Vec::new();
    if let Ok(database) = std::env::var(cog_core::env::DATABASE_URL) {
        if let Ok(pool) = sqlx::PgPool::connect(&database).await {
            match cog_storage::keys(&pool).await {
                Ok(rows) => {
                    candidates.extend(candidate_keys(&rows, chrono::Utc::now()));
                    key_rows = rows;
                }
                Err(error) => {
                    tracing::warn!(error = %error, "key list unreadable; using the configured key")
                }
            }
        }
    }
    candidates.dedup();

    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let Some(bytes) = backend.get(&key).await? else {
        return Err(format!("principle bundle {key} is not in the object store").into());
    };
    let mut last_error = String::from("no candidate key opened the bundle");
    let mut bundle = None;
    let mut verified_with: Option<String> = None;
    for key in &candidates {
        match cog_core::load_bundle(&bytes, key, &sha) {
            Ok(parsed) => {
                verified_with = Some(key.clone());
                bundle = Some(parsed);
                break;
            }
            Err(error) => last_error = error,
        }
    }
    if let Some(ref key) = verified_with {
        tracing::info!(
            key_id = %verifier_key_id(&key_rows, key).unwrap_or_else(|| "unlisted".into()),
            "principle bundle verified with this key"
        );
    }
    let bundle = bundle.ok_or_else(|| format!("principle bundle refused: {last_error}"))?;
    let count = bundle.principles.len();
    declare_bundle(&bundle).await;
    // 装过就不再换：运行中换包会让同一批里前后两条原则来自两个版本。
    cog_core::ignore_lost!(CORPUS.set(Arc::new(bundle)));
    Ok(Some(count))
}

/// 用这组候选钥重验一次原则密封包：若再也验不过，返回包在对象存储里的名字。
///
/// 吊销前调它：`None` 是「没有配置包」或「剩下的钥仍能打开它」；`Some(key)` 才是
/// 「这一吊销会让这个包再也验不过」——那是动手前必须点名的事。
pub async fn bundle_lost_after_revocation(
    candidates: &[String],
) -> Result<Option<String>, Box<dyn std::error::Error>> {
    let (Ok(key), Ok(sha)) = (std::env::var(BUNDLE_KEY_ENV), std::env::var(BUNDLE_SHA_ENV)) else {
        return Ok(None);
    };
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let Some(bytes) = backend.get(&key).await? else {
        return Ok(None);
    };
    for public_key in candidates {
        if cog_core::load_bundle(&bytes, public_key, &sha).is_ok() {
            return Ok(None);
        }
    }
    Ok(Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cog_core::BundledPrinciple;

    fn item(slug: &str, themes: &[&str], gate: Option<&str>) -> BundledPrinciple {
        BundledPrinciple {
            slug: slug.into(),
            source: "list-principles.sh".into(),
            lead: "l".into(),
            carrier_path: "memory/x.md".into(),
            carrier_sha256: "0".repeat(64),
            host_gate: None,
            where_red: gate.map(str::to_string),
            check_kind: None,
            priority: None,
            themes: themes.iter().map(|t| t.to_string()).collect(),
            applies_to_paths: Vec::new(),
            cross_cutting: false,
            body: "b".into(),
        }
    }

    /// 包里的每一格原样搬到声明行：账是包的投影，不是另一份解释。
    #[test]
    fn the_bundle_maps_every_declaration_field() {
        let mut p = item("p-one", &["t"], Some("where-red"));
        p.host_gate = Some("host-gate".into());
        p.check_kind = Some("tree".into());
        p.priority = Some("p1".into());
        let bundle = PrincipleBundle {
            version: 1,
            built_at: "2026-12-02T00:00:00Z".into(),
            principles: vec![p],
        };
        let readings = readings_from_bundle(&bundle);
        assert_eq!(readings.len(), 1);
        let r = &readings[0];
        assert_eq!(r.slug, "p-one");
        assert_eq!(r.source, "list-principles.sh");
        assert_eq!(r.lead.as_deref(), Some("l"));
        assert_eq!(r.carrier_path.as_deref(), Some("memory/x.md"));
        assert_eq!(r.carrier_sha256.as_deref(), Some("0".repeat(64).as_str()));
        assert_eq!(r.host_gate.as_deref(), Some("host-gate"));
        assert_eq!(r.where_red.as_deref(), Some("where-red"));
        assert_eq!(r.check_kind, Some(cog_core::PrincipleCheckKind::Tree));
        assert_eq!(r.priority, Some(cog_core::ChangePriority::P1));
        assert_eq!(r.themes, vec!["t".to_string()]);
        assert_eq!(r.body.as_deref(), Some("b"));
    }

    /// 包里点名而账上没有的那几条要能被点出来；一条不少时是空的。
    #[test]
    fn the_bundle_read_back_names_what_the_account_is_missing() {
        let bundle = PrincipleBundle {
            version: 1,
            built_at: "2026-12-05T00:00:00Z".into(),
            principles: vec![item("p-one", &["t"], None), item("p-two", &["t"], None)],
        };
        assert!(missing_from_bundle(&bundle, &["p-one".into(), "p-two".into()]).is_empty());
        assert_eq!(
            missing_from_bundle(&bundle, &["p-one".into()]),
            vec!["p-two".to_string()]
        );
        assert_eq!(
            missing_from_bundle(&bundle, &[]),
            vec!["p-one".to_string(), "p-two".to_string()]
        );
    }

    #[test]
    fn revoked_and_expired_keys_are_not_candidates() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-11-25T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let row = |id: &str, state: &str, overlap: Option<&str>| cog_core::KeyRow {
            key_id: id.into(),
            purpose: "signing".into(),
            public_key_b64: format!("key-{id}"),
            fingerprint: "fp".into(),
            state: state.into(),
            overlap_until: overlap.map(str::to_string),
            revoked_reason: None,
        };
        let rows = vec![
            row("a", "issued", None),
            row("b", "rotated", Some("2026-12-01T00:00:00Z")),
            row("c", "rotated", Some("2026-11-01T00:00:00Z")),
            row("d", "revoked", None),
        ];
        let keys = candidate_keys(&rows, now);
        assert_eq!(keys, vec!["key-a".to_string(), "key-b".to_string()]);
    }

    #[test]
    fn selection_matches_by_theme_or_gate_prefix_and_nothing_else() {
        let bundle = PrincipleBundle {
            version: cog_core::BUNDLE_VERSION,
            built_at: "2026-11-25T00:00:00Z".into(),
            principles: vec![
                item("by-theme", &["cog-agent/src/context"], None),
                item("by-gate", &[], Some("crates/cog-agent/tests/x.rs")),
                item("unrelated", &["memory"], Some("crates/cog-eval/tests/y.rs")),
            ],
        };
        let touched = vec!["crates/cog-agent/src/context.rs".to_string()];
        let picked: Vec<&str> = select_for_paths(&bundle, &touched)
            .into_iter()
            .map(|item| item.slug.as_str())
            .collect();
        assert_eq!(picked, vec!["by-gate", "by-theme"]);
        assert!(select_for_paths(&bundle, &[]).is_empty());
    }
    /// 验过包的那把钥要能对回 key id；对不上的明说没有这一行。
    #[test]
    fn the_verifying_key_maps_back_to_its_key_id() {
        let row = cog_core::KeyRow {
            key_id: "k-1".into(),
            purpose: "principle-bundle".into(),
            public_key_b64: "PUB".into(),
            fingerprint: "fp".into(),
            state: "issued".into(),
            overlap_until: None,
            revoked_reason: None,
        };
        assert_eq!(
            verifier_key_id(std::slice::from_ref(&row), "PUB").as_deref(),
            Some("k-1")
        );
        assert_eq!(verifier_key_id(&[row], "OTHER"), None);
    }
}
