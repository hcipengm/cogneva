import { create } from 'zustand';
import type { TokenSpend } from '@/api/client';

/** 逐笔花销台账：网关同源派生投影帧 `state@cursor(token_spend)` 给出。 */
interface TokenSpendStore {
  page: TokenSpend | null;
  at: string | null;
  apply: (page: TokenSpend, at: string) => void;
}

export const useTokenSpendStore = create<TokenSpendStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
