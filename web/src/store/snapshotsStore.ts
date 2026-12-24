import { create } from 'zustand';

export interface SnapshotRow {
  snapshot_id: string;
  task_id: string;
  event_offset: number;
  timestamp: string;
}

/** 快照列表：网关同源派生投影帧 `state@cursor(snapshots)` 给出。 */
interface SnapshotsStore {
  rows: SnapshotRow[] | null;
  at: string | null;
  apply: (rows: SnapshotRow[], at: string) => void;
}

export const useSnapshotsStore = create<SnapshotsStore>((set) => ({
  rows: null,
  at: null,
  apply: (rows, at) => set({ rows, at }),
}));
