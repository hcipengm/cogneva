import { create } from 'zustand';
import type {
  ProjectBoardReading,
  ProjectEvmReading,
  ProjectGanttReading,
} from '@/api/client';

/** 项目看板/甘特/挣值：网关同源派生投影帧 `state@cursor(project_console)` 一次给出。 */
export interface ProjectConsolePage {
  project_id: string;
  board: ProjectBoardReading;
  gantt: ProjectGanttReading;
  evm: ProjectEvmReading;
}

interface ProjectConsoleStore {
  pages: Record<string, { page: ProjectConsolePage; at: string }>;
  apply: (page: ProjectConsolePage, at: string) => void;
}

export const useProjectConsoleStore = create<ProjectConsoleStore>((set) => ({
  pages: {},
  apply: (page, at) =>
    set((state) => ({
      pages: { ...state.pages, [page.project_id]: { page, at } },
    })),
}));
