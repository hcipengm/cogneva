import { create } from 'zustand';
import type {
  MemoryMetrics,
  MemoryStats,
  RawListing,
  RawLogEntry,
  SchemaEntry,
  SummaryEntry,
} from '@/api/client';

/** 存储面读数：网关同源派生投影帧 `state@cursor(storage_console)` 一次给出。 */
export interface StorageConsolePage {
  raw: RawListing;
  stats: MemoryStats;
  timeline: { secs: number; metrics: MemoryMetrics };
  logs: { count: number; entries: RawLogEntry[] };
  schema: { results: SchemaEntry[] };
  summary: { results: SummaryEntry[] };
}

interface StorageStore {
  page: StorageConsolePage | null;
  at: string | null;
  apply: (page: StorageConsolePage, at: string) => void;
}

export const useStorageStore = create<StorageStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
