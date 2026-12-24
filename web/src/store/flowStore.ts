import { create } from 'zustand';
import type { ProcessOverview } from '@/api/client';

/** 流程总览：网关同源派生投影帧 `state@cursor(processes)` 给出。 */
interface FlowStore {
  page: ProcessOverview | null;
  at: string | null;
  apply: (page: ProcessOverview, at: string) => void;
}

export const useFlowStore = create<FlowStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
