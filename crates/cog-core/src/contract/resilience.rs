/// Default high watermark: when the buffer reaches this level, the producer pauses.
/// Zero in core — real defaults live in the assembly-layer config loader.
// cap: fixed — core 里取 0 是「没写」的哨兵：真正的默认值在装配层的配置加载器里
// keep: 删掉这个界：core 里取 0 是「没写」的哨兵：真正的默认值在装配层的配置加载器里
// not-a-bound: core 里取 0 是「没写」的哨兵：真正的默认值在装配层的配置加载器里
pub const DEFAULT_HIGH_WATERMARK: usize = 0;
/// Default low watermark: when the buffer drops below this level, the producer resumes.
/// Zero in core — real defaults live in the assembly-layer config loader.
// cap: fixed — 同上：0 ＝ 没写，真正的默认值在装配层的配置加载器里
// keep: 删掉后 0 ＝ 没写的语义消失，配置加载器把它读成低水位为零；由「真正的默认值在装配层」兜住
pub const DEFAULT_LOW_WATERMARK: usize = 0;

/// Configuration for backpressure watermarks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackpressureConfig {
    pub high_watermark: usize,
    pub low_watermark: usize,
}

impl BackpressureConfig {
    /// Create a new config with the given watermarks.
    pub const fn new(high_watermark: usize, low_watermark: usize) -> Self {
        Self {
            high_watermark,
            low_watermark,
        }
    }
}

/// Error type for backpressure-aware push operations.
#[derive(Debug, thiserror::Error)]
pub enum BackpressureError<T> {
    #[error("High watermark reached")]
    HighWatermark(T),
    #[error("Send error: {0}")]
    Send(#[from] tokio::sync::mpsc::error::SendError<T>),
}
