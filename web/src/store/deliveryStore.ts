import { create } from 'zustand';
import type {
  BuildGateReport,
  BuildRunsView,
  SourceLineReport,
  WorkloadsReport,
} from '@/api/client';

/** 构建与部署面读数：网关同源派生投影帧 `state@cursor(delivery)` 一次给出四份。 */
export interface DeliveryPage {
  workloads: WorkloadsReport;
  builds: BuildRunsView;
  gate: BuildGateReport;
  line: SourceLineReport;
}

interface DeliveryStore {
  page: DeliveryPage | null;
  at: string | null;
  apply: (page: DeliveryPage, at: string) => void;
}

export const useDeliveryStore = create<DeliveryStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
