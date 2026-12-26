import { useCallback, useEffect, useMemo, useState } from 'react';
import { getNavigation, type ClusterOverview } from '@/api/client';
import { useActiveAlerts } from '@/hooks/useActiveAlerts';
import { useAuth } from '@/hooks/useAuth';
import { useEventStream } from '@/hooks/useEventStream';
import { useLlmStatus } from '@/hooks/useLlmStatus';
import { useNotifications } from '@/hooks/useNotifications';
import { useResource, type Resource } from '@/hooks/useResource';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import { USE_MOCK } from '@/runtime';
import { AuthOverlay } from '@/overlay/AuthOverlay';
import { ShellServicesProvider, type ShellServices } from '@/shell/context';
import { TASK_FACT_KINDS, persistedTaskCursor, useTaskFoldStore } from '@/store/taskFoldStore';
import { useChatStore } from '@/store/chatStore';
import { useNotificationsStore } from '@/store/notificationsStore';
import { useBlobStore } from '@/store/blobStore';
import { useDatasetVersionsStore } from '@/store/datasetVersionsStore';
import { useReadingsStore } from '@/store/readingsStore';
import { useWorkbenchStore } from '@/store/workbenchStore';
import { useFlowStore } from '@/store/flowStore';
import { useCapabilitiesStore } from '@/store/capabilitiesStore';
import { useOutputStore } from '@/store/outputStore';
import { useProgressStore } from '@/store/progressStore';
import { usePluginsStore } from '@/store/pluginsStore';
import { useKeysStore } from '@/store/keysStore';
import { useHooksStore } from '@/store/hooksStore';
import { useAgentsStore } from '@/store/agentsStore';
import { useSnapshotsStore } from '@/store/snapshotsStore';
import { useTracesStore } from '@/store/tracesStore';
import { useGovernanceStore } from '@/store/governanceStore';
import { useEvalDatasetsStore } from '@/store/evalDatasetsStore';
import { useActionPlansStore } from '@/store/actionPlansStore';
import { useEvalReportsStore } from '@/store/evalReportsStore';
import { useWorkspacesStore } from '@/store/workspacesStore';
import { useDeliveryStore } from '@/store/deliveryStore';
import { useAlertsStore } from '@/store/alertsStore';
import { useChangesConsoleStore } from '@/store/changesConsoleStore';
import { useScmStore } from '@/store/scmStore';
import { useTokenStore } from '@/store/tokenStore';
import { useStorageStore } from '@/store/storageStore';
import { useProjectConsoleStore } from '@/store/projectConsoleStore';
import { useCollaborationStore } from '@/store/collaborationStore';
import { useTokenSpendStore } from '@/store/tokenSpendStore';
import {
  useBackendHealthStore,
  useClusterConsoleStore,
  useEventHistoryStore,
} from '@/store/opsConsoleStore';
import { useChangeTimelineStore } from '@/store/changeTimelineStore';
import { useTraceDetailStore } from '@/store/traceDetailStore';
import { useWikiConsoleStore } from '@/store/wikiConsoleStore';
import { useProjectsListStore } from '@/store/projectsListStore';
import { useAuditConsoleStore } from '@/store/auditConsoleStore';
import { useAgentConversationStore } from '@/store/agentConversationStore';
import { useProjectAuditStore } from '@/store/projectAuditStore';
import { Shell } from '@/shell/Shell';

/**
 * 入口：先判身份，再把跨面共用的读数装进工作台。
 *
 * 共用读数放在这一层而不是各面自己读：状态条、侧栏、问题面板、收件箱要看到
 * 同一个数，否则同一秒里两处会给出两个不同的答案，而读者还不知道该信谁。
 */
export default function App() {
  const auth = useAuth();
  const signedIn = USE_MOCK || auth.isAuthenticated;

  const wsUrl = auth.token
    ? `${
        import.meta.env.VITE_WS_URL ??
        `${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}`
      }/ws?token=${auth.token}&platform=web`
    : '';

  // 本地派生缓存里的游标：有就从它续读，没缓存就从流开头重放；缓存不是事实源。
  const initialFactCursor = useMemo(() => persistedTaskCursor(), []);
  const { clientRef } = useEventStream({
    mock: USE_MOCK,
    url: wsUrl,
    // 任务状态不走 `agent:<id>` 面，它按 `task:<id>` 分频道。只订 agent 面时
    // 界面上一件事都看不见任务在动，而总线上它一直在动。
    //
    // `resource:*` 是第三种：REST 侧一次写成功，网关就往 `resource:<前缀>` 上发一帧
    // 「这个面下的读数过期了」。少了这一条订阅，设置、存储、变更流水这些面在界面上
    // 只能靠各自的轮询往前走——它们订的那些 `resourceKey(...)` 键一次都不会被抬起。
    channels: ['agent:*', 'task:*', 'hooks', 'resource:*'],
    onNotification: (notification) =>
      useNotificationsStore.getState().receive(notification),
    // 任务面的事实流：连上后从游标分页重放 task 族事实直到追平，再由客户端折叠；
    // 没有快照这种第二份形状，这一面也不再定时重读 REST。
    factKinds: TASK_FACT_KINDS,
    initialFactCursor,
    onFact: (fact) => useTaskFoldStore.getState().applyFact(fact),
    onState: (frame) => {
      const at = new Date().toISOString();
      if (frame.projection === 'workbench') {
        const page = frame.rows[0] as never;
        if (page) useWorkbenchStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'processes') {
        const page = frame.rows[0] as never;
        if (page) useFlowStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'capabilities') {
        const page = frame.rows[0] as never;
        if (page) useCapabilitiesStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'output') {
        const page = frame.rows[0] as never;
        if (page) useOutputStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'progress') {
        const page = frame.rows[0] as never;
        if (page) useProgressStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'plugins') {
        const page = frame.rows[0] as { plugins?: never[] } | undefined;
        if (page) usePluginsStore.getState().apply(page.plugins ?? [], at);
        return;
      }
      if (frame.projection === 'keys') {
        const page = frame.rows[0] as { keys?: never[] } | undefined;
        if (page) useKeysStore.getState().apply(page.keys ?? [], at);
        return;
      }
      if (frame.projection === 'hooks') {
        const page = frame.rows[0] as { hooks?: never[] } | undefined;
        if (page) useHooksStore.getState().applyHooks(page.hooks ?? []);
        return;
      }
      if (frame.projection === 'hooks_health') {
        const page = frame.rows[0] as never;
        if (page) useHooksStore.getState().applyHealth(page);
        return;
      }
      if (frame.projection === 'agents') {
        const page = frame.rows[0] as never;
        if (page) useAgentsStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'snapshots') {
        const page = frame.rows[0] as { snapshots?: never[] } | undefined;
        if (page) useSnapshotsStore.getState().apply(page.snapshots ?? [], at);
        return;
      }
      if (frame.projection === 'traces') {
        const page = frame.rows[0] as { traces?: never[] } | undefined;
        if (page) useTracesStore.getState().apply(page.traces ?? [], at);
        return;
      }
      if (frame.projection === 'governance_faces') {
        const page = frame.rows[0] as never;
        if (page) useGovernanceStore.getState().applyFaces(page, at);
        return;
      }
      if (frame.projection === 'governance_drift') {
        const page = frame.rows[0] as never;
        if (page) useGovernanceStore.getState().applyDrift(page, at);
        return;
      }
      if (frame.projection === 'governance_principles') {
        const page = frame.rows[0] as never;
        if (page) useGovernanceStore.getState().applyPrinciples(page, at);
        return;
      }
      if (frame.projection === 'eval_datasets') {
        const page = frame.rows[0] as never;
        if (page) useEvalDatasetsStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'action_plans') {
        const page = frame.rows[0] as { plans?: never[] } | undefined;
        if (page) useActionPlansStore.getState().apply(page.plans ?? [], at);
        return;
      }
      if (frame.projection === 'eval_reports') {
        const page = frame.rows[0] as never;
        if (page) useEvalReportsStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'workspaces') {
        const page = frame.rows[0] as { workspaces?: never[] } | undefined;
        if (page) useWorkspacesStore.getState().apply(page.workspaces ?? [], at);
        return;
      }
      if (frame.projection === 'delivery') {
        const page = frame.rows[0] as never;
        if (page) useDeliveryStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'active_alerts') {
        const page = frame.rows[0] as never;
        if (page) useAlertsStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'changes_console') {
        const page = frame.rows[0] as never;
        if (page) useChangesConsoleStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'scm_status') {
        const page = frame.rows[0] as never;
        if (page) useScmStore.getState().applyStatus(page, at);
        return;
      }
      if (frame.projection === 'scm_log') {
        const page = frame.rows[0] as never;
        if (page) useScmStore.getState().applyLog(page, at);
        return;
      }
      if (frame.projection === 'project_audit') {
        const page = frame.rows[0] as
          | { project_id?: string; data?: never | null; error?: string | null }
          | undefined;
        if (page?.project_id) {
          useProjectAuditStore
            .getState()
            .apply(page.project_id, page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'agent_conversation') {
        const page = frame.rows[0] as
          | { agent_id?: string; data?: { messages?: never[] } | null; error?: string | null }
          | undefined;
        if (page?.agent_id) {
          useAgentConversationStore
            .getState()
            .apply(
              page.agent_id,
              page.data?.messages ?? null,
              page.error ?? null,
              at
            );
        }
        return;
      }
      if (frame.projection === 'audit_events') {
        const page = frame.rows[0] as
          | { data?: never[] | null; error?: string | null }
          | undefined;
        if (page) {
          useAuditConsoleStore
            .getState()
            .applyEvents(page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'audit_stream') {
        const page = frame.rows[0] as
          | { data?: never | null; error?: string | null }
          | undefined;
        if (page) {
          useAuditConsoleStore
            .getState()
            .applyStream(page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'notifications') {
        const page = frame.rows[0] as
          | { data?: never | null; error?: string | null }
          | undefined;
        if (page) {
          useNotificationsStore
            .getState()
            .applyPage((page.data as never) ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'dataset_versions') {
        const page = frame.rows[0] as
          | { name?: string; data?: never | null; error?: string | null }
          | undefined;
        if (page?.name) {
          useDatasetVersionsStore
            .getState()
            .apply(page.name, (page.data as never) ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'chat_sessions') {
        const page = frame.rows[0] as
          | { data?: { items?: never[] } | null; error?: string | null }
          | undefined;
        if (page) {
          useChatStore
            .getState()
            .applySessionList(page.data?.items ?? [], page.error ?? null);
        }
        return;
      }
      if (frame.projection === 'chat_messages') {
        const page = frame.rows[0] as
          | { session_id?: string; data?: { items?: never[] } | null; error?: string | null }
          | undefined;
        if (page?.session_id) {
          useChatStore
            .getState()
            .applyTranscript(
              page.session_id,
              page.data?.items ?? null,
              page.error ?? null
            );
        }
        return;
      }
      if (frame.projection === 'projects_list') {
        const page = frame.rows[0] as
          | { key?: string; data?: never; error?: string | null }
          | undefined;
        if (page) {
          useProjectsListStore
            .getState()
            .apply(page.key ?? '', page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'action_plan_detail') {
        const page = frame.rows[0] as
          | { id?: string; data?: never; error?: string | null }
          | undefined;
        if (page?.id) {
          useActionPlansStore
            .getState()
            .applyDetail(page.id, page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'eval_report_detail') {
        const page = frame.rows[0] as
          | { report_id?: string; data?: never; error?: string | null }
          | undefined;
        if (page?.report_id) {
          useEvalReportsStore
            .getState()
            .applyDetail(page.report_id, page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'wiki_console') {
        const page = frame.rows[0] as never;
        if (page) useWikiConsoleStore.getState().applyConsole(page, at);
        return;
      }
      if (frame.projection === 'wiki_document') {
        const page = frame.rows[0] as
          | { path?: string; data?: never; error?: string | null }
          | undefined;
        if (page?.path) {
          useWikiConsoleStore
            .getState()
            .applyDocument(page.path, page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'trace_detail') {
        const page = frame.rows[0] as never;
        if (page) useTraceDetailStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'change_timeline') {
        const page = frame.rows[0] as never;
        if (page) useChangeTimelineStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'cluster_console') {
        const page = frame.rows[0] as never;
        if (page) useClusterConsoleStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'event_history') {
        const page = frame.rows[0] as
          | { data?: never[] | null; error?: string | null }
          | undefined;
        if (page) {
          useEventHistoryStore
            .getState()
            .apply(page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'backend_health') {
        const page = frame.rows[0] as
          | { data?: never | null; error?: string | null }
          | undefined;
        if (page) {
          useBackendHealthStore
            .getState()
            .apply(page.data ?? null, page.error ?? null, at);
        }
        return;
      }
      if (frame.projection === 'token_spend') {
        const page = frame.rows[0] as never;
        if (page) useTokenSpendStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'collaboration_graph') {
        const page = frame.rows[0] as never;
        if (page) useCollaborationStore.getState().applyGraph(page, at);
        return;
      }
      if (frame.projection === 'task_collaboration') {
        const page = frame.rows[0] as never;
        if (page) useCollaborationStore.getState().applyLinks(page, at);
        return;
      }
      if (frame.projection === 'project_console') {
        const page = frame.rows[0] as never;
        if (page) useProjectConsoleStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'token_console') {
        const page = frame.rows[0] as never;
        if (page) useTokenStore.getState().apply(page, at);
        return;
      }
      if (frame.projection === 'storage_console') {
        const page = frame.rows[0] as never;
        if (page) useStorageStore.getState().apply(page, at);
        return;
      }
      useTaskFoldStore.getState().applyState(frame.rows, frame.cursor, at);
    },
    onReadings: (frame) =>
      useReadingsStore
        .getState()
        .apply(frame.source, frame.as_of, frame.readings as never),
    onBlob: (frame) => useBlobStore.getState().apply(frame),
    onFactSubscribed: (info) => {
      if (!info.more) useTaskFoldStore.getState().markStreamReady();
    },
    onOpError: (code, message, projection) => {
      const text = `${code}：${message}`;
      useBlobStore.getState().failPending(code, message);
      switch (projection) {
        case 'token_console':
          useTokenStore.getState().setError(text);
          break;
        case 'changes_console':
          useChangesConsoleStore.getState().setError(text);
          break;
        case 'agents':
          useAgentsStore.getState().setError(text);
          break;
        case 'workbench':
          useWorkbenchStore.getState().setError(text);
          break;
        case 'cluster_console':
          useClusterConsoleStore.getState().setError(text);
          break;
        default:
          useTaskFoldStore.getState().setError(text);
      }
    },
  });

  const notifications = useNotifications(signedIn && !USE_MOCK, clientRef);

  const llm = useLlmStatus(signedIn && !USE_MOCK);
  const alerts = useActiveAlerts(signedIn && !USE_MOCK, 30_000, clientRef);
  const clusterPage = useClusterConsoleStore((s) => s.page);
  const clusterAt = useClusterConsoleStore((s) => s.at);
  const refreshCluster = useCallback(() => {
    clientRef.current?.requestProjection('cluster_console');
  }, [clientRef]);
  useEffect(() => {
    if (signedIn && !USE_MOCK) refreshCluster();
  }, [signedIn, refreshCluster]);
  // 状态条上那几个数是全平台共用的，订的面也宽：任务、执行者、告警都算数。
  useKindTickedRefresh(['tasks', 'agents', 'alerts', resourceKey('cluster')], refreshCluster);
  const overview: Resource<ClusterOverview> = {
    data: clusterPage?.overview.data ?? null,
    error: clusterPage?.overview.error ?? null,
    loading: clusterPage === null,
    refresh: refreshCluster,
    what: '集群概况（同源派生投影）',
    at: clusterAt,
    pollMs: 0,
  };

  // 导航清单由服务端按角色与 workspace 声明；读不到时退回全量面，不把一次
  // 读取失败变成「这个人没有任何面」。
  const navigation = useResource('导航', getNavigation, 60_000, signedIn && !USE_MOCK);

  const [conversations, setConversations] = useState(false);
  const [llmSetup, setLlmSetup] = useState(false);
  const [webSearch, setWebSearch] = useState(false);
  const [credentials, setCredentials] = useState(false);

  const openConversations = useCallback(() => setConversations(true), []);
  const closeConversations = useCallback(() => setConversations(false), []);
  const openLlmSetup = useCallback(() => setLlmSetup(true), []);
  const closeLlmSetup = useCallback(() => setLlmSetup(false), []);
  const openWebSearch = useCallback(() => setWebSearch(true), []);
  const closeWebSearch = useCallback(() => setWebSearch(false), []);
  const openCredentials = useCallback(() => setCredentials(true), []);
  const closeCredentials = useCallback(() => setCredentials(false), []);

  const services = useMemo<ShellServices>(
    () => ({
      username: auth.username,
      clientRef,
      overview,
      navigation,
      alerts,
      notifications,
      llm,
      signOut: auth.signOut,
      overlays: {
        conversations,
        llmSetup,
        webSearch,
        credentials,
        openConversations,
        closeConversations,
        openLlmSetup,
        closeLlmSetup,
        openWebSearch,
        closeWebSearch,
        openCredentials,
        closeCredentials,
      },
    }),
    [
      auth.username,
      auth.signOut,
      clientRef,
      overview,
      navigation,
      alerts,
      notifications,
      llm,
      conversations,
      llmSetup,
      webSearch,
      credentials,
      openConversations,
      closeConversations,
      openLlmSetup,
      closeLlmSetup,
      openWebSearch,
      closeWebSearch,
      openCredentials,
      closeCredentials,
    ]
  );

  if (!signedIn) {
    return (
      <div className="relative h-screen w-screen overflow-hidden bg-[var(--ink-1000)]">
        <AuthOverlay
          onLogin={auth.signIn}
          onPlatformToken={auth.signInPlatformToken}
          error={auth.error}
          isLoading={auth.isLoading}
        />
      </div>
    );
  }

  return (
    <ShellServicesProvider services={services}>
      <Shell />
    </ShellServicesProvider>
  );
}
