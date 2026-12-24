import { create } from 'zustand';
import type { CapabilityInventory } from '@/api/client';

/** 能力清单：网关同源派生投影帧 `state@cursor(capabilities)` 给出。 */
interface CapabilitiesStore {
  page: CapabilityInventory | null;
  at: string | null;
  apply: (page: CapabilityInventory, at: string) => void;
}

export const useCapabilitiesStore = create<CapabilitiesStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
