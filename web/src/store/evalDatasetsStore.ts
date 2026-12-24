import { create } from 'zustand';
import type { EvalDatasetList } from '@/api/client';

/** 评测数据集列表：网关同源派生投影帧 `state@cursor(eval_datasets)` 给出。 */
interface EvalDatasetsStore {
  page: EvalDatasetList | null;
  at: string | null;
  apply: (page: EvalDatasetList, at: string) => void;
}

export const useEvalDatasetsStore = create<EvalDatasetsStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
