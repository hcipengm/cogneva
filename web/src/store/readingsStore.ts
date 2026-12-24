import { create } from 'zustand';
import type { ObservabilityReading } from '@/api/client';

/** 外部读数（经网关固定 op `readings` 取得，带出处与时刻；不是事实流）。 */
interface ReadingsStore {
  source: string | null;
  at: string | null;
  readings: ObservabilityReading[] | null;
  error: string | null;
  apply: (source: string, at: string, readings: ObservabilityReading[]) => void;
  setError: (message: string) => void;
}

export const useReadingsStore = create<ReadingsStore>((set) => ({
  source: null,
  at: null,
  readings: null,
  error: null,
  apply: (source, at, readings) => set({ source, at, readings, error: null }),
  setError: (message) => set({ error: message }),
}));
