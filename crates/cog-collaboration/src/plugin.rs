//! Collaboration plugin — implements [`cog_core::SystemPlugin`].

use std::sync::Arc;
use tracing::{info, warn};

/// Collaboration plugin that publishes [`crate::CollaborationExecutor`] as a
/// [`cog_core::TaskExecutor`] via pin-style.
pub struct CollaborationPlugin;

impl CollaborationPlugin {
    /// Create the collaboration plugin.
    pub fn new() -> Self {
        Self
    }
}

impl Default for CollaborationPlugin {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl cog_core::SystemPlugin for CollaborationPlugin {
    fn name(&self) -> &'static str {
        "collaboration"
    }

    async fn init(&mut self, ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        info!("CollaborationPlugin initialized");

        // Observable publish (pin-style)
        let observable = crate::observable::global_observable();
        // The yield and diff-source counters are written through the metrics
        // backend rather than kept in the observable, so the sink has to be
        // taken here: this is the only place the plugin context is in hand, and
        // the writing methods have nowhere else to get it from.
        if let Some(backend) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
            observable.install_metrics_backend(backend);
        } else {
            warn!(
                "no metrics backend published; the self-evolution yield and \
                 change-diff-source counters will not be recorded"
            );
        }
        // The saved-call ledger, taken here for the same reason: this is the
        // only place the plugin context is in hand. A deployment without it
        // loses the durable half of every saving — the skips still show on the
        // realtime series, so the absence is a narrowing of the account rather
        // than a silence about it.
        if let Some(sink) = ctx.consume_service::<dyn cog_core::LlmSkipSink>() {
            observable.install_skip_sink(sink);
        } else {
            warn!(
                "no saved-call sink published; skipped calls will not be recorded \
                 durably, and the windows they were saved in will read as windows \
                 with no spend"
            );
        }
        ctx.publish_observable(observable);
        info!("CollaborationPlugin observable published");

        let llm_provider = ctx.consume_service::<dyn cog_core::LlmClient>();

        // Read before the LLM gate: whether this process holds a knowledge
        // backend does not depend on whether it holds an LLM, and the absence
        // has to be reported even when no executor is published at all.
        let knowledge_backend = ctx.consume_service::<dyn cog_core::KnowledgeBackend>();

        if let Some(ref llm) = llm_provider {
            let hook_engine = ctx.consume_service::<dyn cog_core::HookEngine>();
            let squad_reflection = ctx.consume_service::<dyn cog_core::SquadReflection>();
            let change_sinks = ctx.consume_all_services::<dyn cog_core::ChangeSink>();
            let reflection_engine = ctx.consume_service::<dyn cog_core::ReflectionEngine>();
            let agent_manager = ctx.consume_service::<dyn cog_core::AgentManager>();
            let skill_registry = ctx.consume_service::<dyn cog_core::ExternalSkillRegistry>();
            let state_backend = ctx.consume_service::<dyn cog_core::StateBackend>();
            let round_events = ctx.consume_service::<dyn cog_core::RoundEvents>();
            let intent_events = ctx.consume_service::<dyn cog_core::EventStore>();
            let stage_store = ctx.consume_service::<dyn cog_core::PgeStageStore>();
            let principle_ledger = ctx.consume_service::<dyn cog_core::PrincipleLedgerStore>();
            let change_ledger = ctx.consume_service::<dyn cog_core::ChangeLedgerStore>();

            // self_review / pge / boundary 是 cog-collaboration 自有配置段，
            // 自读 cogneva.json（core config.rs 不聚合单 crate 配置）。
            let mut collab = crate::CollaborationExecutor::new()
                .with_llm_provider(llm.clone())
                .with_boundary_config(crate::BoundaryConfig::load()?);

            // The self-review switch is the ablation knob: disabled by default,
            // enabled only when the deployment turns it on.
            if let Some(self_review) = crate::SelfReviewSettings::load()?.to_config() {
                collab = collab.with_self_review(self_review);
            }

            let pge = crate::PgeSettings::load()?;
            if !pge.schemas.is_empty() {
                collab = collab.with_pge_schemas(pge.schemas.clone());
            }
            collab = collab.with_local_repair_max(pge.local_repair_max);
            // 每个阶段产物在下一通调用之前就记下来：这条流水线一次运行要串起
            // 最多七通推理调用，任何一通因为上游配额耗尽而失败都会把已经付过费
            // 的计划、diff 与判词一起带走——而下一趟还会再买一遍。
            match stage_store {
                Some(store) => collab = collab.with_stage_store(store),
                None => warn!(
                    "no PGE stage-product store published; a run that dies between two \
                     inference calls loses its plan, diff and verdict and the next pass \
                     buys them again"
                ),
            }

            // 原则账没接上时不拦启动：生成照样跑，只是这一轮没有任何一条项目原则
            // 被递进来。这里要的是一条具名日志——「这次没带原则」与「这些文件上
            // 没有原则」在输出上看不出分别，只有这条日志能把两者分开。
            match principle_ledger {
                Some(ledger) => collab = collab.with_principle_ledger(ledger),
                None => warn!(
                    "no principle ledger published; a generation round writes without the \
                     principles that record a gate on the paths it touches"
                ),
            }

            collab = collab.with_ralph_config(crate::RalphSettings::load()?.to_loop_config());

            if let Some(ref hook) = hook_engine {
                collab = collab.with_hook_engine(hook.clone());
            }
            if let Some(ref reflection) = squad_reflection {
                collab = collab.with_squad_reflection(reflection.clone());
            }
            for sink in change_sinks {
                collab = collab.with_change_sink(sink);
            }
            if let Some(ref engine) = reflection_engine {
                collab = collab.with_reflection_engine(engine.clone());
            }
            if let Some(ref manager) = agent_manager {
                collab = collab.with_agent_manager(manager.clone());
            }
            if let Some(ref kb) = knowledge_backend {
                collab = collab.with_knowledge_backend(kb.clone());
            }
            if let Some(ref registry) = skill_registry {
                collab = collab.with_skill_registry(registry.clone());
            }
            if let Some(ref backend) = state_backend {
                collab = collab.with_state_backend(backend.clone());
            }
            if let Some(ref events) = round_events {
                collab = collab.with_round_events(events.clone());
            }
            if let Some(ref events) = intent_events {
                collab = collab.with_intent_events(events.clone());
            }
            if let Some(ledger) = change_ledger {
                collab = collab.with_change_ledger(ledger);
            }
            if let Some(objects) = ctx.consume_service::<dyn cog_core::ObjectBackend>() {
                collab = collab.with_object_backend(objects);
            }
            collab = collab.with_doc_sync_service(Arc::new(LateDocSync::new(ctx.clone())));
            // 意图的读面：planner 的那一次调用读「还没派生的意图」，分类不另买一次调用。
            if let Some(reader) = ctx.consume_service::<dyn cog_core::IntentReader>() {
                collab = collab.with_intent_reader(reader);
            }
            // 名册接上之后，账与日志里的署名读的是名册行的工号＋名字，而不是
            // 按 id 现算的第二个名字。
            if let Some(roster) = ctx.consume_service::<dyn cog_core::AgentRegistry>() {
                collab = collab.with_roster(roster);
            }
            // 判据的修订：计划只做一次，但每一轮开始前读一次修订，换了就对着新的
            // 那段话说。没有这个读面的进程行为与从前一样。
            if let Some(revisions) = ctx
                .consume_service::<dyn cog_core::contract::terminal_revision::TerminalRevisions>()
            {
                collab = collab.with_terminal_revisions(revisions);
            }
            // 池停供时这条执行器手里的 Ralph 循环不再开新轮。闸由 supervisor
            // 发布，而它不是本插件的 `requires`——两者落在同一层、并发 init，
            // 现在读它读到的是运气。句柄延后到第一次被问时才解析，那时所有
            // init 都已结束；没有 supervisor 的部署取不到闸，行为与从前一样。
            collab =
                collab.with_pause_gate(Arc::new(crate::pause_gate::LateGate::new(ctx.clone())));

            let collab = Arc::new(collab);
            ctx.publish_service::<dyn cog_core::TaskExecutor>(collab.clone());
            ctx.publish_service::<dyn cog_core::contract::work_item::WorkItemHandoff>(collab);
            info!("CollaborationPlugin CollaborationExecutor published");
        } else {
            info!("CollaborationPlugin: no LLM provider available, skipping publish");
        }

        // A process that holds no knowledge backend consults nothing, and the
        // retrieval series shows that as the same empty face a build carrying
        // no such reading shows. Say it in the series' own cells instead: the
        // backend is built only when the wiki layer is reachable, so a process
        // without it holds no layer at all.
        if knowledge_backend.is_none() {
            if let Some(metrics) = ctx.consume_service::<dyn cog_core::MetricsBackend>() {
                cog_core::contract::knowledge::publish_no_knowledge_backend(&metrics).await;
            }
        }

        Ok(())
    }

    async fn start(&self, _ctx: &cog_core::PluginContext) -> cog_core::SFResult<()> {
        Ok(())
    }

    async fn shutdown(&self) -> cog_core::SFResult<()> {
        info!("CollaborationPlugin shutdown");
        Ok(())
    }
}

/// Late-resolved design-document writeback intake: the wiki plugin publishes it
/// in another layer, so the first draft submission resolves it after init.
struct LateDocSync(cog_core::LateService<dyn cog_core::contract::event_doc_sync::DocSyncService>);

impl LateDocSync {
    fn new(ctx: cog_core::PluginContext) -> Self {
        Self(cog_core::LateService::new(ctx))
    }
}

#[async_trait::async_trait]
impl cog_core::contract::event_doc_sync::DocSyncService for LateDocSync {
    async fn project_snapshot(
        &self,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
        self.0
            .get()
            .ok_or_else(|| {
                cog_core::SFError::Config("design-doc sync service is not published".into())
            })?
            .project_snapshot(agent_id, task_id)
            .await
    }

    async fn submit_design_writeback(
        &self,
        doc_path: &str,
        content: &str,
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
        self.0
            .get()
            .ok_or_else(|| {
                cog_core::SFError::Config("design-doc sync service is not published".into())
            })?
            .submit_design_writeback(
                doc_path,
                content,
                base_rev,
                base_sha256,
                object_ref,
                agent_id,
                task_id,
            )
            .await
    }

    async fn submit_principle_writeback(
        &self,
        doc_path: &str,
        sealed_envelope: &[u8],
        base_rev: &str,
        base_sha256: &str,
        object_ref: &str,
        agent_id: Option<&str>,
        task_id: Option<&str>,
    ) -> cog_core::SFResult<Vec<cog_core::contract::event_doc_sync::DocSyncFact>> {
        self.0
            .get()
            .ok_or_else(|| {
                cog_core::SFError::Config("design-doc sync service is not published".into())
            })?
            .submit_principle_writeback(
                doc_path,
                sealed_envelope,
                base_rev,
                base_sha256,
                object_ref,
                agent_id,
                task_id,
            )
            .await
    }
}

/// Factory function for registration.
pub fn factory() -> Box<dyn cog_core::SystemPlugin> {
    Box::new(CollaborationPlugin::new())
}

/// Static descriptor for auto-discovery.
pub const DESCRIPTOR: cog_core::PluginDescriptor = cog_core::PluginDescriptor {
    name: "collaboration",
    requires: &["llm", "reflection", "agent"],
    optional_requires: &[],
    factory,
};
