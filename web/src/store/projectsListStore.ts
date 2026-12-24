import { create } from 'zustand';
import type { ProjectsReading } from '@/api/client';

/** 项目清单：网关同源派生投影帧 `state@cursor(projects_list)` 按游标分页给出。 */
interface ProjectsListStore {
  pages: Record<string, { data: ProjectsReading | null; error: string | null; at: string }>;
  apply: (key: string, data: ProjectsReading | null, error: string | null, at: string) => void;
}

export const useProjectsListStore = create<ProjectsListStore>((set) => ({
  pages: {},
  apply: (key, data, error, at) =>
    set((state) => ({
      pages: { ...state.pages, [key]: { data, error, at } },
    })),
}));
