import { create } from 'zustand';
import type { CollaborationGraph, TaskCollaboration } from '@/api/client';

/** 交接图与任务交接：网关同源派生投影帧 `state@cursor` 一次给出。 */
interface CollaborationStore {
  graph: CollaborationGraph | null;
  graphAt: string | null;
  links: Record<string, { data: TaskCollaboration; at: string }>;
  applyGraph: (graph: CollaborationGraph, at: string) => void;
  applyLinks: (links: TaskCollaboration, at: string) => void;
}

export const useCollaborationStore = create<CollaborationStore>((set) => ({
  graph: null,
  graphAt: null,
  links: {},
  applyGraph: (graph, at) => set({ graph, graphAt: at }),
  applyLinks: (links, at) =>
    set((state) => ({
      links: { ...state.links, [links.task_id]: { data: links, at } },
    })),
}));
