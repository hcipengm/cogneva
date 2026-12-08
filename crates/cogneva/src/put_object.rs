//! `cogneva put-object <file> <key>`：把一个文件放进对象存储，读回逐字节核对，
//! 印出它的 sha256。
//!
//! 安装流程要先投放签名包，再由平台启动时从同一个对象存储装载。投放与装载之间若
//! 隔着一次「上传成功」的读数，那条读数说的只是写请求没报错：对象可能被截断、
//! 被另一个人覆盖、或在桶里根本没出现。所以这里写完立刻读回，逐字节相同才印出
//! 摘要；不同就退非零，调用方拿不到可供 `COGNEVA_PRINCIPLE_BUNDLE_SHA256` 的值。
//!
//! 印出的摘要与 key 是同一行 `key=<…> sha256=<…>`：安装脚本要拿这两个值去配环境，
//! 而校验与取值的对象必须是同一份字节。

use std::sync::Arc;

use cog_core::ObjectBackend;

pub async fn run_from_env() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args()
        .skip_while(|arg| arg != "put-object")
        .skip(1)
        .collect();
    let file = args
        .first()
        .ok_or("usage: cogneva put-object <file> <key>")?
        .clone();
    let key = args
        .get(1)
        .ok_or("usage: cogneva put-object <file> <key>")?
        .clone();
    let bytes = std::fs::read(&file).map_err(|error| format!("{file}: {error}"))?;
    let config = crate::config_loader::load();
    let backend = crate::object_store::backend(&config)?;
    let (summary, sha) = put_and_read_back(&backend, &key, &bytes).await?;
    println!(
        "key={} sha256={} bytes={} stored={}",
        key,
        sha,
        bytes.len(),
        summary
    );
    Ok(())
}

/// 写进去、读回来、逐字节比。返回 `(后端回的引用, sha256 hex)`。
///
/// 「写请求没报错」不是成功：这里只认读回来的字节与交出去的字节相同。读回来是
/// `None` 同样算失败——对象存储说写好了而按 key 取不到，调用方拿到的两格会一起
/// 说谎（key 在、sha 是交出去那份的）。
pub async fn put_and_read_back(
    backend: &Arc<dyn ObjectBackend>,
    key: &str,
    bytes: &[u8],
) -> Result<(String, String), Box<dyn std::error::Error>> {
    backend.ensure_ready().await?;
    let stored = backend.put(key, bytes).await?;
    let read_back = backend
        .get(key)
        .await?
        .ok_or_else(|| format!("{key} 写完之后读不回来：对象存储里没有这个 key"))?;
    if read_back != bytes {
        return Err(format!(
            "{key} 读回来的字节与交出去的不同（交 {}，回 {}）",
            bytes.len(),
            read_back.len()
        )
        .into());
    }
    Ok((stored, sha256_hex(bytes)))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    use cog_core::SFResult;

    #[derive(Default)]
    struct FakeObjects {
        objects: Mutex<HashMap<String, Vec<u8>>>,
        truncate_on_put: bool,
    }

    #[async_trait::async_trait]
    impl ObjectBackend for FakeObjects {
        async fn put(&self, key: &str, data: &[u8]) -> SFResult<String> {
            if self.truncate_on_put {
                let mut cut = data.to_vec();
                cut.truncate(data.len().saturating_sub(1));
                self.objects.lock().unwrap().insert(key.to_string(), cut);
                return Ok(format!("fake://{key}"));
            }
            self.objects
                .lock()
                .unwrap()
                .insert(key.to_string(), data.to_vec());
            Ok(format!("fake://{key}"))
        }

        async fn get(&self, key: &str) -> SFResult<Option<Vec<u8>>> {
            Ok(self.objects.lock().unwrap().get(key).cloned())
        }

        async fn delete(&self, key: &str) -> SFResult<()> {
            self.objects.lock().unwrap().remove(key);
            Ok(())
        }

        async fn presign_url(&self, key: &str, _expiry_secs: u64) -> SFResult<String> {
            Ok(format!("fake://{key}"))
        }

        async fn exists(&self, key: &str) -> SFResult<bool> {
            Ok(self.objects.lock().unwrap().contains_key(key))
        }

        async fn list(&self, prefix: Option<&str>) -> SFResult<Vec<String>> {
            let prefix = prefix.unwrap_or("");
            Ok(self
                .objects
                .lock()
                .unwrap()
                .keys()
                .filter(|key| key.starts_with(prefix))
                .cloned()
                .collect())
        }
    }

    /// 好路径：写进去、读回来一样，摘要就是这份字节的摘要。
    #[tokio::test]
    async fn the_summary_is_the_bytes_that_come_back() {
        let backend: Arc<dyn ObjectBackend> = Arc::new(FakeObjects::default());
        let bytes = b"sealed bundle";
        let (stored, sha) = put_and_read_back(&backend, "principles/bundle", bytes)
            .await
            .unwrap();
        assert_eq!(stored, "fake://principles/bundle");
        assert_eq!(sha, sha256_hex(bytes));
        assert_eq!(
            backend.get("principles/bundle").await.unwrap().unwrap(),
            bytes
        );
    }

    /// 坏路径：后端收下了却只存了一部分——读回不同就必须报错，不能把交出去那份的
    /// 摘要印出来。
    #[tokio::test]
    async fn a_truncated_write_does_not_get_a_digest() {
        let backend: Arc<dyn ObjectBackend> = Arc::new(FakeObjects {
            truncate_on_put: true,
            ..FakeObjects::default()
        });
        let error = put_and_read_back(&backend, "principles/bundle", b"sealed bundle")
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains("读回来的字节与交出去的不同"), "{error}");
    }
}
