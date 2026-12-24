import { create } from 'zustand';
import type { AgentConversationLine } from '@/api/client';

/** 一个员工的消息会话：网关同源派生投影帧 `state@cursor(agent_conversation)` 给出。 */
interface AgentConversationStore {
  pages: Record<
    string,
    { data: AgentConversationLine[] | null; error: string | null; at: string }
  >;
  apply: (
    agentId: string,
    messages: AgentConversationLine[] | null,
    error: string | null,
    at: string
  ) => void;
}

export const useAgentConversationStore = create<AgentConversationStore>((set) => ({
  pages: {},
  apply: (agentId, messages, error, at) =>
    set((state) => ({
      pages: { ...state.pages, [agentId]: { data: messages, error, at } },
    })),
}));
