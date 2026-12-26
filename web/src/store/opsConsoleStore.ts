import { create } from 'zustand';
import type {
  BackendHealthMatrix,
  ClusterComponentsPage,
  ClusterOverview,
  ClusterTopology,
  ResourceReport,
  SupervisorQueueStats,
  SupervisorStatus,
} from '@/api/client';

export interface ConsoleSection<T> {
  data: T | null;
  error: string | null;
}

export interface ClusterConsolePage {
  overview: ConsoleSection<ClusterOverview>;
  supervisor_status: ConsoleSection<SupervisorStatus>;
  supervisor_gate: ConsoleSection<{ paused: boolean; timestamp: string }>;
  supervisor_queue: ConsoleSection<SupervisorQueueStats>;
  components: ConsoleSection<ClusterComponentsPage>;
  topology: ConsoleSection<ClusterTopology>;
  quota: ConsoleSection<ResourceReport>;
}

interface ClusterConsoleStore {
  page: ClusterConsolePage | null;
  at: string | null;
  error: string | null;
  apply: (page: ClusterConsolePage, at: string) => void;
  setError: (message: string | null) => void;
}

export const useClusterConsoleStore = create<ClusterConsoleStore>((set) => ({
  page: null,
  at: null,
  error: null,
  apply: (page, at) => set({ page, at, error: null }),
  setError: (message) => set({ error: message }),
}));

interface EventHistoryStore {
  events: Record<string, unknown>[] | null;
  error: string | null;
  at: string | null;
  apply: (events: Record<string, unknown>[] | null, error: string | null, at: string) => void;
}

export const useEventHistoryStore = create<EventHistoryStore>((set) => ({
  events: null,
  error: null,
  at: null,
  apply: (events, error, at) => set({ events, error, at }),
}));

interface BackendHealthStore {
  health: BackendHealthMatrix | null;
  error: string | null;
  at: string | null;
  apply: (health: BackendHealthMatrix | null, error: string | null, at: string) => void;
}

export const useBackendHealthStore = create<BackendHealthStore>((set) => ({
  health: null,
  error: null,
  at: null,
  apply: (health, error, at) => set({ health, error, at }),
}));
