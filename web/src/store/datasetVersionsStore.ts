import { create } from 'zustand';
import type { DatasetVersionView } from '@/api/client';

interface DatasetVersionsPage {
  name: string;
  count: number;
  versions: DatasetVersionView[];
}

interface DatasetVersionsStore {
  pages: Record<
    string,
    { data: DatasetVersionsPage | null; error: string | null; at: string | null }
  >;
  begin: (name: string) => void;
  apply: (
    name: string,
    data: DatasetVersionsPage | null,
    error: string | null,
    at: string
  ) => void;
}

export const useDatasetVersionsStore = create<DatasetVersionsStore>((set) => ({
  pages: {},
  begin: (name) =>
    set((state) => ({
      pages: {
        ...state.pages,
        [name]: state.pages[name] ?? { data: null, error: null, at: null },
      },
    })),
  apply: (name, data, error, at) =>
    set((state) => ({
      pages: { ...state.pages, [name]: { data, error, at } },
    })),
}));
