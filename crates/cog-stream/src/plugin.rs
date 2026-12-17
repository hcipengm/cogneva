//! Stream plugin — implements [`cog_core::SystemPlugin`].

use std::sync::Arc;
use tracing::{info, warn};

/// Stream plugin that creates and publishes the message backend and event channels.
pub struct StreamPlugin {
    initialized: bool,
}

impl StreamPlugin {
    /// Create a plugin that will build the message backend during `init`.
    pub fn new() -> Self {
        Self { initialized: false }
    }
}

impl Default for StreamPlugin {
    fn default() -> Self {
        Self::new()
    }
}

/// The deployed bus's replica count, declared by the chart as an env var.
/// Absent or unparsable falls back to 1, which is what a single-server bus
/// can carry; the 3-node server-site cluster sets 3.
fn stream_replicas_from_env() -> usize {
    std::env::var(cog_core::env::NATS_STREAM_REPLICAS)
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|count| *count >= 1)
        .unwrap_or(1)
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for StreamPlugin {
    fn name(&self) -> &'static str {
        "stream"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        if self.initialized {
            return Ok(());
        }

        let (
            nats_urls,
            redis_url,
            strict_persistence,
            event_channel_capacity,
            read_block_ms,
            resume_block_ms,
        ) = {
            let config = ctx.config();
            (
                config.dag_executor.nats.urls.clone(),
                config.dag_executor.redis_url.clone(),
                config.system.strict_persistence,
                config.system.event_channel_capacity,
                config.dag_executor.redis_read_block_ms,
                config.dag_executor.redis_read_resume_block_ms,
            )
        };
        // 兜底后端的广播窗口按声明原样生效；0 在这里按字段名拒绝。
        declared_broadcast_window(&ctx.config().system)?;
        let health = Arc::new(crate::ReadHealth::new(read_block_ms));
        ctx.publish_observable(Arc::new(crate::StreamReadObservable::new(Arc::clone(
            &health,
        ))));
        info!("StreamPlugin consumer read health published");

        let backend: Option<Arc<dyn cog_core::MessageBackend>> = if !nats_urls.is_empty() {
            match crate::NatsMessageBackend::new(&cog_core::NatsConfig {
                urls: nats_urls.clone(),
                stream_replicas: stream_replicas_from_env(),
                ..Default::default()
            })
            .await
            {
                Ok(b) => {
                    info!("NatsMessageBackend primary connected");
                    Some(Arc::new(b))
                }
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "NatsMessageBackend failed (strict_persistence=true): {}",
                            e
                        )));
                    }
                    warn!("NatsMessageBackend failed: {}. Falling back to Redis.", e);
                    match crate::RedisMessageBackend::with_block_periods(
                        &redis_url,
                        read_block_ms,
                        resume_block_ms,
                        Arc::clone(&health),
                    )
                    .await
                    {
                        Ok(b) => Some(Arc::new(b)),
                        Err(e2) => {
                            warn!(
                                "RedisMessageBackend fallback failed: {}. Using in-memory.",
                                e2
                            );
                            Some(Arc::new(memory_fallback(&ctx.config().system)))
                        }
                    }
                }
            }
        } else {
            match crate::RedisMessageBackend::with_block_periods(
                &redis_url,
                read_block_ms,
                resume_block_ms,
                Arc::clone(&health),
            )
            .await
            {
                Ok(b) => Some(Arc::new(b)),
                Err(e) => {
                    if strict_persistence {
                        return Err(cog_core::SFError::Config(format!(
                            "RedisMessageBackend failed (strict_persistence=true): {}",
                            e
                        )));
                    }
                    warn!(
                        "RedisMessageBackend failed: {}. Using in-memory fallback.",
                        e
                    );
                    Some(Arc::new(memory_fallback(&ctx.config().system)))
                }
            }
        };

        if let Some(ref b) = backend {
            ctx.publish_service(b.clone());
            info!("StreamPlugin message backend published");

            // ── EventPublisher (semantic wrapper over MessageBackend) ──
            let channel = ctx.config().multi_backend_consumer.channel.clone();
            let publisher = Arc::new(crate::MqEventPublisher::new(b.clone(), channel));
            let publisher_dyn: Arc<dyn cog_core::EventPublisher> = publisher;
            ctx.publish_service(publisher_dyn);
            info!("StreamPlugin EventPublisher published");
        } else {
            info!("StreamPlugin no message backend configured");
        }

        // ── Event plane backend ──
        // 事件面（AgentEnd 等需要持久投递的事件）可以走独立的 NATS JetStream
        // 连接，与全局 MessageBackend（任务队列）解耦；未配置专用地址时复用
        // 全局后端。消费方（agent 发布、supervisor 回灌、memory 摄取）统一
        // 从 EventPlaneBackend 取，不各自判断来源。
        {
            let mbc = ctx.config().multi_backend_consumer.clone();
            let plane: Option<Arc<dyn cog_core::MessageBackend>> = if !mbc.nats_urls.is_empty() {
                // 继承全局 NATS 配置的 auth/tls/消费者 tuning，只覆盖地址与
                // 流保留策略——事件面与任务队列的 NATS 参数同一份配置面，不另起
                // 炉灶。事件面是多消费组扇出，默认 limits 而非任务队列的
                // workqueue（后者先 ack 的组会把事件从其他组删掉）。
                let mut plane_config = ctx.config().dag_executor.nats.clone();
                plane_config.urls = mbc.nats_urls.clone();
                plane_config.stream_retention = mbc.events_stream_retention.clone();
                match crate::NatsMessageBackend::new(&plane_config).await {
                    Ok(b) => {
                        info!(
                            "Event plane on dedicated NATS JetStream: {:?}",
                            mbc.nats_urls
                        );
                        Some(Arc::new(b))
                    }
                    Err(e) => {
                        if strict_persistence {
                            return Err(cog_core::SFError::Config(format!(
                                "Event plane NATS connect failed (strict_persistence=true): {e}"
                            )));
                        }
                        warn!("Event plane NATS connect failed: {e}. Using global message backend");
                        backend.clone()
                    }
                }
            } else {
                backend.clone()
            };
            if let Some(plane_backend) = plane {
                ctx.publish(Arc::new(cog_core::EventPlaneBackend(plane_backend.clone())));
                let plane_publisher: Arc<dyn cog_core::EventPublisher> =
                    Arc::new(crate::MqEventPublisher::new(plane_backend, mbc.channel));
                ctx.publish(Arc::new(cog_core::EventPlanePublisher(plane_publisher)));
                info!("StreamPlugin event plane published");
            }
        }

        // ── Event broadcast channel ──
        let (event_tx, _event_rx) =
            tokio::sync::broadcast::channel::<cog_core::AgentEvent>(event_channel_capacity);
        ctx.publish(Arc::new(event_tx));
        info!("StreamPlugin event sender published");

        self.initialized = true;
        Ok(())
    }

    async fn start(&self, _ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        info!("StreamPlugin shutdown");
        Ok(())
    }
}

/// The in-memory fallback, sized by the knob that names it.
///
/// `system.memory_message_broadcast_capacity` is the bound on how far a slow
/// subscriber may fall behind before the channel reports a lag instead of
/// holding more for it. The value is used as declared: `broadcast::channel(0)`
/// panics, so 0 is refused by name in `init` rather than quietly turned into 1
/// — a rewrite would leave the config surface reading a value that never took
/// effect.
fn memory_fallback(config: &cog_core::config::SystemConfig) -> crate::MemoryMessageBackend {
    crate::MemoryMessageBackend::new()
        .with_broadcast_capacity(config.memory_message_broadcast_capacity)
}

/// The declared broadcast window, or a named refusal for 0.
///
/// `tokio::sync::broadcast::channel(0)` panics, so 0 is not a smaller window —
/// it is not a window at all. The old `.max(1)` turned the declared 0 into a
/// silent 1, which left the config surface showing a number that never took
/// effect; the refusal keeps the declaration and the behavior on one value.
fn declared_broadcast_window(config: &cog_core::config::SystemConfig) -> cog_core::SFResult<usize> {
    if config.memory_message_broadcast_capacity == 0 {
        return Err(cog_core::SFError::Config(
            "system.memory_message_broadcast_capacity 声明为 0：广播窗口要一个槽位才能缓冲，0 不是更小的窗口（tokio 的 broadcast 通道会直接 panic）。给它一个条数。".into(),
        ));
    }
    Ok(config.memory_message_broadcast_capacity)
}

/// Static descriptor for auto-discovery.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "stream",
    requires: &[],
    optional_requires: &[],
    factory: || Box::new(StreamPlugin::new()),
};

#[cfg(test)]
mod tests {
    use super::memory_fallback;
    use cog_core::MessageBackend;
    use futures::StreamExt;

    /// The knob sizes the reader's window. With one slot, a reader that has not
    /// consumed the first message loses it to the second and is told so; with
    /// room to spare, both wait for it. Reading the value without this shape
    /// would pass even if the capacity were still the old constant.
    #[tokio::test]
    async fn the_fallback_window_is_the_configured_capacity() {
        let config = cog_core::config::SystemConfig {
            memory_message_broadcast_capacity: 1,
            ..Default::default()
        };
        let backend = memory_fallback(&config);
        let mut narrow = backend.subscribe("subject", "reader").await.unwrap();
        backend.publish("subject", b"one").await.unwrap();
        backend.publish("subject", b"two").await.unwrap();
        assert!(
            narrow.next().await.unwrap().is_err(),
            "a one-slot reader that has not read must be told the second publish overflowed it"
        );

        let config = cog_core::config::SystemConfig {
            memory_message_broadcast_capacity: 8,
            ..Default::default()
        };
        let roomy_backend = memory_fallback(&config);
        let mut roomy = roomy_backend.subscribe("subject", "reader").await.unwrap();
        roomy_backend.publish("subject", b"one").await.unwrap();
        roomy_backend.publish("subject", b"two").await.unwrap();
        assert!(
            roomy.next().await.unwrap().is_ok(),
            "eight slots hold two pending messages, so this reader must not report a lag"
        );
    }

    /// 声明的窗口原样交给通道，0 在装配处按字段名拒绝。
    ///
    /// 没有这条测试，`.max(1)` 回来时没人会红：声明的 0 被换成 1，配置面读到
    /// 的仍是「生效值」，而部署写下的那个数再也没人看得见。
    #[test]
    fn a_declared_broadcast_window_survives_and_zero_is_refused() {
        let declared = cog_core::config::SystemConfig {
            memory_message_broadcast_capacity: 3,
            ..Default::default()
        };
        assert_eq!(super::declared_broadcast_window(&declared).unwrap(), 3);

        let zero = cog_core::config::SystemConfig {
            memory_message_broadcast_capacity: 0,
            ..Default::default()
        };
        let err = super::declared_broadcast_window(&zero)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("memory_message_broadcast_capacity"),
            "声明 0 的错误要点名这个字段，实际是：{err}"
        );
    }
    /// 流的副本数由部署声明（NATS 集群规模）给出；缺省/写错按单副本，
    /// 与默认后端在单机总线上的行为一致。
    #[test]
    fn stream_replicas_come_from_the_declared_env() {
        std::env::set_var("COGNEVA_NATS_STREAM_REPLICAS", "3");
        assert_eq!(super::stream_replicas_from_env(), 3);
        std::env::set_var("COGNEVA_NATS_STREAM_REPLICAS", "not-a-number");
        assert_eq!(super::stream_replicas_from_env(), 1);
        std::env::remove_var("COGNEVA_NATS_STREAM_REPLICAS");
        assert_eq!(super::stream_replicas_from_env(), 1);
    }
}
