import { create } from 'zustand';
import type { GovernanceDriftPage, GovernanceFacesPage, PrinciplesPage } from '@/api/client';

/** 治理面三份读数：网关同源派生投影帧 `state@cursor(governance_*)` 给出。 */
interface GovernanceStore {
  faces: GovernanceFacesPage | null;
  drift: GovernanceDriftPage | null;
  principles: PrinciplesPage | null;
  at: string | null;
  applyFaces: (page: GovernanceFacesPage, at: string) => void;
  applyDrift: (page: GovernanceDriftPage, at: string) => void;
  applyPrinciples: (page: PrinciplesPage, at: string) => void;
}

export const useGovernanceStore = create<GovernanceStore>((set) => ({
  faces: null,
  drift: null,
  principles: null,
  at: null,
  applyFaces: (faces, at) => set({ faces, at }),
  applyDrift: (drift, at) => set({ drift, at }),
  applyPrinciples: (principles, at) => set({ principles, at }),
}));
