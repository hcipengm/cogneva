import { create } from 'zustand';
import type { AgentTrace } from '@/api/client';

/** 单条轨迹正文：网关同源派生投影帧 `state@cursor(trace_detail)` 给出。 */
interface TraceDetailStore {
  traces: Record<string, { data: AgentTrace; at: string }>;
  apply: (trace: AgentTrace, at: string) => void;
}

export const useTraceDetailStore = create<TraceDetailStore>((set) => ({
  traces: {},
  apply: (trace, at) =>
    set((state) => ({
      traces: { ...state.traces, [trace.trace_id]: { data: trace, at } },
    })),
}));
