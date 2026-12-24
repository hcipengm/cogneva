import { create } from 'zustand';
import type { ChangeTimeline } from '@/api/client';

export function changeTimelineKey(kind: string, scope: string, literal: string): string {
  return `${kind}\u0000${scope}\u0000${literal}`;
}

/** 单条变更的来路：网关同源派生投影帧 `state@cursor(change_timeline)` 给出。 */
interface ChangeTimelineStore {
  pages: Record<string, { page: ChangeTimeline; at: string }>;
  apply: (page: ChangeTimeline, at: string) => void;
}

export const useChangeTimelineStore = create<ChangeTimelineStore>((set) => ({
  pages: {},
  apply: (page, at) =>
    set((state) => ({
      pages: {
        ...state.pages,
        [changeTimelineKey(page.kind, page.scope, page.literal)]: { page, at },
      },
    })),
}));
