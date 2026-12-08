//! 命令行工具取对象存储的那一条路：配置 + 出站客户端。
//!
//! 平台进程里，客户端是插件上下文发出来的（`cog-storage` 的装配层去吃
//! `HttpClient`）；独立命令没有插件上下文，早先这里传的是 `None`——`local-fs`
//! 用得上它，`s3`/`seaweedfs` 却在构造时就拒：「needs an HttpClient」。于是投放与
//! 装载这两步在本地盘上有、在真部署上必坏，且坏在一条配置判词上，读的人不会把它
//! 归到「命令少造了一个客户端」。这里把客户端造出来，两条路各自只剩「拿后端」。

use std::sync::Arc;

use cog_core::ObjectBackend;

/// 按当前配置造出这个进程该用的对象存储后端。
///
/// 客户端配置读不到或造不出时**只降级到 `None`**：`local-fs` 不需要它，而 `s3`
/// 一类会在 `build_object_backend` 里以「缺客户端」拒掉——那条判词比这里假装
/// 造一个能用的客户端清楚（后者只会在第一次请求时以网络错误出现）。
pub fn backend(
    config: &crate::config_loader::AppConfig,
) -> cog_core::SFResult<Arc<dyn ObjectBackend>> {
    let http: Option<Arc<dyn cog_core::HttpClient>> = cog_net::HttpClientConfig::load()
        .ok()
        .and_then(|config| cog_net::ReqwestHttpClient::from_config(&config).ok())
        .map(|client| Arc::new(client) as Arc<dyn cog_core::HttpClient>);
    cog_storage::build_object_backend(&config.providers.storage, &config.app.data_dir, http)
}
