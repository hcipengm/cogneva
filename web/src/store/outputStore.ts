import { create } from 'zustand';
import type { OutputInventory } from '@/api/client';

/** 产出读数：网关同源派生投影帧 `state@cursor(output)` 给出。 */
interface OutputStore {
  page: OutputInventory | null;
  at: string | null;
  apply: (page: OutputInventory, at: string) => void;
}

export const useOutputStore = create<OutputStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
