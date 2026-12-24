import { create } from 'zustand';
import type { TraceMeta } from '@/api/client';

/** 执行轨迹列表：网关同源派生投影帧 `state@cursor(traces)` 给出。 */
interface TracesStore {
  rows: TraceMeta[] | null;
  at: string | null;
  apply: (rows: TraceMeta[], at: string) => void;
}

export const useTracesStore = create<TracesStore>((set) => ({
  rows: null,
  at: null,
  apply: (rows, at) => set({ rows, at }),
}));
