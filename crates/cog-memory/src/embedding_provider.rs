use cog_core::{EmbeddingProvider, SFError, SFResult, SparseEmbedding, SummaryEntry};

/// The name stored beside every vector this provider produces. It names the model, not
/// the caller, because that is what makes two vectors comparable: a row embedded by
/// another model has to be distinguishable from one embedded by this, and a row with no
/// vector at all is [`cog_core::NO_EMBEDDING_MODEL`].
pub const BGE_M3_MODEL_ID: &str = "bge-m3/v1";

/// Fill in the vectors an entry has to carry before a store indexes it.
///
/// The dense half is computed only when the entry arrives without one — a caller that
/// already embedded its text has done that work, and the model's name goes onto the row
/// so a later reader can tell which model made the vector.
///
/// The sparse half is computed only when the provider can produce one at all. A provider
/// whose sparse session failed to load still embeds densely, and failing over the missing
/// half would take the working half down with it.
///
/// An entry whose text yields no vector keeps none: a zero vector would be a well-formed
/// but information-free point in the collection, tying at score 0.0 with every other such
/// point and answering searches with an arbitrary ranking.
///
/// The store path and the repair pass both come through here and have to keep doing so.
/// A second copy would be a second definition of what a stored vector is, and the two
/// would drift apart exactly where the model changed.
pub(crate) async fn fill_missing_halves(
    embedder: &dyn EmbeddingProvider,
    entry: &SummaryEntry,
) -> SFResult<SummaryEntry> {
    let mut entry = entry.clone();

    if entry.embedding.is_empty() {
        let vector = embedder
            .embed(vec![entry.text.clone()])
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| SFError::Agent("embedder returned no vector".into()))?;
        // An empty vector is what a provider returns for "no vector", so treating it as
        // one keeps the row's absent-vector state (and its name) rather than writing a
        // name for a vector that is not there.
        if !vector.is_empty() {
            entry.embedding = vector;
            entry.embedding_model = embedder.model_id().to_string();
        }
    }

    if entry.sparse_embedding.is_none() && embedder.supports_sparse() {
        match embedder.embed_sparse(vec![entry.text.clone()]).await {
            Ok(mut sparse) => {
                if let Some(vector) = sparse.drain(..).next() {
                    entry = entry.with_sparse_embedding(vector);
                }
            }
            Err(e) => tracing::warn!(
                "sparse embedding failed for summary {}; storing it with its dense \
                 vector only: {e}",
                entry.id
            ),
        }
    }

    Ok(entry)
}

/// One batch's token-level hidden states, with their shape.
///
/// Which tensor that is, is read off the rank rather than off a name: a batch may carry
/// a pooled vector beside the token states, and the sparse head consumes whichever output
/// is three-dimensional. A batch with none of them is an error, not an empty answer — an
/// empty answer here would become a row whose sparse column is silently absent.
fn token_hidden_states(
    batch: &fastembed::SingleBatchOutput,
) -> Result<(Vec<usize>, &[f32]), SFError> {
    for (_name, value) in &batch.outputs {
        let Ok((shape, data)) = value.try_extract_tensor::<f32>() else {
            continue;
        };
        let dims: Vec<usize> = shape.iter().map(|&d| d as usize).collect();
        if dims.len() == 3 {
            return Ok((dims, data));
        }
    }
    Err(SFError::Validation(format!(
        "the forward pass' outputs carry no token-level tensor; named {:?}",
        batch
            .outputs
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
    )))
}

/// Local embedding provider backed by [fastembed](https://crates.io/crates/fastembed),
/// running **BGE-M3** (`BAAI/bge-m3`): 1024-dim dense vectors, an 8192-token context
/// window (long summaries are not truncated), ONNX Runtime on CPU.
///
/// One session, two halves. BGE-M3 emits both a dense vector and a sparse (token-weight)
/// one, and the summary collection carries a named sparse vector to hold the second;
/// hybrid retrieval is the reason this model was chosen over a dense-only one, so the
/// sparse half is part of what this provider is, not an option it might grow later.
///
/// The sparse half used to be a second session over the same weight files. That cost a
/// second copy of the weights: the two sessions read the same files into buffers of their
/// own, and the boot marks put the difference between them in the gigabytes. Both halves
/// come from the same forward pass instead -- the dense vector from the pooled output, the
/// sparse one from the token hidden states through the sparse head, whose whole weight is
/// the 1024 numbers in [`crate::bge_m3_sparse_linear`]. The second session is gone.
///
/// The halves still load independently. The dense one is required -- a provider without it
/// has nothing to answer with -- so its failure is this constructor's error. The sparse one
/// is not: its failure leaves the provider able to embed densely (the text path keeps
/// working) and is reported by name when something asks for a sparse vector, rather than
/// silently swallowing the request or taking the dense session down with it.
///
/// Loading reads weights from disk and never fetches them: fastembed looks in the
/// directory it was given (see [`FastEmbedProvider::try_new_with_cache_dir`]) and,
/// only if they are missing there, at a model hub. In a deployment with no route to
/// one, that fetch neither succeeds nor fails, so the weights have to be on disk
/// before the process starts.
pub struct FastEmbedProvider {
    dense_model: std::sync::Mutex<fastembed::TextEmbedding>,
    /// Absent when the sparse head could not be set up (its tokenizer or weights were
    /// missing); the reason is kept so a request that needed it can say what actually
    /// went wrong instead of reporting a generic refusal.
    sparse_head: Option<crate::sparse_head::SparseHead>,
    sparse_unavailable: Option<String>,
    dim: usize,
}

/// Whether a mounted cache directory actually holds weights.
///
/// fastembed's hub client answers a cache miss with a download, and that request has
/// no timeout. In a cluster that cannot reach the hub the process hangs at init
/// instead of starting without vectors -- 2026-11-19 on a single-node k3s, a profile
/// that enabled the weights against an empty hostPath did exactly that, and the init
/// probe reported only "not ready". A directory named by the deployment is therefore
/// checked before fastembed sees it: the ONNX files are what the model cannot load
/// without, and their absence is answered here, before any network call.
///
/// hf-hub's snapshot entries are symlinks into `blobs/`, so the walk follows links;
/// a check that skipped them would miss every weight it was looking for.
pub(crate) fn cache_dir_has_weights(dir: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let is_dir = if meta.is_symlink() {
            std::fs::metadata(&path)
                .map(|target| target.is_dir())
                .unwrap_or(false)
        } else {
            meta.is_dir()
        };
        if is_dir {
            if cache_dir_has_weights(&path) {
                return true;
            }
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("onnx"))
        {
            return true;
        }
    }
    false
}

/// 权重缓存目录的环境变量名。
///
/// 名字只写一份：embedding provider 与 reranker 在启动时都读它，两处各拼一遍时
/// 改名只会改一处，另一处照旧读一个再也没人设置的名字——而「读不到」在调用点上
/// 与「本来就没配」同形，权重目录静默退回默认位置。
pub(crate) const FASTEMBED_CACHE_DIR_ENV: &str = "FASTEMBED_CACHE_DIR";

/// 进程环境里点名的权重缓存目录。
pub(crate) fn cache_dir_from_env() -> Option<std::path::PathBuf> {
    std::env::var_os(FASTEMBED_CACHE_DIR_ENV).map(std::path::PathBuf::from)
}

/// The directory fastembed would actually read weights from: `HF_HOME` wins
/// (same precedence as hf-hub), then the explicit/mounted directory, then
/// `FASTEMBED_CACHE_DIR`, then fastembed's own `.fastembed_cache` default.
pub(crate) fn resolve_cache_dir(explicit: Option<std::path::PathBuf>) -> std::path::PathBuf {
    if let Some(home) = std::env::var_os("HF_HOME") {
        return std::path::PathBuf::from(home);
    }
    explicit
        .or_else(cache_dir_from_env)
        .unwrap_or_else(|| std::path::PathBuf::from(".fastembed_cache"))
}

impl FastEmbedProvider {
    /// Create a new provider using BGE-M3 for both dense and sparse embeddings,
    /// loading its weights from wherever fastembed's own cache setting points.
    ///
    /// `FASTEMBED_CACHE_DIR` is read here rather than left to fastembed, because a
    /// directory named by the deployment is also a promise about what is in it:
    /// [`Self::try_new_with_cache_dir`] refuses an empty one instead of letting the
    /// hub client go and fetch the weights.
    pub fn try_new() -> Result<Self, String> {
        Self::try_new_with_cache_dir(cache_dir_from_env())
    }

    /// The same, with the cache directory named here instead of falling back to
    /// that setting.
    ///
    /// A caller that mounts the weights at a path of its own has to say so: with no
    /// route to a model hub, the loader can only read weights already on disk, and
    /// fastembed otherwise looks for them under `FASTEMBED_CACHE_DIR` or a
    /// `.fastembed_cache` beside the working directory. Naming the directory here
    /// takes that variable out of the question.
    ///
    /// It does not take `HF_HOME` out of the question: the hub client prefers that
    /// variable over any directory it was handed, so a process that has it set reads
    /// somewhere else and the failure reads as a bad weight directory. Whoever loads
    /// a mounted directory has to leave `HF_HOME` unset.
    ///
    /// Both halves are set up from the same directory: the session and the sparse head
    /// read the same snapshot, down to the same weight files.
    pub fn try_new_with_cache_dir(cache_dir: Option<std::path::PathBuf>) -> Result<Self, String> {
        let cache_dir = resolve_cache_dir(cache_dir);
        if !cache_dir_has_weights(&cache_dir) {
            return Err(format!(
                "no ONNX weights under the cache directory {}: refusing to fetch them from \
                 the model hub (that request has no timeout, so an unreachable hub hangs this \
                 process instead of reporting a missing weight)",
                cache_dir.display()
            ));
        }
        let mut dense_options = fastembed::InitOptions::new(fastembed::EmbeddingModel::BGEM3)
            .with_show_download_progress(true)
            .with_cache_dir(cache_dir.clone());
        let head_dir = Some(cache_dir);

        // Dense first, and unconditionally required: it is the session every caller
        // needs, so a failure here is the provider failing, reported as such.
        let dense_model = fastembed::TextEmbedding::try_new(dense_options)
            .map_err(|e| format!("failed to load BGE-M3 dense embedding model: {e}"))?;
        crate::boot_mark::mark("embedding-dense");

        // The sparse head second, and independently: it failing is a degraded provider,
        // not a broken one. It costs no weights of its own -- it is a tokenizer and the
        // 1024 numbers below -- but it can still fail, on a directory that lacks the
        // tokenizer or the snapshot pointer, and that must not take dense down.
        let (sparse_head, sparse_unavailable) =
            match crate::sparse_head::SparseHead::load(head_dir.as_deref()) {
                Ok(head) => (Some(head), None),
                Err(e) => {
                    let reason = format!("failed to set up the BGE-M3 sparse head: {e}");
                    tracing::warn!(
                        "{reason}; dense embedding stays available, sparse requests will be \
                     refused until this is fixed"
                    );
                    (None, Some(reason))
                }
            };
        crate::boot_mark::mark("embedding-sparse");

        Ok(Self {
            dense_model: std::sync::Mutex::new(dense_model),
            sparse_head,
            sparse_unavailable,
            dim: 1024,
        })
    }

    /// Whether this provider can produce sparse vectors, and if not, what went wrong.
    ///
    /// A caller about to wire a sparse path can ask before it starts writing rows: an
    /// ingest loop that discovers this per document pays the same failure once per
    /// document, and the answer cannot change while the process runs.
    pub fn sparse_status(&self) -> Result<(), &str> {
        match (&self.sparse_head, &self.sparse_unavailable) {
            (Some(_), _) => Ok(()),
            (None, Some(reason)) => Err(reason.as_str()),
            // The two fields are set together; an absent session always carries its
            // reason. Answering "unavailable, reason unknown" would be a lie a caller
            // could not act on, so say so plainly instead.
            (None, None) => Err("the sparse embedding session is not present"),
        }
    }
}

#[async_trait::async_trait]
impl EmbeddingProvider for FastEmbedProvider {
    async fn embed(&self, texts: Vec<String>) -> SFResult<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        let refs: Vec<&str> = texts.iter().map(|s| s.as_str()).collect();
        let mut model = self.dense_model.lock().map_err(|e| {
            cog_core::SFError::Validation(format!("dense embedding model lock poisoned: {e}"))
        })?;
        let embeddings = model
            .embed(refs, None)
            .map_err(|e| cog_core::SFError::Validation(format!("dense embedding failed: {e}")))?;

        Ok(embeddings)
    }

    async fn embed_sparse(&self, texts: Vec<String>) -> SFResult<Vec<SparseEmbedding>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        // An empty batch is answered as an empty batch -- asking for zero vectors of
        // anything is satisfied by zero vectors -- but a non-empty one with no sparse
        // head is refused rather than answered with nothing, because a caller that stores
        // that nothing would be writing a row whose sparse column is empty for a
        // reason it cannot see.
        let Some(head) = self.sparse_head.as_ref() else {
            return Err(SFError::Config(format!(
                "this embedding provider has no sparse head; asked to embed {} text(s) as \
                 sparse vectors ({})",
                texts.len(),
                self.sparse_status().unwrap_err()
            )));
        };

        let mut model = self.dense_model.lock().map_err(|e| {
            cog_core::SFError::Validation(format!("dense embedding model lock poisoned: {e}"))
        })?;

        let mut out = Vec::with_capacity(texts.len());
        // The same batch size the tokenizer was configured around: padding goes to the
        // longest text in the batch, so a different grouping would size the rows
        // differently from the forward pass that produced them.
        for chunk in texts.chunks(crate::sparse_head::BATCH) {
            let refs: Vec<&str> = chunk.iter().map(|s| s.as_str()).collect();
            let encoded = head
                .tokenize(&refs)
                .map_err(|e| SFError::Validation(format!("sparse tokenization failed: {e}")))?;

            let raw = model.transform(&refs, None).map_err(|e| {
                SFError::Validation(format!("sparse embedding forward pass failed: {e}"))
            })?;
            let batches = raw.into_raw();
            let batch = batches.into_iter().next().ok_or_else(|| {
                SFError::Validation("sparse forward pass returned no batch".into())
            })?;
            let (shape, data) = token_hidden_states(&batch)?;
            out.extend(
                head.sparse_from_hidden(&encoded, &shape, data)
                    .map_err(|e| {
                        SFError::Validation(format!("sparse embedding failed for a batch: {e}"))
                    })?,
            );
        }

        Ok(out)
    }

    fn supports_sparse(&self) -> bool {
        self.sparse_head.is_some()
    }

    fn model_id(&self) -> &str {
        BGE_M3_MODEL_ID
    }

    fn dimension(&self) -> usize {
        self.dim
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 默认开以后，没有权重目录的部署必须快速拒载，不能走到 fastembed 那条无超时
    /// 的 HuggingFace 拉取上把插件 init 挂死。
    #[test]
    fn missing_weights_refuse_before_any_hub_fetch() {
        if std::env::var_os("HF_HOME").is_some() {
            return;
        }
        let dir =
            std::env::temp_dir().join(format!("cog-memory-no-weights-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let error = FastEmbedProvider::try_new_with_cache_dir(Some(dir.clone()))
            .err()
            .expect("an empty weight directory must be refused");
        assert!(error.contains("refusing to fetch"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
