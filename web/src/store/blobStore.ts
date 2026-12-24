import { create } from 'zustand';

/** 一份按指针取回的正文/附件字节（blob op 回执）。 */
export interface BlobFrame {
  key: string;
  namespace: string;
  id: string;
  content_type: string;
  size: number;
  encoding: string;
  payload: string;
}

interface BlobEntry {
  data: BlobFrame | null;
  error: string | null;
  at: string | null;
}

/** 按 `artifact://<namespace>/<id>` 指针缓存的字节读面。 */
interface BlobStore {
  blobs: Record<string, BlobEntry>;
  /** 正在等回执的指针（op_error 不回带指针，按最近请求的那一条落错）。 */
  pending: string[];
  begin: (key: string) => void;
  apply: (frame: BlobFrame) => void;
  failPending: (code: string, message: string) => void;
}

export const useBlobStore = create<BlobStore>((set) => ({
  blobs: {},
  pending: [],
  begin: (key) =>
    set((state) => ({
      blobs: {
        ...state.blobs,
        [key]: state.blobs[key] ?? { data: null, error: null, at: null },
      },
      pending: state.pending.includes(key) ? state.pending : [...state.pending, key],
    })),
  apply: (frame) =>
    set((state) => ({
      blobs: {
        ...state.blobs,
        [frame.key]: { data: frame, error: null, at: new Date().toISOString() },
      },
      pending: state.pending.filter((key) => key !== frame.key),
    })),
  failPending: (code, message) =>
    set((state) => {
      if (state.pending.length === 0) return state;
      const blobs = { ...state.blobs };
      for (const key of state.pending) {
        blobs[key] = {
          data: null,
          error: `${code}：${message}`,
          at: new Date().toISOString(),
        };
      }
      return { blobs, pending: [] };
    }),
}));
