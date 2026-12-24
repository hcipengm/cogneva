import { create } from 'zustand';
import type { ProjectAuditReading } from '@/api/client';

/** 项目改动时间线：网关同源派生投影帧 `state@cursor(project_audit)` 给出。 */
interface ProjectAuditStore {
  pages: Record<
    string,
    { data: ProjectAuditReading | null; error: string | null; at: string }
  >;
  apply: (
    projectId: string,
    data: ProjectAuditReading | null,
    error: string | null,
    at: string
  ) => void;
}

export const useProjectAuditStore = create<ProjectAuditStore>((set) => ({
  pages: {},
  apply: (projectId, data, error, at) =>
    set((state) => ({
      pages: { ...state.pages, [projectId]: { data, error, at } },
    })),
}));
