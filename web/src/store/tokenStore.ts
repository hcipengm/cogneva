import { create } from 'zustand';
import type { TokenAccount, TokenOutcomes, TokenUsage, UsageWindows } from '@/api/client';

/** 花销面读数：网关同源派生投影帧 `state@cursor(token_console)` 一次给出。 */
export interface TokenConsolePage {
  windows: UsageWindows;
  usage: TokenUsage;
  outcomes: TokenOutcomes;
  account: TokenAccount;
}

interface TokenStore {
  page: TokenConsolePage | null;
  at: string | null;
  error: string | null;
  apply: (page: TokenConsolePage, at: string) => void;
  setError: (message: string | null) => void;
}

export const useTokenStore = create<TokenStore>((set) => ({
  page: null,
  at: null,
  error: null,
  apply: (page, at) => set({ page, at, error: null }),
  setError: (message) => set({ error: message }),
}));
