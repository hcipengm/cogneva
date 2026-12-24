import { create } from 'zustand';
import type { SecurityKey } from '@/api/client';

/** 签名密钥清单：网关同源派生投影帧 `state@cursor(keys)` 给出。 */
interface KeysStore {
  keys: SecurityKey[] | null;
  at: string | null;
  apply: (keys: SecurityKey[], at: string) => void;
}

export const useKeysStore = create<KeysStore>((set) => ({
  keys: null,
  at: null,
  apply: (keys, at) => set({ keys, at }),
}));
