import { create } from 'zustand';
import type {
  ChangeFunnel,
  ChangesPage,
  EvolutionChangesPage,
  EvolutionMetrics,
  PromotionRecord,
  PromotionSwitchInfo,
  PromotionTrendReport,
} from '@/api/client';

/** 变更管理面读数：网关同源派生投影帧 `state@cursor(changes_console)` 一次给出。 */
export interface ChangesConsolePage {
  ledger: ChangesPage;
  funnel: ChangeFunnel;
  queue: EvolutionChangesPage;
  metrics: EvolutionMetrics;
  promo_switch: PromotionSwitchInfo;
  promotions: { promotions: PromotionRecord[] };
  trend: PromotionTrendReport;
}

interface ChangesConsoleStore {
  page: ChangesConsolePage | null;
  at: string | null;
  error: string | null;
  apply: (page: ChangesConsolePage, at: string) => void;
  setError: (message: string | null) => void;
}

export const useChangesConsoleStore = create<ChangesConsoleStore>((set) => ({
  page: null,
  at: null,
  error: null,
  apply: (page, at) => set({ page, at, error: null }),
  setError: (message) => set({ error: message }),
}));
