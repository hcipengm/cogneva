import { create } from 'zustand';
import type { AgentRosterPage } from '@/api/client';

/** 在岗名单：网关同源派生投影帧 `state@cursor(agents)` 给出。 */
interface AgentsStore {
  page: AgentRosterPage | null;
  at: string | null;
  error: string | null;
  apply: (page: AgentRosterPage, at: string) => void;
  setError: (message: string | null) => void;
}

export const useAgentsStore = create<AgentsStore>((set) => ({
  page: null,
  at: null,
  error: null,
  apply: (page, at) =>
    set({ page: { ...page, agents: page.agents ?? [] }, at, error: null }),
  setError: (message) => set({ error: message }),
}));
