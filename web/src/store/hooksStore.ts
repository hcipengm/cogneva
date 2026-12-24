import { create } from 'zustand';
import type { HookDefView, HooksHealth } from '@/api/client';

/** 钩子清单与引擎健康：网关同源派生投影帧 `state@cursor(hooks|hooks_health)` 给出。 */
interface HooksStore {
  hooks: HookDefView[] | null;
  health: HooksHealth | null;
  applyHooks: (hooks: HookDefView[]) => void;
  applyHealth: (health: HooksHealth) => void;
}

export const useHooksStore = create<HooksStore>((set) => ({
  hooks: null,
  health: null,
  applyHooks: (hooks) => set({ hooks }),
  applyHealth: (health) => set({ health }),
}));
