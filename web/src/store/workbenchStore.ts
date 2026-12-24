import { create } from 'zustand';
import type { WorkbenchPage } from '@/api/client';

/** 工作台四格与状态灯：由网关派生投影帧 `state@cursor(workbench)` 给出。 */
interface WorkbenchStore {
  page: WorkbenchPage | null;
  at: string | null;
  apply: (page: WorkbenchPage, at: string) => void;
}

export const useWorkbenchStore = create<WorkbenchStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
