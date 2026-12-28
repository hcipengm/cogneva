import { create } from 'zustand';
import type { PrinciplesPage } from '@/api/client';

/** 治理面读数：网关同源派生投影帧 `state@cursor(governance_principles)` 给出。 */
interface GovernanceStore {
  principles: PrinciplesPage | null;
  at: string | null;
  applyPrinciples: (page: PrinciplesPage, at: string) => void;
}

export const useGovernanceStore = create<GovernanceStore>((set) => ({
  principles: null,
  at: null,
  applyPrinciples: (principles, at) => set({ principles, at }),
}));
