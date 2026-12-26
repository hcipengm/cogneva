import { useCallback, useEffect } from 'react';
import type { AgentTrace } from '@/api/client';
import type { Resource } from '@/hooks/useResource';
import { useServices } from '@/shell/context';
import { useOnStreamOpen } from '@/hooks/useStreamDrivenRefresh';
import { useActionPlansStore } from '@/store/actionPlansStore';
import { useProjectAuditStore } from '@/store/projectAuditStore';
import { useEvalReportsStore } from '@/store/evalReportsStore';
import { useTraceDetailStore } from '@/store/traceDetailStore';
import {
  useBackendHealthStore,
  useClusterConsoleStore,
  useEventHistoryStore,
  type ClusterConsolePage,
  type ConsoleSection,
} from '@/store/opsConsoleStore';

function useProjectionRefresh(projection: string, params?: Record<string, unknown>) {
  const { clientRef } = useServices();
  const refresh = useCallback(() => {
    clientRef.current?.requestProjection(projection, undefined, undefined, params);
  }, [clientRef, projection, params]);
  useOnStreamOpen(refresh);
  return refresh;
}

/** 外部系统读数（集群/监管者/拓扑/配额/健康/历史事件）走固定 op 的同源派生投影。 */
export function useClusterConsoleLoader(): () => void {
  const refresh = useProjectionRefresh('cluster_console');
  useEffect(() => {
    refresh();
  }, [refresh]);
  return refresh;
}

export function useClusterConsoleSection<T>(
  what: string,
  pick: (page: ClusterConsolePage) => ConsoleSection<T>,
  load = false
): Resource<T> {
  const refresh = useProjectionRefresh('cluster_console');
  const page = useClusterConsoleStore((s) => s.page);
  const at = useClusterConsoleStore((s) => s.at);
  const storeError = useClusterConsoleStore((s) => s.error);
  useEffect(() => {
    if (load) refresh();
  }, [load, refresh]);
  const section = page ? pick(page) : undefined;
  return {
    data: section?.data ?? null,
    error: section?.error ?? storeError,
    loading: page === null && storeError === null,
    refresh,
    what,
    at,
    pollMs: 0,
  };
}

export function useBackendHealthReading(): Resource<import('@/api/client').BackendHealthMatrix> {
  const refresh = useProjectionRefresh('backend_health');
  const health = useBackendHealthStore((s) => s.health);
  const error = useBackendHealthStore((s) => s.error);
  const at = useBackendHealthStore((s) => s.at);
  useEffect(() => {
    refresh();
  }, [refresh]);
  return {
    data: health,
    error,
    loading: health === null && error === null,
    refresh,
    what: '后端健康（同源派生投影）',
    at,
    pollMs: 0,
  };
}

export function useEventHistoryReading(): Resource<Record<string, unknown>[]> {
  const refresh = useProjectionRefresh('event_history');
  const events = useEventHistoryStore((s) => s.events);
  const error = useEventHistoryStore((s) => s.error);
  const at = useEventHistoryStore((s) => s.at);
  useEffect(() => {
    refresh();
  }, [refresh]);
  return {
    data: events,
    error,
    loading: events === null && error === null,
    refresh,
    what: '历史事件（同源派生投影）',
    at,
    pollMs: 0,
  };
}

export function useTraceDetail(
  traceId: string | null,
  what: string
): Resource<AgentTrace | null> {
  const { clientRef } = useServices();
  const stored = useTraceDetailStore((s) => (traceId ? s.traces[traceId] : undefined));
  const refresh = useCallback(() => {
    if (traceId) {
      clientRef.current?.requestProjection('trace_detail', undefined, undefined, {
        trace_id: traceId,
      });
    }
  }, [clientRef, traceId]);
  useEffect(() => {
    refresh();
  }, [refresh]);
  return {
    data: stored?.data ?? null,
    error: null,
    loading: traceId !== null && stored === undefined,
    refresh,
    what,
    at: stored?.at ?? null,
    pollMs: 0,
  };
}

export function useActionPlanDetail(
  id: string | null,
  what: string
): Resource<import('@/api/client').StoredActionPlanView | null> {
  const { clientRef } = useServices();
  const stored = useActionPlansStore((s) => (id ? s.details[id] : undefined));
  const refresh = useCallback(() => {
    if (id) {
      clientRef.current?.requestProjection('action_plan_detail', undefined, undefined, { id });
    }
  }, [clientRef, id]);
  useEffect(() => {
    refresh();
  }, [refresh]);
  return {
    data: stored?.data ?? null,
    error: stored?.error ?? null,
    loading: id !== null && stored === undefined,
    refresh,
    what,
    at: stored?.at ?? null,
    pollMs: 0,
  };
}

export function useEvalReportDetail(
  reportId: string | null,
  what: string
): Resource<import('@/api/client').EvalReportDetail | null> {
  const { clientRef } = useServices();
  const stored = useEvalReportsStore((s) => (reportId ? s.details[reportId] : undefined));
  const refresh = useCallback(() => {
    if (reportId) {
      clientRef.current?.requestProjection('eval_report_detail', undefined, undefined, {
        report_id: reportId,
      });
    }
  }, [clientRef, reportId]);
  useEffect(() => {
    refresh();
  }, [refresh]);
  return {
    data: stored?.data ?? null,
    error: stored?.error ?? null,
    loading: reportId !== null && stored === undefined,
    refresh,
    what,
    at: stored?.at ?? null,
    pollMs: 0,
  };
}

export function useProjectAudit(
  projectId: string,
  limit: number,
  what: string
): Resource<import('@/api/client').ProjectAuditReading | null> {
  const { clientRef } = useServices();
  const stored = useProjectAuditStore((s) => s.pages[projectId]);
  const refresh = useCallback(() => {
    clientRef.current?.requestProjection('project_audit', undefined, undefined, {
      project_id: projectId,
      limit,
    });
  }, [clientRef, projectId, limit]);
  useEffect(() => {
    refresh();
  }, [refresh]);
  return {
    data: stored?.data ?? null,
    error: stored?.error ?? null,
    loading: stored === undefined,
    refresh,
    what,
    at: stored?.at ?? null,
    pollMs: 0,
  };
}
