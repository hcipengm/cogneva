import { create } from 'zustand';
import type { NotificationItem, NotificationPage } from '@/api/client';

/** 面板里保留的行数上限：比网关默认页大，又不至于随会话无限长。 */
// not-a-bound: 界面展示窗口的条数；不是可调界，删掉只会把列表拉长
export const NOTIFICATION_PANEL_LIMIT = 200;

let seenIds = new Set<string>();

/** 通知中心：列表投影存量 ＋ WebSocket 推来的增量。 */
interface NotificationsState {
  page: NotificationPage | null;
  at: string | null;
  loading: boolean;
  error: string | null;
  beginRefresh: () => void;
  applyPage: (page: NotificationPage | null, error: string | null, at: string) => void;
  receive: (notification: NotificationItem) => void;
  markOneRead: (id: string) => NotificationItem | undefined;
  markEveryRead: () => NotificationPage | null;
  restoreUnread: (before: NotificationItem | undefined) => void;
  restorePage: (page: NotificationPage | null) => void;
  setError: (message: string) => void;
}

export const useNotificationsStore = create<NotificationsState>((set, get) => ({
  page: null,
  at: null,
  loading: false,
  error: null,
  beginRefresh: () => set({ loading: true, error: null }),
  applyPage: (page, error, at) => {
    if (error) {
      set({ page: null, loading: false, error });
      return;
    }
    seenIds = new Set((page?.items ?? []).map((n) => n.id));
    set({ page, loading: false, error: null, at });
  },
  receive: (notification) => {
    if (seenIds.has(notification.id)) return;
    seenIds.add(notification.id);
    set((state) => {
      const prev = state.page;
      if (!prev) {
        return {
          page: {
            items: [notification],
            unread_count: notification.is_read ? 0 : 1,
            next_cursor: null,
            has_more: false,
          },
        };
      }
      return {
        page: {
          ...prev,
          items: [notification, ...prev.items].slice(0, NOTIFICATION_PANEL_LIMIT),
          unread_count: prev.unread_count + (notification.is_read ? 0 : 1),
        },
      };
    });
  },
  markOneRead: (id) => {
    const page = get().page;
    const before = page?.items.find((n) => n.id === id);
    if (!page) return before;
    let decremented = false;
    const items = page.items.map((n) => {
      if (n.id !== id || n.is_read) return n;
      decremented = true;
      return { ...n, is_read: true, read_at: new Date().toISOString() };
    });
    set({
      page: {
        ...page,
        items,
        unread_count: Math.max(0, page.unread_count - (decremented ? 1 : 0)),
      },
    });
    return before;
  },
  markEveryRead: () => {
    const page = get().page;
    if (!page) return page;
    const now = new Date().toISOString();
    set({
      page: {
        ...page,
        items: page.items.map((n) =>
          n.is_read ? n : { ...n, is_read: true, read_at: now }
        ),
        unread_count: 0,
      },
    });
    return page;
  },
  restoreUnread: (before) => {
    if (!before || before.is_read) return;
    const page = get().page;
    if (!page) return;
    set({
      page: {
        ...page,
        items: page.items.map((n) =>
          n.id === before.id && n.is_read ? { ...n, is_read: false, read_at: null } : n
        ),
        unread_count: page.unread_count + 1,
      },
    });
  },
  restorePage: (page) => set({ page }),
  setError: (message) => set({ error: message }),
}));
