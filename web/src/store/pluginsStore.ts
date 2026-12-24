import { create } from 'zustand';
import type { PluginSummary } from '@/api/client';

/** 插件清单：网关同源派生投影帧 `state@cursor(plugins)` 给出。 */
interface PluginsStore {
  plugins: PluginSummary[] | null;
  at: string | null;
  apply: (plugins: PluginSummary[], at: string) => void;
}

export const usePluginsStore = create<PluginsStore>((set) => ({
  plugins: null,
  at: null,
  apply: (plugins, at) => set({ plugins, at }),
}));
