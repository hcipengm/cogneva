import { create } from 'zustand';
import type { WorkspaceMemberView, WorkspaceSummary } from '@/api/client';

export interface WorkspaceRow extends WorkspaceSummary {
  members: WorkspaceMemberView[];
}

/** 工作区与成员：网关同源派生投影帧 `state@cursor(workspaces)` 给出。 */
interface WorkspacesStore {
  rows: WorkspaceRow[] | null;
  at: string | null;
  apply: (rows: WorkspaceRow[], at: string) => void;
}

export const useWorkspacesStore = create<WorkspacesStore>((set) => ({
  rows: null,
  at: null,
  apply: (rows, at) => set({ rows, at }),
}));
