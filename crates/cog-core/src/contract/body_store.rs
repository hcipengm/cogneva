//! principle: feedback_a_bound_reading_is_not_the_population_it_governs
//!
//! 流式正文的落点：每收到一块就写一块，结束时封口。
//!
//! 契约在 core（网关与存储各自依赖它，谁也不依赖谁）；实现在 `cog-storage`（PG 大对象），
//! 接线在装配层。
//!
//! 三条形状：
//! - `open` 拿到一个句柄；句柄活着的期间每一块都写进去；
//! - `seal` 封口并给出 `(sha256, bytes)`——**这两个数是「无损」的判据**：与上游字节算出的
//!   哈希相等才算没有丢；
//! - 没有 `seal` 的句柄就是「未封口」：崩溃留下的半段在读面上与完整正文分得开。

use async_trait::async_trait;

use crate::SFResult;

/// 一段正文的句柄。
#[async_trait]
pub trait BodyWriter: Send + Sync {
    /// 写一块。块就是这一拍收到的字节，不合并、不切分。
    async fn write(&self, chunk: &[u8]) -> SFResult<()>;

    /// 这段大对象的 oid：行里存的指针就是它。
    fn oid(&self) -> u32;

    /// 封口：返回 `(sha256, 总字节)`。
    async fn seal(&self) -> SFResult<(String, u64)>;

    /// 丢掉这段没写成的正文。
    ///
    /// 只在**写入口自己知道这一份不完整、而且字节另外还有一份**时调用（写入失败退回
    /// 内存攒着的那条路）。不调它，库里就留一段谁也不引用的字节，而孤儿扫描会把
    /// 「进程崩在中途」与「一次被处理掉的写失败」读成同一件事。
    ///
    /// 崩溃不走这条路：进程死掉时没人调它，已到达的字节留在库里，那正是要留下的现场。
    async fn discard(&self) -> SFResult<()>;
}

/// 开一段正文。
#[async_trait]
pub trait BodyStore: Send + Sync {
    async fn open(&self) -> SFResult<Box<dyn BodyWriter>>;

    /// 按 oid 读回整段已封口正文。
    ///
    /// 续跑从事件载荷里的指针取回正文时走这里；只在续跑/取证路径上调用，
    /// 不在窗口读的热路径上。
    async fn read(&self, oid: u32) -> SFResult<Vec<u8>>;
}

/// 事件 `artifact` 字段里指向大对象正文的指针前缀。
pub const BODY_ARTIFACT_PREFIX: &str = "pg_largeobject:";

/// 把一个正文大对象 oid 写成事件载荷里的指针字符串。
pub fn body_artifact(oid: u32) -> String {
    format!("{BODY_ARTIFACT_PREFIX}{oid}")
}

/// 从事件载荷的指针字符串读回大对象 oid；不是这个前缀就返回 `None`。
pub fn body_oid_from_artifact(uri: &str) -> Option<u32> {
    uri.strip_prefix(BODY_ARTIFACT_PREFIX)?.parse().ok()
}

/// 一段已封口正文的指针与封口读数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyRef {
    pub oid: u32,
    pub sha256: String,
    pub bytes: u64,
}

/// 把整段字节写进正文载体并封口：写失败丢弃半段，成功给出 oid 与封口读数。
pub async fn store_body(store: &dyn BodyStore, bytes: &[u8]) -> SFResult<BodyRef> {
    let writer = store.open().await?;
    if let Err(e) = writer.write(bytes).await {
        let _ = writer.discard().await;
        return Err(e);
    }
    let oid = writer.oid();
    match writer.seal().await {
        Ok((sha256, bytes)) => Ok(BodyRef { oid, sha256, bytes }),
        Err(e) => {
            let _ = writer.discard().await;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_body_artifact_pointer_round_trips_its_oid() {
        let uri = body_artifact(42);
        assert_eq!(body_oid_from_artifact(&uri), Some(42));
        assert_eq!(body_oid_from_artifact("artifact://ns/id"), None);
        assert_eq!(body_oid_from_artifact("pg_largeobject:not-a-number"), None);
    }
}
