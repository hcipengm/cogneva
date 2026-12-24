import { create } from 'zustand';
import type { TokenAccount, TokenOutcomes, TokenUsage, UsageSeries } from '@/api/client';

/** 花销面读数：网关同源派生投影帧 `state@cursor(token_console)` 一次给出。 */
export interface TokenConsolePage {
  series: UsageSeries;
  usage: TokenUsage;
  cumulative: TokenUsage;
  outcomes: TokenOutcomes;
  account: TokenAccount;
}

interface TokenStore {
  page: TokenConsolePage | null;
  at: string | null;
  apply: (page: TokenConsolePage, at: string) => void;
}

export const useTokenStore = create<TokenStore>((set) => ({
  page: null,
  at: null,
  apply: (page, at) => set({ page, at }),
}));
