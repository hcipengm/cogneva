import { useCallback, useEffect } from 'react';
import type { RefObject } from 'react';
import type { StreamClient } from '@/hooks/useEventStream';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import {
  NOTIFICATION_PANEL_LIMIT,
  useNotificationsStore,
} from '@/store/notificationsStore';
import {
  markAllNotificationsRead,
  markNotificationRead,
} from '@/api/client';

/**
 * 通知中心的状态：列表投影 `notifications` 给的存量 ＋ WebSocket 推来的增量。
 *
 * 两条路必须合成一个列表：列表投影保证「刷新后还在」，推送保证「不用刷新就亮」。
 * 推送与列表会撞同一条（推送到达时投影恰好也带上了它），所以合并按 id 去重——
 * 重复行比丢行好查，但没理由留着。
 *
 * `error` 与「没有通知」分开：读失败时列表清空会显示成「一切都好」，
 * 而这一面恰恰是通知没送到时才有人打开的那一面。
 */
export function useNotifications(
  enabled: boolean,
  clientRef?: RefObject<StreamClient | null>
) {
  const page = useNotificationsStore((s) => s.page);
  const at = useNotificationsStore((s) => s.at);
  const loading = useNotificationsStore((s) => s.loading);
  const error = useNotificationsStore((s) => s.error);

  const refresh = useCallback(() => {
    const client = clientRef?.current;
    if (!client) {
      useNotificationsStore
        .getState()
        .applyPage(null, '读不到通知（尚未连接）', new Date().toISOString());
      return;
    }
    useNotificationsStore.getState().beginRefresh();
    client.requestProjection('notifications', undefined, undefined, {
      limit: NOTIFICATION_PANEL_LIMIT,
    });
  }, [clientRef]);

  useEffect(() => {
    if (!enabled) return;
    refresh();
  }, [enabled, refresh]);

  // 别处把一条通知标成已读、或写进来一条，都落在 notifications 前缀下。
  // 推送那条路只补「新来的这一条」，读没读只有重读列表才追得上——而「谁读了」
  // 是别的人、别的标签页写下的，推送里没有。
  useKindTickedRefresh([resourceKey('notifications')], refresh);

  const receive = useCallback((notification: Parameters<
    ReturnType<typeof useNotificationsStore.getState>['receive']
  >[0]) => {
    useNotificationsStore.getState().receive(notification);
  }, []);

  const markRead = useCallback(async (id: string) => {
    const before = useNotificationsStore.getState().markOneRead(id);
    try {
      await markNotificationRead(id);
    } catch (e) {
      // 失败就把这一行放回未读，让下一次读投影把真值取回来。
      useNotificationsStore.getState().restoreUnread(before);
      useNotificationsStore
        .getState()
        .setError((e as { message?: string })?.message?.trim() || '标记已读失败');
    }
  }, []);

  const markAllRead = useCallback(async () => {
    const before = useNotificationsStore.getState().markEveryRead();
    try {
      await markAllNotificationsRead();
    } catch (e) {
      useNotificationsStore.getState().restorePage(before);
      useNotificationsStore
        .getState()
        .setError((e as { message?: string })?.message?.trim() || '全部已读失败');
    }
  }, []);

  return {
    items: page?.items ?? [],
    unreadCount: page?.unread_count ?? 0,
    hasMore: page?.has_more ?? false,
    loading,
    error,
    refresh,
    receive,
    markRead,
    markAllRead,
    /** 这一份读数是谁给的：读的是同源派生投影。 */
    what: '通知',
    /** 列表这一份最近一次读成功的时刻；推送进来的增量不移动它。 */
    at,
  };
}
