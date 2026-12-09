//! NATS JetStream-backed [`MessageBackend`] for production environments.
//! Replaces Redis Streams with durable, disk-backed message streams that
//! support horizontal scaling and native consumer groups.

use async_nats::jetstream;
use async_nats::jetstream::consumer::{pull, AckPolicy, DeliverPolicy};
use async_nats::jetstream::stream::RetentionPolicy;
use async_trait::async_trait;
use futures::StreamExt;
use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use cog_core::{MessageBackend, MessageStream, NatsConfig, SFError, SFResult};

/// NATS JetStream-backed [`MessageBackend`].
/// Streams are auto-created from the subject name with the retention policy
/// from [`NatsConfig::stream_retention`] (default `WorkQueue`).
/// Consumer groups are mapped to durable JetStream pull consumers.
/// Received messages are held in an internal map so that [`Self::ack`] can
/// reference them; the map is keyed by stream, consumer group and sequence
/// together, since a sequence number is unique only within one stream.
///
/// Hidden from the docs because the backend is chosen by the deployment's
/// configuration, never by a caller naming the type: consumers hold a
/// [`MessageBackend`], so the concrete type is an implementation detail rather
/// than part of the API this crate promises to keep stable.
#[doc(hidden)]
pub struct NatsMessageBackend {
    jetstream: jetstream::Context,
    /// 连接本身，只用来读服务器声明的消息大小上限。JetStream 的发布路径
    /// 绕过了核心客户端那处按 `max_payload` 的前置检查，所以这里要自己拿
    /// 这个数：不拿的话，超大载荷会一路发到服务器，回来的是一个被抹平成
    /// 一句话的错，调用方分不出「这条太大」和「总线挂了」。
    client: async_nats::Client,
    pending_acks: Arc<RwLock<HashMap<String, async_nats::jetstream::Message>>>,
    consumer_tuning: ConsumerTuning,
    stream_retention: RetentionPolicy,
    /// Replica count for auto-created streams (the deployed bus's size).
    stream_replicas: usize,
    /// Where a caller says "stop reading" to a subscription this backend
    /// opened, keyed by subject and group.
    ///
    /// A watch channel because a reader parked on the next delivery would never
    /// look at a flag it only checks between messages.
    stops: Arc<RwLock<HashMap<String, tokio::sync::watch::Sender<bool>>>>,
}

/// Key for the in-flight map, and for the lookup `ack` does in it.
///
/// A JetStream sequence number is unique only *within* a stream, and the
/// sequence is the whole of what the caller hands back on `ack`. Keying the map
/// on the sequence alone therefore lets two subscribers reading different
/// streams collide whenever their deliveries happen to share a sequence, and
/// the loser's `ack` confirms the other stream's message -- a message the
/// broker then never redelivers, while the one actually processed stays
/// unconfirmed. The stream and the consumer group are part of the message's
/// identity, so they are part of the key.
///
/// The separator is a control character, which no subject or group name may
/// contain, so no pair of distinct (stream, group, id) triples can join into
/// the same key.
fn pending_key(stream: &str, group: &str, id: &str) -> String {
    format!("{stream}\u{1}{group}\u{1}{id}")
}

/// Parse [`NatsConfig::stream_retention`] into a JetStream retention policy.
fn parse_retention(raw: &str) -> SFResult<RetentionPolicy> {
    match raw {
        "workqueue" => Ok(RetentionPolicy::WorkQueue),
        "limits" => Ok(RetentionPolicy::Limits),
        "interest" => Ok(RetentionPolicy::Interest),
        other => Err(SFError::Validation(format!(
            "invalid NATS stream_retention: {other} (want workqueue|limits|interest)"
        ))),
    }
}

/// JetStream pull-consumer tuning carried from [`NatsConfig`].
#[derive(Clone, Copy)]
struct ConsumerTuning {
    ack_wait: std::time::Duration,
    max_deliver: i64,
    max_ack_pending: usize,
}

impl NatsMessageBackend {
    /// Connect to NATS server(s) using the provided configuration.
    /// Supports single-node, clustered (multiple URLs), authenticated,
    /// and TLS-secured deployments.
    pub async fn new(config: &NatsConfig) -> SFResult<Self> {
        if config.urls.is_empty() {
            return Err(SFError::DagExecutor("NATS urls are empty".into()));
        }

        let urls = config.urls.join(",");

        let client = if config.auth.username.is_some() || config.tls.enabled {
            let mut opts = async_nats::ConnectOptions::new();

            if let (Some(u), Some(p)) = (&config.auth.username, &config.auth.password) {
                opts = opts.user_and_password(u.clone(), p.clone());
            } else if let Some(token) = &config.auth.token {
                opts = opts.token(token.clone());
            }

            if config.tls.enabled {
                opts = opts.require_tls(true);
                if config.tls.ca_cert_path.is_some() {
                    tracing::info!("NATS TLS CA cert path set but custom CA loading requires rustls-pemfile feature");
                }
                if config.tls.insecure_skip_verify {
                    tracing::warn!(
                        "NATS TLS insecure_skip_verify is enabled — do not use in production"
                    );
                }
            }

            async_nats::connect_with_options(&urls, opts)
                .await
                .map_err(|e| SFError::DagExecutor(format!("NATS connect failed: {e}")))?
        } else {
            async_nats::connect(&urls)
                .await
                .map_err(|e| SFError::DagExecutor(format!("NATS connect failed: {e}")))?
        };

        let info_client = client.clone();
        let jetstream = jetstream::new(client);
        Ok(Self {
            jetstream,
            client: info_client,
            pending_acks: Arc::new(RwLock::new(HashMap::new())),
            consumer_tuning: ConsumerTuning {
                ack_wait: std::time::Duration::from_secs(config.consumer_ack_wait_secs),
                max_deliver: config.consumer_max_deliver,
                max_ack_pending: config.consumer_max_ack_pending,
            },
            stream_retention: parse_retention(&config.stream_retention)?,
            stream_replicas: config.stream_replicas.max(1),
            stops: Arc::new(RwLock::new(HashMap::new())),
        })
    }

    /// The config for a group on a subject this crate's callers read as a work
    /// queue — everything the caller ever asks [`MessageBackend`] for here.
    ///
    /// `DeliverPolicy::All`, never `New`. A durable created at `New` is
    /// positioned at the subject's tip, so every message already on the stream
    /// is skipped: never delivered to this durable and never will be, while the
    /// durable goes on reporting itself caught up. The queue is created — not
    /// resumed — whenever it disappears (the server restarted without it), and
    /// whenever a producer has been writing to a subject whose only reader had
    /// not started yet; in both cases what is already on the stream is work
    /// nobody has been handed, not work already handled. The same choice was
    /// live in the redis backend, where it was measured rather than argued:
    /// creating a group at the tip over three published entries delivered
    /// nothing and reported `lag 0`.
    ///
    /// Replay is the cheaper half of that trade, and the trait already made it:
    /// delivery is at-least-once and every consumer answers a message whose
    /// work is no longer current by acking it without re-running it.
    fn work_queue_config(&self, group: &str) -> pull::Config {
        self.consumer_config(group, DeliverPolicy::All)
    }

    /// Build the pull consumer config with the deployment's tuning applied.
    /// `ack_wait` must exceed the worst-case per-message processing latency
    /// (memory ingest: archive + two LLM calls + retries, minutes), otherwise
    /// in-flight messages get redelivered and processed twice.
    fn consumer_config(&self, group: &str, deliver_policy: DeliverPolicy) -> pull::Config {
        pull::Config {
            durable_name: Some(group.to_string()),
            deliver_policy,
            ack_policy: AckPolicy::Explicit,
            ack_wait: self.consumer_tuning.ack_wait,
            max_deliver: self.consumer_tuning.max_deliver,
            max_ack_pending: self.consumer_tuning.max_ack_pending as i64,
            ..Default::default()
        }
    }

    /// 这条传输对**一条消息**能收多少字节：服务器声明的 `max_payload` 与流上
    /// 配的 `max_msg_size`（线上的键名，客户端结构里叫 `max_message_size`）取小，
    /// 后者非正数＝不额外设界，只有服务器那个数管。
    ///
    /// 两个数都来自服务器自己的声明，不看发布失败回来的文本：文本随上游改写，
    /// 拿它分类等于把判定权交给不受控的字符串。两个上限都存在是因为它们管
    /// 不同的东西——服务器那个是协议层的帧，流那个是这条流愿意存多大一条。
    fn effective_payload_limit(server_max_payload: usize, stream_max_message_size: i32) -> usize {
        if stream_max_message_size > 0 {
            server_max_payload.min(stream_max_message_size as usize)
        } else {
            server_max_payload
        }
    }

    /// 一批载荷按「这条传输收不收得下」分成两堆：收不下的带序号与字节数留在
    /// 前一堆，其余的下标留在后一堆，两堆合起来恰好是原批。
    ///
    /// 分开是**按条**判的，不是按批判的：一条运行历史超限，是它自己太大这个
    /// 属性，同批的别的消息没有一条跟它共享这个理由。按第一条超限把整批拒掉，
    /// 代价就是本来装得下的那些一起发不出去。抽成纯函数是为了能直接喂一批
    /// 尺寸测——批量发布那一路要一台真 NATS 才走得到，而这里判的正是「谁被
    /// 摘出去」这件事，与网络无关。
    fn split_batch_by_limit(
        payloads: &[Vec<u8>],
        limit: usize,
    ) -> (Vec<(usize, usize)>, Vec<usize>) {
        let mut oversized = Vec::new();
        let mut deliverable = Vec::with_capacity(payloads.len());
        for (index, payload) in payloads.iter().enumerate() {
            if payload.len() > limit {
                oversized.push((index, payload.len()));
            } else {
                deliverable.push(index);
            }
        }
        (oversized, deliverable)
    }

    /// 把 JetStream 的发布失败翻成我们的类型。
    ///
    /// 只有一条值得单独翻出来：服务器对「这条消息超过流允许的最大尺寸」有一条
    /// **带错误码**的答复（10054），库把它并进了泛化的 `Other`。照原样压成一句
    /// `JetStream publish failed: …`，调用方就再也分不出「这条太大」与「总线挂了」
    /// ——前者重试一万次也不会变小，后者重试会好，而它们拿到的是同一个错，于是
    /// 只能一起无限重试，队头就这么被一个不会变的东西占住。
    ///
    /// 判据取错误码，不取文本。其余原因保持原样：它们仍是「等一等可能就好」的
    /// 瞬时失败，重试的职责不变。
    ///
    /// 这一路拿得到被拒的字节数（就是调用方要发的那串），但拿不到服务器按哪条
    /// 界拒的：本地前置检查放它过去，正因为本地算出来的界比服务器实际那条松。
    /// 所以界报 `None`，而不是把本地那个数填上去充当服务器的界。
    fn classify_publish_error(
        e: async_nats::jetstream::context::PublishError,
        size: usize,
    ) -> SFError {
        if e.kind() == async_nats::jetstream::context::PublishErrorKind::Other {
            if let Some(source) = std::error::Error::source(&e) {
                if let Some(server) = source.downcast_ref::<jetstream::Error>() {
                    if let Some(cause) = Self::server_refusal_cause(server.error_code(), size) {
                        return cause;
                    }
                }
            }
        }
        SFError::DagExecutor(format!("JetStream publish failed: {e}"))
    }

    /// 服务器拒一条发布时回的错误码 → 该失败的 cause。`None`＝这个码不代表
    /// 载荷被拒，调用方保留原错、仍按瞬时失败重试。
    ///
    /// 只吃码（服务器自己的 `ErrorCode` 类型），不吃任何文本：措辞随上游改写，
    /// 判定权只在它给的码上。抽成纯函数是为了能直接喂码测——`PublishError` 的
    /// 构造器是 `pub(crate)`，从我们的 crate 造不出来，而照着错误码本身判的这
    /// 条支只有服务器真回 10054 才走到；起一台真 NATS 再把流尺寸上限设成正数
    /// 才能重现，今天那条路不可达，为一个不可达的支引外部依赖不划算。
    fn server_refusal_cause(code: jetstream::ErrorCode, size: usize) -> Option<SFError> {
        if code == jetstream::ErrorCode::STREAM_MESSAGE_EXCEEDS_MAXIMUM {
            Some(SFError::PayloadTooLarge { size, limit: None })
        } else {
            None
        }
    }

    /// Ensure a JetStream stream exists for the given subject.
    /// An existing stream whose retention differs from the configured policy
    /// is a hard error, not a silent reuse: NATS forbids changing retention
    /// to/from workqueue on a live stream, and running on the wrong policy
    /// (e.g. workqueue under a multi-consumer event plane) silently starves
    /// consumer groups. Recreate the stream deliberately instead.
    ///
    /// 确保 subject 对应的流存在，并返回它，外加这条流能接受的一条消息的最大
    /// 字节数。
    ///
    /// 上限随流一起返回而不是另开一次查询：`info()` 本来就要取一次（判保留
    /// 策略），两个数出自同一次读取，就不会出现「按上一拍的界判了这一拍的消息」。
    async fn ensure_stream(&self, subject: &str) -> SFResult<(jetstream::stream::Stream, usize)> {
        let stream_name = subject_to_stream_name(subject);
        let mut stream = self
            .jetstream
            .get_or_create_stream(jetstream::stream::Config {
                name: stream_name.clone(),
                subjects: vec![subject.to_string()],
                retention: self.stream_retention,
                num_replicas: self.stream_replicas,
                ..Default::default()
            })
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream stream create failed: {e}")))?;
        // `info()` borrows the stream; take the two values out of it in a
        // scope so the replica update can reopen the stream afterwards.
        let (actual, mut updated, max_message_size) = {
            let info = stream
                .info()
                .await
                .map_err(|e| SFError::DagExecutor(format!("JetStream stream info failed: {e}")))?;
            (
                info.config.retention,
                info.config.clone(),
                info.config.max_message_size,
            )
        };
        // A stream created before the bus grew keeps its old replica count;
        // `get_or_create` returns it as it is. Bring it up to the declared
        // count here, keeping every other field the stream already carries.
        if updated.num_replicas != self.stream_replicas {
            updated.num_replicas = self.stream_replicas;
            self.jetstream.update_stream(updated).await.map_err(|e| {
                SFError::DagExecutor(format!("JetStream stream update failed: {e}"))
            })?;
            stream = self.jetstream.get_stream(&stream_name).await.map_err(|e| {
                SFError::DagExecutor(format!("JetStream stream reopen failed: {e}"))
            })?;
        }
        if actual != self.stream_retention {
            return Err(SFError::DagExecutor(format!(
                "JetStream stream {stream_name} retention mismatch: running {actual:?}, configured {:?}; delete and recreate the stream to change policy",
                self.stream_retention
            )));
        }
        let limit =
            Self::effective_payload_limit(self.client.server_info().max_payload, max_message_size);
        Ok((stream, limit))
    }

    /// Register a fresh stop signal for a subscription and return its receiver.
    ///
    /// The entry is replaced rather than reused so a name subscribed again
    /// after its previous consumer stopped starts unsignalled.
    fn register_stop(&self, subject: &str, group: &str) -> tokio::sync::watch::Receiver<bool> {
        let (tx, rx) = tokio::sync::watch::channel(false);
        let mut stops = self.stops.write().unwrap_or_else(|e| e.into_inner());
        stops.insert(pending_key(subject, group, ""), tx);
        rx
    }
}

#[async_trait]
impl MessageBackend for NatsMessageBackend {
    async fn payload_limit(&self, subject: &str) -> SFResult<Option<usize>> {
        // 与 `publish_batch` 里那道前置检查同一个界：服务器帧与流自己的单条
        // 上限取小。调用方在**调度之前**问这个数，才可能在动了不可逆的那一步
        // 之前发现一件发不出去的事。
        let (_stream, limit) = self.ensure_stream(subject).await?;
        Ok(Some(limit))
    }

    async fn publish(&self, subject: &str, payload: &[u8]) -> SFResult<()> {
        let (_stream, limit) = self.ensure_stream(subject).await?;
        if payload.len() > limit {
            // 这条消息再发多少次也还是这么大：带上类型返回，调用方据此把它
            // 当次消费掉，而不是拿它反复撞同一面墙、把后面的消息一起堵住。
            return Err(SFError::PayloadTooLarge {
                size: payload.len(),
                limit: Some(limit),
            });
        }
        let subject = subject.to_string();
        let payload = payload.to_vec();
        let size = payload.len();
        self.jetstream
            .publish(subject, payload.into())
            .await
            .map_err(|e| Self::classify_publish_error(e, size))?;
        Ok(())
    }

    async fn publish_batch(&self, subject: &str, payloads: &[Vec<u8>]) -> SFResult<()> {
        if payloads.is_empty() {
            return Ok(());
        }
        let (_stream, limit) = self.ensure_stream(subject).await?;
        // 一条超限的载荷不是整批的判据：它挡得住的只有它自己。同一批里别的消息
        // 没有一条跟它共享那个理由——一次运行的历史有多大，跟它旁边那条任务
        // 消息该不该落地没有关系。按第一条超限把整批拒掉，代价就是本来装得下
        // 的那些消息一起发不出去，而它们落不了地没有任何自己的过错。
        //
        // 所以超限的按条摘出来（序号、字节数、界写在日志行上：被拒的原因只有
        // 尺寸，而尺寸是这一条自己的属性），其余的照发，发完再把这次拒交出去。
        // 交错误而不是 `Ok`，是因为这一批里确有该落地而没落地的消息，答「成功」
        // 是一句它没赚到的话；先发后报，是为了这个错不掩盖已经写出去的那些。
        let (oversized, deliverable) = Self::split_batch_by_limit(payloads, limit);
        let subject = subject.to_string();
        let futures = deliverable.iter().map(|index| {
            let subject = subject.clone();
            let payload = payloads[*index].clone();
            let jetstream = self.jetstream.clone();
            async move {
                let size = payload.len();
                jetstream
                    .publish(subject, payload.into())
                    .await
                    .map_err(|e| NatsMessageBackend::classify_publish_error(e, size))?;
                Ok::<(), SFError>(())
            }
        });
        let delivered = futures::future::try_join_all(futures).await;
        for (index, size) in &oversized {
            tracing::error!(
                index = *index,
                batch_len = payloads.len(),
                size_bytes = *size,
                frame_limit_bytes = limit,
                "payload in this batch is larger than the transport will accept: refusing it on its own instead of the whole batch, the rest were published"
            );
        }
        // 传输出错照旧优先交出：那是「等一等可能就好」的失败，调用方按瞬时失败
        // 处理，重试的职责不变；超限那条等多久都不会变小，已经被摘在上面了。
        delivered?;
        match oversized.iter().map(|(_, size)| *size).max() {
            Some(size) => Err(SFError::PayloadTooLarge {
                size,
                limit: Some(limit),
            }),
            None => Ok(()),
        }
    }

    async fn stop_stream(&self, subject: &str, group: &str) {
        let sender = {
            let stops = self.stops.read().unwrap_or_else(|e| e.into_inner());
            stops.get(&pending_key(subject, group, "")).cloned()
        };
        match sender {
            Some(sender) => {
                cog_core::ignore_lost!(sender.send(true));
            }
            None => tracing::debug!(
                stream = %subject,
                group = %group,
                "stop requested for a subscription this process is not reading"
            ),
        }
    }

    async fn subscribe(&self, subject: &str, group: &str) -> SFResult<MessageStream> {
        let (stream, _limit) = self.ensure_stream(subject).await?;
        let consumer: jetstream::consumer::Consumer<pull::Config> = stream
            .get_or_create_consumer(group, self.work_queue_config(group))
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream consumer create failed: {e}")))?;

        let messages = consumer
            .messages()
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream messages failed: {e}")))?;

        // The stream and group have to outlive this function to be part of the
        // in-flight key, so they travel into the stream as owned copies rather
        // than as the borrowed arguments they arrived as.
        let key_scope = Arc::new((subject.to_string(), group.to_string()));
        let pending = Arc::clone(&self.pending_acks);
        let stop = self.register_stop(subject, group);
        let stream = futures::stream::try_unfold(
            (messages, pending, stop),
            move |(mut msgs, pending, mut stop)| {
                let key_scope = Arc::clone(&key_scope);
                async move {
                    // Ending here rather than by dropping the pull is what keeps
                    // a delivery the broker already made from being lost: an
                    // unacked message would only come back after its ack window.
                    let delivered = tokio::select! {
                        delivered = msgs.next() => delivered,
                        _ = stop.changed() => {
                            tracing::debug!(
                                stream = %key_scope.0,
                                group = %key_scope.1,
                                "read loop stopped by request"
                            );
                            return Ok(None);
                        }
                    };
                    match delivered {
                        Some(Ok(msg)) => {
                            let seq = msg.info().map(|i| i.stream_sequence).unwrap_or(0);
                            let id = seq.to_string();
                            let payload = msg.payload.to_vec();
                            pending
                                .write()
                                .map_err(|_| SFError::Agent("ack lock poisoned".into()))?
                                .insert(pending_key(&key_scope.0, &key_scope.1, &id), msg);
                            Ok(Some(((id, payload), (msgs, pending, stop))))
                        }
                        Some(Err(e)) => Err(SFError::DagExecutor(format!(
                            "JetStream message error: {e}"
                        ))),
                        None => Ok(None),
                    }
                }
            },
        );

        Ok(Box::pin(stream))
    }

    async fn subscribe_from(
        &self,
        subject: &str,
        group: &str,
        start_id: &str,
    ) -> SFResult<MessageStream> {
        let (stream, _limit) = self.ensure_stream(subject).await?;

        let deliver_policy = if start_id == "0" || start_id.is_empty() {
            DeliverPolicy::All
        } else {
            let seq = start_id
                .parse::<u64>()
                .map_err(|_| SFError::Validation(format!("invalid NATS sequence: {start_id}")))?;
            DeliverPolicy::ByStartSequence {
                start_sequence: seq,
            }
        };

        let consumer: jetstream::consumer::Consumer<pull::Config> = stream
            .get_or_create_consumer(group, self.consumer_config(group, deliver_policy))
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream consumer create failed: {e}")))?;

        let messages = consumer
            .messages()
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream messages failed: {e}")))?;

        // The stream and group have to outlive this function to be part of the
        // in-flight key, so they travel into the stream as owned copies rather
        // than as the borrowed arguments they arrived as.
        let key_scope = Arc::new((subject.to_string(), group.to_string()));
        let pending = Arc::clone(&self.pending_acks);
        let stop = self.register_stop(subject, group);
        let stream = futures::stream::try_unfold(
            (messages, pending, stop),
            move |(mut msgs, pending, mut stop)| {
                let key_scope = Arc::clone(&key_scope);
                async move {
                    // Ending here rather than by dropping the pull is what keeps
                    // a delivery the broker already made from being lost: an
                    // unacked message would only come back after its ack window.
                    let delivered = tokio::select! {
                        delivered = msgs.next() => delivered,
                        _ = stop.changed() => {
                            tracing::debug!(
                                stream = %key_scope.0,
                                group = %key_scope.1,
                                "read loop stopped by request"
                            );
                            return Ok(None);
                        }
                    };
                    match delivered {
                        Some(Ok(msg)) => {
                            let seq = msg.info().map(|i| i.stream_sequence).unwrap_or(0);
                            let id = seq.to_string();
                            let payload = msg.payload.to_vec();
                            pending
                                .write()
                                .map_err(|_| SFError::Agent("ack lock poisoned".into()))?
                                .insert(pending_key(&key_scope.0, &key_scope.1, &id), msg);
                            Ok(Some(((id, payload), (msgs, pending, stop))))
                        }
                        Some(Err(e)) => Err(SFError::DagExecutor(format!(
                            "JetStream message error: {e}"
                        ))),
                        None => Ok(None),
                    }
                }
            },
        );

        Ok(Box::pin(stream))
    }

    async fn create_consumer_group(&self, stream: &str, group: &str) -> SFResult<()> {
        let (js_stream, _limit) = self.ensure_stream(stream).await?;
        let _: jetstream::consumer::Consumer<pull::Config> = js_stream
            .get_or_create_consumer(group, self.work_queue_config(group))
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream consumer create failed: {e}")))?;
        Ok(())
    }

    async fn ack(&self, stream: &str, group: &str, ids: &[String]) -> SFResult<()> {
        for id in ids {
            let msg = {
                let mut pending = self
                    .pending_acks
                    .write()
                    .map_err(|_| SFError::Agent("ack lock poisoned".into()))?;
                pending.remove(&pending_key(stream, group, id))
            };
            if let Some(msg) = msg {
                msg.ack()
                    .await
                    .map_err(|e| SFError::DagExecutor(format!("JetStream ack failed: {e}")))?;
            }
        }
        Ok(())
    }

    /// Nothing to report. The messages this process has delivered and not
    /// acked live in a local map, so it can only ever describe its own
    /// in-flight work; a message abandoned by a consumer that died is exactly
    /// what it cannot see. JetStream tracks ack-pending broker-side, but this
    /// backend has no reclaim path, so a count of what is piling up would say
    /// nothing about whether anything can come back. Reporting the local map
    /// instead of saying "unobservable" would answer a healthy-looking number
    /// to the one question that matters.
    async fn pending_stats(
        &self,
        _stream: &str,
        _group: &str,
        _idle_threshold_ms: u64,
    ) -> SFResult<Option<cog_core::PendingStats>> {
        Ok(None)
    }

    /// Entries on the stream this group has not been handed yet.
    ///
    /// Unlike [`Self::pending_stats`], this one JetStream *can* answer broker-
    /// side: `num_pending` is the consumer's own count of undelivered entries,
    /// which is precisely "the message may still be in line". The consumer is
    /// created with the same config `subscribe` uses, so asking does not change
    /// where a group that does not exist yet would start — it starts where
    /// subscribing would have started it.
    async fn stream_lag(&self, stream: &str, group: &str) -> SFResult<Option<u64>> {
        let (js_stream, _limit) = self.ensure_stream(stream).await?;
        let mut consumer: jetstream::consumer::Consumer<pull::Config> = js_stream
            .get_or_create_consumer(group, self.work_queue_config(group))
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream consumer create failed: {e}")))?;
        let info = consumer
            .info()
            .await
            .map_err(|e| SFError::DagExecutor(format!("JetStream consumer info failed: {e}")))?;
        Ok(Some(info.num_pending))
    }

    /// No reclaim path: JetStream redelivers on its own once `ack_wait` lapses,
    /// so nothing here has to be claimed back and nothing is lost by not
    /// claiming. Saying "nothing pending" instead would be the wrong answer in
    /// the other direction — it would read as a reclaim loop that ran and found
    /// the queue clean, on a backend where that loop has nothing to do at all.
    async fn claim_pending(
        &self,
        _stream: &str,
        _group: &str,
        _min_idle_ms: u64,
        _count: usize,
    ) -> SFResult<Option<Vec<(String, Vec<u8>)>>> {
        Ok(None)
    }

    async fn delay_publish(&self, subject: &str, payload: &[u8], delay_ms: u64) -> SFResult<()> {
        let subject = subject.to_string();
        let payload = payload.to_vec();
        let this = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
            cog_core::ignore_lost!(this.publish(&subject, &payload).await);
        });
        Ok(())
    }
}

impl Clone for NatsMessageBackend {
    fn clone(&self) -> Self {
        Self {
            jetstream: self.jetstream.clone(),
            client: self.client.clone(),
            pending_acks: Arc::clone(&self.pending_acks),
            consumer_tuning: self.consumer_tuning,
            stream_retention: self.stream_retention,
            stream_replicas: self.stream_replicas,
            stops: Arc::clone(&self.stops),
        }
    }
}

/// Convert a NATS subject into a valid JetStream stream name.
fn subject_to_stream_name(subject: &str) -> String {
    subject.replace(['.', '>'], "_")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 序号的唯一性只在一条流之内，而调用方 `ack` 时交回的只有序号。两条流
    /// 各有一条序号相同的投递，键若只取序号，后一条会盖掉前一条，前一条的
    /// `ack` 就会确认到另一条流的消息上——被确认的那条 broker 不再重投，真正
    /// 处理过的那条永远重新投递。这一格钉的是「同名序号不撞键」。
    #[test]
    fn the_same_sequence_on_two_streams_is_two_keys() {
        assert_ne!(
            pending_key("orchestrator:results", "workers", "42"),
            pending_key("agent:inbox", "workers", "42")
        );
        // 组也是消息身份的一部分：同一条流上两个消费者组各自收着一份。
        assert_ne!(
            pending_key("agent:inbox", "workers", "42"),
            pending_key("agent:inbox", "reviewers", "42")
        );
        // 反向：同一条消息在两条路上算出同一个键，否则取不回它也确认不了。
        assert_eq!(
            pending_key("agent:inbox", "workers", "42"),
            pending_key("agent:inbox", "workers", "42")
        );
        // 分隔符本身不能拼进一个更长的名字里再造出一次撞键。
        assert_ne!(
            pending_key("a", "b", "c"),
            pending_key("a\u{1}b", "", "c"),
            "拼出来的键必须由三个不可混淆的字段构成"
        );
    }

    /// 两个上限取小，取到的是「这条消息真的能进去」的那个数：服务器帧是硬
    /// 天花板，流自己的 max_msg_size 只会在它之下再收紧。
    #[test]
    fn the_effective_limit_is_the_tighter_of_the_two_declared_ones() {
        // 流没另设界（NATS 用非正数表示）⇒ 服务器帧就是界。
        assert_eq!(
            NatsMessageBackend::effective_payload_limit(1_048_576, -1),
            1_048_576
        );
        assert_eq!(
            NatsMessageBackend::effective_payload_limit(1_048_576, 0),
            1_048_576
        );
        // 流收得更紧 ⇒ 用流那个，否则会在服务器已经接受之前先判定通过。
        assert_eq!(
            NatsMessageBackend::effective_payload_limit(1_048_576, 32_768),
            32_768
        );
        // 服务器收得更紧 ⇒ 用服务器那个，流放宽不能越过帧。
        assert_eq!(
            NatsMessageBackend::effective_payload_limit(4_096, 65_536),
            4_096
        );
    }

    /// 一批里有一条超限，被摘出去的只有那一条：它自己太大，同批别的消息没有
    /// 一条跟它共享这个理由，所以它们照样在可投递的那一堆里。整批按第一条
    /// 超限拒掉，代价就是这些装得下的消息一起发不出去。
    #[test]
    fn one_oversized_payload_does_not_take_the_rest_of_the_batch_down() {
        let batch = vec![vec![0u8; 10], vec![0u8; 4_097], vec![0u8; 32]];
        let (oversized, deliverable) = NatsMessageBackend::split_batch_by_limit(&batch, 4_096);
        assert_eq!(
            oversized,
            vec![(1, 4_097)],
            "被摘出去的是第 1 条，带着它自己的字节数"
        );
        assert_eq!(
            deliverable,
            vec![0, 2],
            "同批里装得下的两条必须留在可投递那一堆里"
        );
    }

    /// 整批都装得下 ⇒ 一条都不摘，`publish_batch` 走的是原来那条路。界本身
    /// 不宽不严：正好等于上限的载荷是能进去的，不多摘一条。
    #[test]
    fn a_batch_that_fits_is_untouched_and_the_limit_is_inclusive() {
        let batch = vec![vec![0u8; 4_096], Vec::new(), vec![0u8; 1]];
        let (oversized, deliverable) = NatsMessageBackend::split_batch_by_limit(&batch, 4_096);
        assert!(
            oversized.is_empty(),
            "装得下的一批不该被摘掉任何一条: {oversized:?}"
        );
        assert_eq!(deliverable, vec![0, 1, 2]);
    }

    /// 服务器回的错帧是 JSON，`jetstream::Error` 实现了 `Deserialize` ⇒ 可以拿
    /// 一条**真实的帧文本**喂进真正的那个类型，再走分类器，不必起 NATS。
    ///
    /// `PublishError` 本身构不出来（构造器是 `pub(crate)`），所以这里钉住的是
    /// 「帧文本 → `jetstream::Error` → 错误码 → cause」这条链上除网络之外的每一步；
    /// 报文形状取自库解出来的那个 `Response::Err { error }` 里 `error` 一段。
    #[test]
    fn a_real_oversize_refusal_frame_maps_to_the_payload_cause() {
        let server_error: jetstream::Error = serde_json::from_str(
            r#"{"code":400,"err_code":10054,"description":"maximum message size exceeded"}"#,
        )
        .expect("服务器回的错帧就是这个类型反序列化得了的 JSON");
        assert_eq!(
            server_error.error_code(),
            jetstream::ErrorCode::STREAM_MESSAGE_EXCEEDS_MAXIMUM
        );
        assert!(matches!(
            NatsMessageBackend::server_refusal_cause(server_error.error_code(), 2_000_000),
            Some(SFError::PayloadTooLarge {
                size: 2_000_000,
                limit: None
            })
        ));
    }

    /// 只有「超尺寸」那一个码是永久拒绝。别的服务器错误码（这里取一个真实的
    /// 通用码）仍然是「等一等可能就好」的失败 ⇒ 不翻类型，交回调用方按瞬时重试。
    #[test]
    fn other_server_codes_stay_retryable_errors() {
        let cause =
            NatsMessageBackend::server_refusal_cause(jetstream::ErrorCode::BAD_REQUEST, 123);
        assert!(
            cause.is_none(),
            "把别的码也当成永久拒绝，等于让一条会被重试救回来的发布就此丢掉"
        );
    }

    // TODO(t4a-live-oversize-refusal)：10054 这条支今天在生产里不可达——流的
    // max_msg_size 是 -1（跟随服务器帧），本地前置检查才是真正生效的那道门，
    // 服务器拒绝只有在流上限被设成正数、而且本地检查放它过去时才走得到。要实证
    // 得起一台 NATS，把流的 max_msg_size 设成正数，再发一条超过它的消息。上面
    // 两个单测钉住的是「码 → cause」与「真帧文本能解出那个码」，没钉住「服务器
    // 真的会为一条过大消息回 10054」。
}
