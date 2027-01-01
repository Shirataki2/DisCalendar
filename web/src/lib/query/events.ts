import {
  keepPreviousData,
  type QueryKey,
  skipToken,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { ApiError, api } from "@/lib/api";
import type { EventsClient } from "@/lib/api/endpoints";
import type {
  ApiEvent,
  ApiEventInput,
  ChangeScope,
  EventSearchScope,
  ImportEventInput,
  MyPermissions,
} from "@/lib/api/types";
import { recordEventCreated } from "@/lib/donation-notice";
import { revalidateAdminPagesQuietly } from "./admin-cache";
import {
  applyOptimisticEvent,
  rollbackOptimisticEvent,
} from "./event-rollback";
import { type EventsQueryKeys, queryKeys } from "./keys";

export interface EventRange {
  /** JST 文字列 (含む) */
  start: string;
  /** JST 文字列 (含まない) */
  end: string;
}

/**
 * 予定の取得元。通常画面はユーザーのギルドの `/events/{guild_id}`、管理コンソールは
 * `/admin/guilds/{guild_id}/events` を使い、
 * キャッシュも別のキーに持つ (同じギルドを両方で開いても混ざらない)
 */
export interface EventsSource {
  client: EventsClient;
  keys: EventsQueryKeys;
  /**
   * 予定の件数が変わった (作成・削除した) 後に追加で行うこと。
   * TanStack Query の外にあるキャッシュ (RSC が描画する画面の Router Cache など) を捨てるのに使う。
   * 書き込み本体は成功済みなので、ここでの失敗は mutation の結果に影響させない (返り値なし)
   */
  afterCountChanged?: () => void;
  /** 削除した予定がゴミ箱 (#159) に残るか。練習用の取得元では残らないので、削除の確認で戻し方を案内しない */
  keepsTrash?: boolean;
}

// どちらの画面で予定を作成・削除しても、管理コンソールのギルド一覧 (RSC) の予定数を古いままにしない
// (管理者でない利用者からも呼ばれるが、Router Cache を捨てるだけなので害はない)
export const dashboardEventsSource: EventsSource = {
  client: api.events,
  keys: queryKeys.events,
  afterCountChanged: revalidateAdminPagesQuietly,
  keepsTrash: true,
};

export const adminEventsSource: EventsSource = {
  client: api.admin.events,
  keys: queryKeys.admin.events,
  afterCountChanged: revalidateAdminPagesQuietly,
  keepsTrash: true,
};

/** 表示範囲に重なる予定。範囲が決まるまで (FullCalendar の datesSet 前) は取得しない */
export function useEventsQuery(
  guildId: string,
  range: EventRange | null,
  { client, keys }: EventsSource = dashboardEventsSource,
) {
  return useQuery({
    queryKey: range
      ? keys.range(guildId, range.start, range.end)
      : keys.all(guildId),
    queryFn: range
      ? ({ signal }) => client.list(guildId, range.start, range.end, signal)
      : skipToken,
    // 月を移動したときに前の月の予定を出したまま次を読み込む (カレンダーが空にならない)
    placeholderData: keepPreviousData,
  });
}

/**
 * 横断カレンダー (#98) の予定。参加している複数ギルドの予定を 1 回の問い合わせでまとめて取る。
 * guildIds はページ内で固定 (呼び出し側が useMemo で参照を保つ)。専用の mutation は持たず、
 * 横断カレンダーからの作成 (#490) も保存先のギルドの `useCreateEvent` を使う。
 * どの画面での変更も `keys.onChanged` 経由でこのキャッシュを無効化する
 */
export function useJoinedEventsQuery(
  guildIds: readonly string[],
  range: EventRange | null,
) {
  return useQuery({
    queryKey: range
      ? queryKeys.joinedEvents.range(guildIds, range.start, range.end)
      : queryKeys.joinedEvents.all,
    queryFn: range
      ? ({ signal }) =>
          api.joinedEvents.list(guildIds, range.start, range.end, signal)
      : skipToken,
    placeholderData: keepPreviousData,
  });
}

/**
 * 予定を ID で引き直す (#542)。表示中の期間に見当たらない予定の、今の日時を調べるのに使う。
 * 削除済みなど、もう無ければ null。通信エラーなどは「無い」と区別できるようにそのまま投げる
 */
export async function findEvent(
  guildId: string,
  eventId: number,
): Promise<ApiEvent | null> {
  try {
    return await api.event(guildId, eventId);
  } catch (error) {
    if (error instanceof ApiError && error.kind === "not_found") return null;
    throw error;
  }
}

/**
 * 削除した予定 (ゴミ箱、#159)。サーバー設定を開いている間だけ取得する (管理権限が要る)。
 * 1 ページずつ読み、続きは `fetchNextPage` で足す
 */
export function useTrashQuery(guildId: string, enabled: boolean) {
  return useInfiniteQuery({
    queryKey: queryKeys.trash.list(guildId),
    queryFn: ({ pageParam, signal }) =>
      api.trash.list(guildId, pageParam, signal),
    initialPageParam: null as string | null,
    getNextPageParam: (page) => page.next_cursor,
    enabled,
    // 他の人が消した予定も拾えるよう、開くたびに取り直す
    staleTime: 0,
  });
}

/**
 * ゴミ箱の予定を元に戻す (#159)。カレンダーの一覧・横断カレンダー・ゴミ箱の一覧を取り直す
 * (`invalidateEvents`)。共有リンクは同じ URL で復活するので、発行状況のキャッシュも捨てる
 */
export function useRestoreEvent(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (eventId: number) => api.trash.restore(guildId, eventId),
    onSettled: (_data, _error, eventId) =>
      Promise.all([
        invalidateEvents(queryClient, dashboardEventsSource, guildId, true),
        queryClient.invalidateQueries({
          queryKey: ["event-share", guildId, eventId],
        }),
      ]),
  });
}

/** ゴミ箱の予定を完全に削除する (#159)。添付ファイルも消えるので使用量も取り直す (`invalidateEvents`) */
export function usePurgeEvent(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (eventId: number) => api.trash.purge(guildId, eventId),
    onSettled: () =>
      invalidateEvents(queryClient, dashboardEventsSource, guildId, true),
  });
}

/** 予定の変更履歴 (#165)。履歴ダイアログを開いている間だけ取得する */
export function useEventHistoryQuery(
  guildId: string,
  eventId: number,
  enabled: boolean,
) {
  return useQuery({
    queryKey: queryKeys.eventHistory.event(guildId, eventId),
    queryFn: ({ signal }) => api.eventHistory(guildId, eventId, signal),
    enabled,
    // 他の人の変更も拾えるよう、開くたびに取り直す
    staleTime: 0,
  });
}

/** サーバー内の全期間の予定のキーワード検索 (#488)。keyword は前後の空白を除いた 1 文字以上 */
export function useEventSearchQuery(
  guildId: string,
  keyword: string,
  scope: EventSearchScope,
) {
  return useQuery({
    queryKey: queryKeys.eventSearch.query(guildId, scope, keyword),
    queryFn: ({ signal }) => api.searchEvents(guildId, keyword, scope, signal),
    // 入力の続きを打っている間、候補が消えてちらつかないようにする
    placeholderData: keepPreviousData,
    // 開き直したときに、変更・削除する前の候補を一瞬でも出さない
    staleTime: 0,
    gcTime: 0,
  });
}

/**
 * 予定一覧と、同じ予定を見ている他のキャッシュ (`keys.onChanged`: もう一方の一覧、
 * `keys.onCountChanged`: 件数に依存するもの) をまとめて無効化する。
 * 管理コンソールの定型操作 (全予定削除、lib/query/admin-sql.ts) からも使う
 */
export function invalidateEvents(
  queryClient: ReturnType<typeof useQueryClient>,
  { keys, afterCountChanged }: EventsSource,
  guildId: string,
  countChanged: boolean,
) {
  const targets = [
    keys.all(guildId),
    ...(keys.onChanged?.(guildId) ?? []),
    // 変更履歴 (#165) は変更のたびに 1 行増える。開いていない予定の分もまとめて捨てる
    queryKeys.eventHistory.all(guildId),
    // 保存が終わる前に検索 (#488) を開いたとき、変更前の候補を残さない
    queryKeys.eventSearch.all(guildId),
  ];
  // 削除・復元・完全削除でゴミ箱 (#159) の中身が変わる
  if (countChanged) targets.push(queryKeys.trash.list(guildId));
  if (countChanged) {
    // 予定削除は添付も削除する。通常・管理画面の一括削除で使用量を古いままにしない。
    targets.push(queryKeys.attachments.all(guildId));
    targets.push(...(keys.onCountChanged?.(guildId) ?? []));
    afterCountChanged?.();
  }
  return Promise.all(
    targets.map((queryKey) => queryClient.invalidateQueries({ queryKey })),
  );
}

/**
 * 自分の権限を取り直す (#122)。api は Discord から 403 を返された時点で権限キャッシュを
 * 捨てているので、取り直すと今の状態になる。これをしないと、開いたままのダイアログは
 * `bot_create_events: true` のままでチェックボックスが有効に見え、「権限を再確認」も出ない
 */
function refetchPermissions(
  queryClient: ReturnType<typeof useQueryClient>,
  guildId: string,
) {
  void queryClient.invalidateQueries({
    queryKey: queryKeys.guild.myPermissions(guildId),
  });
  void queryClient.invalidateQueries({
    queryKey: queryKeys.guild.eventChannels(guildId),
  });
}

/** Bot の権限不足 (403 `bot_permission`) やチャンネル削除で失敗したときに取り直す */
export function refetchPermissionsOnBotError(
  queryClient: ReturnType<typeof useQueryClient>,
  guildId: string,
  error: unknown,
) {
  if (!(error instanceof ApiError)) return;
  if (error.kind === "bot_permission") {
    // チャンネル固有の権限不足ではギルド全体の bot_create_events まで落とさない (#325)
    const isChannelPermissionError = error.message.startsWith(
      "the bot lacks required permissions in the selected channel:",
    );
    if (!isChannelPermissionError) {
      // Bot が操作できないことはこの応答で分かっているので、取り直しを待たずに落としておく。
      // Bot がサーバーから外れている場合は取り直し自体が 403 になり、そのままでは
      // 直前に成功した「権限あり」が残ってしまう
      queryClient.setQueryData<MyPermissions>(
        queryKeys.guild.myPermissions(guildId),
        (permissions) =>
          permissions && { ...permissions, bot_create_events: false },
      );
    }
    refetchPermissions(queryClient, guildId);
  } else if (
    error.kind === "bad_request" &&
    error.message.startsWith("the selected Discord channel was not found")
  ) {
    void queryClient.invalidateQueries({
      queryKey: queryKeys.guild.eventChannels(guildId),
    });
  }
}

/**
 * 連携していた予定の連携が外れた (解除・作り直し・削除) ときにも取り直す (#122)。
 *
 * 不要になった Discord イベントの後始末は api ではベストエフォートで、権限不足で消せなくても
 * 予定の操作自体は成功として返る。つまりブラウザには 403 が伝わらないので、
 * {@link refetchPermissionsOnBotError} だけでは古い「権限あり」が残ってしまう
 */
function refetchPermissionsIfUnlinked(
  queryClient: ReturnType<typeof useQueryClient>,
  guildId: string,
  linkedIdBefore: string | null,
  linkedIdAfter: string | null,
) {
  if (linkedIdBefore !== null && linkedIdBefore !== linkedIdAfter) {
    refetchPermissions(queryClient, guildId);
  }
}

/** キャッシュ上のこの予定が指している Discord イベントの ID (連携していなければ null) */
function linkedIdOf(
  queryClient: ReturnType<typeof useQueryClient>,
  listsKey: QueryKey,
  id: number,
): string | null {
  for (const [, events] of queryClient.getQueriesData<ApiEvent[]>({
    queryKey: listsKey,
  })) {
    const found = events?.find((event) => event.id === id);
    if (found) return found.discord_scheduled_event_id;
  }
  return null;
}

export function useCreateEvent(
  guildId: string,
  source: EventsSource = dashboardEventsSource,
) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: ApiEventInput) => source.client.create(guildId, input),
    onSuccess: () => {
      // 支援のお知らせ (#371) の表示条件。練習用カレンダーでの作成は数えない
      if (source === dashboardEventsSource) recordEventCreated();
      return invalidateEvents(queryClient, source, guildId, true);
    },
    onError: (error) =>
      refetchPermissionsOnBotError(queryClient, guildId, error),
  });
}

export function useImportEvents(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (events: ImportEventInput[]) =>
      api.events.bulkImport(guildId, events),
    onSuccess: () =>
      invalidateEvents(queryClient, dashboardEventsSource, guildId, true),
  });
}

/**
 * 予定の更新。ドラッグ / リサイズの即時反映のため、キャッシュ上の予定を先に書き換え (楽観的更新)、
 * 失敗したらその予定だけを元に戻す (#463)。呼び出し側は onError で FullCalendar 側も revert すること
 */
export function useUpdateEvent(
  guildId: string,
  source: EventsSource = dashboardEventsSource,
) {
  const queryClient = useQueryClient();
  const listsKey = source.keys.all(guildId);
  return useMutation({
    mutationFn: ({ id, input }: { id: number; input: ApiEventInput }) =>
      source.client.update(guildId, id, input),
    onMutate: async ({ id, input }) => {
      // 進行中の取得が古い状態で上書きしないよう止める
      await queryClient.cancelQueries({ queryKey: listsKey });
      const linkedIdBefore = linkedIdOf(queryClient, listsKey, id);
      // discord_scheduled_event / discord_scheduled_event_channel_id はサーバー確定後に反映する
      const {
        discord_scheduled_event: _flag,
        discord_scheduled_event_channel_id: _channelId,
        ...rest
      } = input;
      const rollback = applyOptimisticEvent(
        queryClient,
        listsKey,
        id,
        (event) => ({
          ...event,
          ...rest,
          description: input.description ?? null,
        }),
      );
      return { rollback, linkedIdBefore };
    },
    // サーバーが返した内容でキャッシュを揃える。とくに Discord の連携 ID (#94) は
    // 楽観的更新では分からないので、ここで入れておかないと再取得が失敗したときに
    // 古い ID が残り、次の編集で連携を意図せず解除・作り直ししてしまう
    onSuccess: (updated, _variables, context) => {
      queryClient.setQueriesData<ApiEvent[]>({ queryKey: listsKey }, (events) =>
        events?.map((event) => (event.id === updated.id ? updated : event)),
      );
      refetchPermissionsIfUnlinked(
        queryClient,
        guildId,
        context?.linkedIdBefore ?? null,
        updated.discord_scheduled_event_id,
      );
    },
    onError: (error, _variables, context) => {
      rollbackOptimisticEvent(queryClient, context?.rollback);
      refetchPermissionsOnBotError(queryClient, guildId, error);
    },
    onSettled: (_data, _error, variables) =>
      invalidateEvents(
        queryClient,
        source,
        guildId,
        variables.input.scope === "future" || !!variables.input.recurrence_rule,
      ),
  });
}

export function useDeleteEvent(
  guildId: string,
  source: EventsSource = dashboardEventsSource,
) {
  const queryClient = useQueryClient();
  const listsKey = source.keys.all(guildId);
  return useMutation({
    mutationFn: (
      target:
        | number
        | { id: number; scope: ChangeScope; expected_series_version?: number },
    ) =>
      typeof target === "number"
        ? source.client.remove(guildId, target)
        : source.client.remove(guildId, target.id, target),
    onMutate: async (target) => {
      const id = typeof target === "number" ? target : target.id;
      await queryClient.cancelQueries({ queryKey: listsKey });
      const linkedIdBefore = linkedIdOf(queryClient, listsKey, id);
      // 失敗したら消した予定だけを戻す (#463)
      const rollback = applyOptimisticEvent(
        queryClient,
        listsKey,
        id,
        () => undefined,
      );
      return { rollback, linkedIdBefore };
    },
    // 消した予定が連携していたなら、Discord 側の後始末が権限不足で失敗していることがある
    onSuccess: (_data, _id, context) =>
      refetchPermissionsIfUnlinked(
        queryClient,
        guildId,
        context?.linkedIdBefore ?? null,
        null,
      ),
    onError: (error, _id, context) => {
      rollbackOptimisticEvent(queryClient, context?.rollback);
      refetchPermissionsOnBotError(queryClient, guildId, error);
    },
    onSettled: () => invalidateEvents(queryClient, source, guildId, true),
  });
}
