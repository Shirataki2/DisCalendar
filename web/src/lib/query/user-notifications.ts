import {
  type InfiniteData,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { api } from "@/lib/api";
import type {
  ReadNotificationsInput,
  UserNotificationPage,
} from "@/lib/api/types";
import { queryKeys } from "./keys";

/**
 * 開いたままの画面で未読数を取り直す間隔 (お知らせのバナー #502 と同じ)。
 * 画面が裏にある間は止まり (TanStack Query の既定)、戻ったときに取り直す
 */
const REFETCH_INTERVAL_MS = 5 * 60 * 1000;

/** 自分宛てのお知らせの未読数 (#526) */
export function useUnreadNotificationCount() {
  return useQuery({
    queryKey: queryKeys.userNotifications.unreadCount,
    queryFn: ({ signal }) => api.notifications.unreadCount(signal),
    // 画面に戻ったときに必ず取り直す
    staleTime: 0,
    refetchInterval: REFETCH_INTERVAL_MS,
    // 全利用者の開いている画面から呼ばれる。取れなくてもバッジが出ないだけなので、再試行で負荷をかけない
    retry: false,
  });
}

/** 自分宛てのお知らせの一覧。開いている間だけマウントされる側で使う */
export function useUserNotifications() {
  return useInfiniteQuery({
    queryKey: queryKeys.userNotifications.list,
    queryFn: ({ pageParam, signal }) =>
      api.notifications.list(pageParam, signal),
    initialPageParam: null as number | null,
    getNextPageParam: (page) =>
      page.has_more ? page.notifications.at(-1)?.id : undefined,
    staleTime: 0,
  });
}

/** お知らせを既読にする。失敗したら未読のまま残す (先回りして既読にはしない) */
export function useReadNotifications() {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (input: ReadNotificationsInput) =>
      api.notifications.read(input),
    onSuccess: async (_, input) => {
      const readAt = new Date().toISOString();
      client.setQueryData<InfiniteData<UserNotificationPage>>(
        queryKeys.userNotifications.list,
        (data) => data && markRead(data, input, readAt),
      );
      await client.invalidateQueries({
        queryKey: queryKeys.userNotifications.all,
      });
    },
  });
}

/** 取得済みの一覧のうち、既読にした分だけを書き換える */
export function markRead(
  data: InfiniteData<UserNotificationPage>,
  input: ReadNotificationsInput,
  readAt: string,
): InfiniteData<UserNotificationPage> {
  const isTarget = (id: number) =>
    "ids" in input ? input.ids.includes(id) : id <= input.up_to;
  return {
    ...data,
    pages: data.pages.map((page) => ({
      ...page,
      notifications: page.notifications.map((notification) =>
        notification.read_at === null && isTarget(notification.id)
          ? { ...notification, read_at: readAt }
          : notification,
      ),
    })),
  };
}
