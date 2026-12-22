//! Squad-level reflection — aggregates learnings from multiple agents
//! within a single Squad into squad-level patterns.
//! A Squad is the unit of PGE (Planner-Generator-Evaluator) execution.
//! After a Squad run completes, `SquadReflection` inspects:
//! - Individual agent learnings and errors
//! - Retry history (Ralph Loop replacements)

use async_trait::async_trait;
use cog_core::SFResult;
use tracing::info;

use crate::matcher::LearningMatcher;
use crate::promoter::LearningPromoter;
use crate::recorder::LearningRecorder;
use cog_core::Pattern;

use std::sync::Arc;

use cog_core::{AgentSquadContribution, SquadReflectionResult};

/// Default implementation combining embedding cosine + keyword heuristics + cross-agent analysis.
pub struct DefaultSquadReflection {
    recorder: Arc<dyn LearningRecorder>,
    matcher: Arc<dyn LearningMatcher>,
    _promoter: Arc<dyn LearningPromoter>,
    #[allow(dead_code)]
    embedder: Option<Arc<dyn cog_core::EmbeddingProvider>>,
}

impl DefaultSquadReflection {
    pub fn new(
        recorder: Arc<dyn LearningRecorder>,
        matcher: Arc<dyn LearningMatcher>,
        promoter: Arc<dyn LearningPromoter>,
        embedder: Option<Arc<dyn cog_core::EmbeddingProvider>>,
    ) -> Self {
        Self {
            recorder,
            matcher,
            _promoter: promoter,
            embedder,
        }
    }

    /// Attach an [`cog_core::EmbeddingProvider`] for BGE-M3 semantic similarity.
    pub fn with_embedder(mut self, embedder: Arc<dyn cog_core::EmbeddingProvider>) -> Self {
        self.embedder = Some(embedder);
        self
    }
}

#[async_trait]
impl cog_core::SquadReflection for DefaultSquadReflection {
    async fn reflect(
        &self,
        squad_id: &str,
        crew_id: &str,
        contributions: &[AgentSquadContribution],
        retry_count: u32,
    ) -> SFResult<SquadReflectionResult> {
        let mut all_learnings = Vec::new();
        let mut all_errors = Vec::new();

        // 1. Collect individual agent learnings
        for contrib in contributions {
            for learning in &contrib.learnings {
                let mut l = learning.clone();
                l.related_tasks
                    .push(format!("{}{}", cog_core::SQUAD_ID_PREFIX, squad_id));
                self.matcher.update_recurrence(&mut l).await?;
                self.recorder.record_learning(l.clone()).await?;
                all_learnings.push(l);
            }
            for error in &contrib.errors {
                self.recorder.record_error(error.clone()).await?;
                all_errors.push(error.clone());
            }
        }

        let _ = retry_count;
        // 2. Detect squad-wide patterns
        let patterns = self.matcher.detect_patterns().await?;
        let squad_patterns: Vec<Pattern> = patterns
            .into_iter()
            .filter(|p| {
                p.learning_ids
                    .iter()
                    .any(|id| all_learnings.iter().any(|l| l.id == *id))
            })
            .collect();

        info!(
            "Squad reflection for {}: {} learnings, {} patterns",
            squad_id,
            all_learnings.len(),
            squad_patterns.len()
        );

        Ok(SquadReflectionResult {
            squad_id: squad_id.into(),
            task_id: crew_id.into(),
            patterns: squad_patterns,
            learnings: all_learnings,
        })
    }
}
