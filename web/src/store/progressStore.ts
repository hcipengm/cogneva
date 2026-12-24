import { create } from 'zustand';
import type { ProgressPage } from '@/api/client';

/** 三本账进度：网关同源派生投影帧 `state@cursor(progress)` 给出。 */
interface ProgressStore {
  page: ProgressPage | null;
  at: string | null;
  apply: (page: ProgressPage, at: string) => void;
}

export const useProgressStore = create<ProgressStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
