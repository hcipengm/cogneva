import { create } from 'zustand';
import type { ActiveAlerts } from '@/api/client';

/** 活跃告警：网关同源派生投影帧 `state@cursor(active_alerts)` 给出。 */
interface AlertsStore {
  page: ActiveAlerts | null;
  at: string | null;
  apply: (page: ActiveAlerts, at: string) => void;
}

export const useAlertsStore = create<AlertsStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
