import { create } from 'zustand';
import type { StoredActionPlanView } from '@/api/client';

/** 动作计划清单：网关同源派生投影帧 `state@cursor(action_plans)` 给出。 */
interface ActionPlansStore {
  plans: StoredActionPlanView[] | null;
  at: string | null;
  details: Record<string, { data: StoredActionPlanView | null; error: string | null; at: string }>;
  apply: (plans: StoredActionPlanView[], at: string) => void;
  applyDetail: (
    id: string,
    data: StoredActionPlanView | null,
    error: string | null,
    at: string
  ) => void;
}

export const useActionPlansStore = create<ActionPlansStore>((set) => ({
  plans: null,
  at: null,
  details: {},
  apply: (plans, at) => set({ plans, at }),
  applyDetail: (id, data, error, at) =>
    set((state) => ({
      details: { ...state.details, [id]: { data, error, at } },
    })),
}));
