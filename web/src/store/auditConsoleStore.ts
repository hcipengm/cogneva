import { create } from 'zustand';
import type { AuditEvent, AuditStreamPage } from '@/api/client';

interface Section<T> {
  data: T | null;
  error: string | null;
  at: string;
}

interface AuditConsoleStore {
  events: Section<AuditEvent[]> | null;
  stream: Section<AuditStreamPage> | null;
  applyEvents: (data: AuditEvent[] | null, error: string | null, at: string) => void;
  applyStream: (data: AuditStreamPage | null, error: string | null, at: string) => void;
}

export const useAuditConsoleStore = create<AuditConsoleStore>((set) => ({
  events: null,
  stream: null,
  applyEvents: (data, error, at) => set({ events: { data, error, at } }),
  applyStream: (data, error, at) => set({ stream: { data, error, at } }),
}));
