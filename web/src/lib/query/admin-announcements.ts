import {
  type QueryClient,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { api } from "@/lib/api";
import type { AdminAnnouncement, AnnouncementInput } from "@/lib/api/types";
import { queryKeys } from "./keys";

// 管理コンソールの利用者向けのお知らせ (#502)。書き込みは api 側で監査ログに残る。
// mutation の結果で一覧のキャッシュを直接書き換え、バナー (`queryKeys.announcements`) は取り直させる。
// ただし公開用の api はブラウザに 60 秒キャッシュさせるので、管理者自身のバナーも最大その分だけ遅れて変わる

/** 一覧と同じ並び (表示開始の新しい順、同じなら ID の新しい順) */
function sortAnnouncements(items: AdminAnnouncement[]): AdminAnnouncement[] {
  return [...items].sort(
    (a, b) => Date.parse(b.starts_at) - Date.parse(a.starts_at) || b.id - a.id,
  );
}

function upsert(queryClient: QueryClient, saved: AdminAnnouncement) {
  queryClient.setQueryData<AdminAnnouncement[]>(
    queryKeys.admin.announcements,
    (items) =>
      items &&
      sortAnnouncements([
        ...items.filter((item) => item.id !== saved.id),
        saved,
      ]),
  );
  return queryClient.invalidateQueries({ queryKey: queryKeys.announcements });
}

export function useAdminAnnouncements() {
  return useQuery({
    queryKey: queryKeys.admin.announcements,
    queryFn: () => api.admin.announcements.list(),
  });
}

export function useCreateAnnouncement() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: AnnouncementInput) =>
      api.admin.announcements.create(input),
    onSuccess: (saved) => upsert(queryClient, saved),
  });
}

export function useUpdateAnnouncement() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ id, input }: { id: number; input: AnnouncementInput }) =>
      api.admin.announcements.update(id, input),
    onSuccess: (saved) => upsert(queryClient, saved),
  });
}

export function useEndAnnouncement() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: number) => api.admin.announcements.end(id),
    onSuccess: (saved) => upsert(queryClient, saved),
  });
}

export function useDeleteAnnouncement() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: number) => api.admin.announcements.remove(id),
    onSuccess: (_result, id) => {
      queryClient.setQueryData<AdminAnnouncement[]>(
        queryKeys.admin.announcements,
        (items) => items?.filter((item) => item.id !== id),
      );
      return queryClient.invalidateQueries({
        queryKey: queryKeys.announcements,
      });
    },
  });
}
