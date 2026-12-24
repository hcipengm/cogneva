import { create } from 'zustand';
import type { EvalReportDetail, EvalReportList } from '@/api/client';

/** 评测报告列表：网关同源派生投影帧 `state@cursor(eval_reports)` 给出。 */
interface EvalReportsStore {
  page: EvalReportList | null;
  at: string | null;
  details: Record<string, { data: EvalReportDetail | null; error: string | null; at: string }>;
  apply: (page: EvalReportList, at: string) => void;
  applyDetail: (
    id: string,
    data: EvalReportDetail | null,
    error: string | null,
    at: string
  ) => void;
}

export const useEvalReportsStore = create<EvalReportsStore>((set) => ({
  page: null,
  at: null,
  details: {},
  apply: (page, at) => set({ page, at }),
  applyDetail: (id, data, error, at) =>
    set((state) => ({
      details: { ...state.details, [id]: { data, error, at } },
    })),
}));
