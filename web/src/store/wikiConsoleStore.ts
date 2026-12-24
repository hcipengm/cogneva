import { create } from 'zustand';
import type { WikiDocument } from '@/api/client';

export interface WikiSection<T> {
  data: T | null;
  error: string | null;
}

export interface WikiConsolePage {
  documents: WikiSection<{ documents: WikiDocument[] }>;
  info: WikiSection<{ provider: string; healthy: boolean }>;
}

interface WikiConsoleStore {
  page: WikiConsolePage | null;
  at: string | null;
  docs: Record<string, { data: WikiDocument | null; error: string | null; at: string }>;
  applyConsole: (page: WikiConsolePage, at: string) => void;
  applyDocument: (
    path: string,
    data: WikiDocument | null,
    error: string | null,
    at: string
  ) => void;
}

export const useWikiConsoleStore = create<WikiConsoleStore>((set) => ({
  page: null,
  at: null,
  docs: {},
  applyConsole: (page, at) => set({ page, at }),
  applyDocument: (path, data, error, at) =>
    set((state) => ({
      docs: { ...state.docs, [path]: { data, error, at } },
    })),
}));
