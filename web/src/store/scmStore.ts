import { create } from 'zustand';
import type { ScmLog, ScmStatus } from '@/api/client';

/** 工作区仓库状态与提交历史：网关同源派生投影帧 `state@cursor(scm_*)` 给出。 */
interface ScmStore {
  status: ScmStatus | null;
  log: ScmLog | null;
  at: string | null;
  applyStatus: (page: ScmStatus, at: string) => void;
  applyLog: (page: ScmLog, at: string) => void;
}

export const useScmStore = create<ScmStore>((set) => ({
  status: null,
  log: null,
  at: null,
  applyStatus: (status, at) => set({ status, at }),
  applyLog: (log, at) => set({ log, at }),
}));
