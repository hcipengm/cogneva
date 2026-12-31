//! 密钥提供者契约。具体来源实现与日志脱敏属于装配根。

/// 统一密钥提供者契约。
#[async_trait::async_trait]
pub trait SecretProvider: Send + Sync {
    /// 提供者名称（用于诊断日志）。
    fn name(&self) -> &'static str;
    /// 按引用读取密钥；未找到返回 `Ok(None)`。
    async fn get(&self, reference: &str) -> crate::SFResult<Option<String>>;
}
