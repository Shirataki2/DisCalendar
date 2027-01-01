import {
  queryOptions,
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { api } from "@/lib/api";
import type {
  Guild,
  GuildConfig,
  GuildConfigInput,
  GuildDigestSettings,
  GuildFeed,
  MyPermissions,
} from "@/lib/api/types";
import { createLimiter } from "@/lib/concurrency";
import { syncAdminGuildConfig } from "./admin-cache";
import { queryKeys } from "./keys";

// 初回の値は dashboard/[id]/page.tsx (RSC) が取得して hydrate するので、
// クライアントでは再取得 (サーバー設定の「再読込」や staleTime 経過後) にだけ API を呼ぶ

/**
 * ギルド設定の取得。フック ({@link useGuildConfigQuery}) のほか、横断カレンダー (#490) が保存先を選んだ時点で
 * そのサーバーの設定を読み込む (`queryClient.fetchQuery`) のにも使う
 */
export function guildConfigQueryOptions(guildId: string) {
  return queryOptions({
    queryKey: queryKeys.guild.config(guildId),
    queryFn: () => api.guilds.config(guildId),
  });
}

/**
 * ギルド設定 (restricted かどうかなど)。`refetchInterval` は自動で取り直す間隔 (ミリ秒。false なら取り直さない) を返す
 */
export function useGuildConfigQuery(
  guildId: string,
  refetchInterval?: () => number | false,
) {
  return useQuery({ ...guildConfigQueryOptions(guildId), refetchInterval });
}

/** ギルドに予定があるか (#377)。予定の作成・削除のたびに onCountChanged で取り直す */
export function useGuildEventSummaryQuery(guildId: string) {
  return useQuery({
    queryKey: queryKeys.guild.eventSummary(guildId),
    queryFn: ({ signal }) => api.guilds.eventSummary(guildId, signal),
  });
}

/**
 * 自分のギルド内権限。API 側で Discord のメンバー情報を短時間キャッシュしているので、
 * Discord でロールを変えた直後に再取得しても反映まで少し遅れることがある
 * (待てないときは {@link useRefreshMyPermissions})
 */
export function useMyPermissionsQuery(guildId: string) {
  return useQuery({
    queryKey: queryKeys.guild.myPermissions(guildId),
    queryFn: () => api.guilds.myPermissions(guildId),
  });
}

/**
 * 横断カレンダー (#490) が同時に取りに行く権限の数。api が横断カレンダーの予定を返すときのメンバー確認
 * (`MEMBER_ACCESS_CONCURRENCY`) と同じにして、参加サーバーが多い利用者でも Discord のレート制限に当たりにくくする
 */
const JOINED_PERMISSIONS_CONCURRENCY = 4;
const limitJoinedPermissions = createLimiter(JOINED_PERMISSIONS_CONCURRENCY);

/**
 * 横断カレンダーが権限を使い回す時間。api 側の権限キャッシュ (最大 5 分) と揃え、タブへ戻るたびに
 * 全サーバー分を取り直さないようにする。古い権限で作成しても api が 403 を返すので、認可はここに頼らない
 */
const JOINED_PERMISSIONS_STALE_MS = 5 * 60_000;

/** {@link useJoinedPermissions} の結果のうち、まとめるのに使う項目 */
interface PermissionsResult {
  data: MyPermissions | undefined;
  isError: boolean;
  isPending: boolean;
}

/**
 * サーバーごとの権限の取得結果をまとめる。`permissions` は渡したサーバーと同じ並びで、
 * 取得できていない・失敗したサーバーは undefined (閲覧のみ扱い。取り直しに失敗したときも、直前に成功した
 * 「編集できる」を使い続けない)。`isChecking` はまだ一度も結果が出ていないサーバーがあるか
 */
export function summarizeJoinedPermissions(
  results: readonly PermissionsResult[],
): { permissions: (MyPermissions | undefined)[]; isChecking: boolean } {
  return {
    permissions: results.map((result) =>
      result.isError ? undefined : result.data,
    ),
    isChecking: results.some((result) => result.isPending),
  };
}

/**
 * 参加している各サーバーでの自分の権限 (#490)。横断カレンダーで、予定を作成できるサーバーを求めるのに使う。
 * サーバーごとの既存の API を、同時に {@link JOINED_PERMISSIONS_CONCURRENCY} 件までに絞って呼ぶ。
 * キャッシュのキーは {@link useMyPermissionsQuery} と同じなので、各サーバーのカレンダーで取った値も使い回す。
 * 1 つのサーバーの失敗は、そのサーバーの結果にだけ影響する
 */
export function useJoinedPermissions(guildIds: readonly string[]) {
  return useQueries({
    queries: guildIds.map((guildId) => ({
      queryKey: queryKeys.guild.myPermissions(guildId),
      // signal を渡しておくと、画面を離れたときに順番待ちの分まで取り消される
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        limitJoinedPermissions(() => api.guilds.myPermissions(guildId, signal)),
      staleTime: JOINED_PERMISSIONS_STALE_MS,
    })),
    combine: summarizeJoinedPermissions,
  });
}

/**
 * 権限を取り直す (#122)。Bot を招待し直したりロールを付けてもらった直後は API 側の
 * キャッシュが古いままなので、利用者の操作で捨てて取り直せるようにする。
 * 結果はそのままキャッシュに入れるので、連携チェックボックスの可否がその場で切り替わる
 */
export function useRefreshMyPermissions(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.guilds.refreshMyPermissions(guildId),
    // 実行中の通常の取得 (ウィンドウのフォーカス復帰など) を止める。放っておくと、
    // 取り直す前の値を読んだ応答があとから届いて、下の setQueryData を古い値で上書きしうる
    onMutate: () =>
      queryClient.cancelQueries({
        queryKey: queryKeys.guild.myPermissions(guildId),
      }),
    onError: () => {
      queryClient.setQueryData<MyPermissions>(
        queryKeys.guild.myPermissions(guildId),
        (previous) =>
          previous ? { ...previous, can_edit_events: false } : previous,
      );
    },
    onSuccess: (permissions) => {
      queryClient.setQueryData<MyPermissions>(
        queryKeys.guild.myPermissions(guildId),
        permissions,
      );
      void queryClient.invalidateQueries({
        queryKey: queryKeys.guild.eventChannels(guildId),
      });
    },
  });
}

/**
 * ギルド設定の更新 (管理権限が必要。なければ API が 403 を返す)。成功したらキャッシュを置き換える。
 * 管理コンソール側のキャッシュ (同じブラウザで開いていれば) も追従させる
 */
export function useUpdateGuildConfig(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: GuildConfigInput) =>
      api.guilds.updateConfig(guildId, input),
    // 進行中の取得 (ダイアログを開いたときの取り直しなど) を止める。放っておくと、保存前の値を読んだ
    // 応答があとから届いて、下の setQueryData を古い値で上書きしうる (useRefreshMyPermissions と同じ)
    onMutate: () =>
      Promise.all([
        queryClient.cancelQueries({
          queryKey: queryKeys.guild.config(guildId),
        }),
        queryClient.cancelQueries({
          queryKey: queryKeys.guild.detail(guildId),
          exact: true,
        }),
      ]),
    onSuccess: (config) => {
      queryClient.setQueryData<GuildConfig>(
        queryKeys.guild.config(guildId),
        config,
      );
      queryClient.setQueryData<Guild>(
        queryKeys.guild.detail(guildId),
        (guild) => (guild ? { ...guild, locale: config.locale } : guild),
      );
      syncAdminGuildConfig(queryClient, guildId, config);
      return queryClient.invalidateQueries({
        queryKey: queryKeys.guild.myPermissions(guildId),
      });
    },
  });
}

/**
 * iCal フィードの発行状況 (#95)。RSC では事前取得せず、サーバー設定 (外部カレンダー) を開いたときに取る。
 * 未発行なら data は null (undefined は未取得)
 */
export function useGuildFeedQuery(guildId: string) {
  return useQuery({
    queryKey: queryKeys.guild.feed(guildId),
    queryFn: () => api.guilds.feed(guildId),
  });
}

/**
 * フィードの発行・再発行 (管理権限が必要。なければ API が 403 を返す)。
 * 成功したら新しいトークンでキャッシュを置き換える (再発行後に古い URL が表示されたままにならないよう、
 * 実行中の取得はキャンセルする)
 */
export function useIssueGuildFeed(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.guilds.issueFeed(guildId),
    onMutate: () =>
      queryClient.cancelQueries({ queryKey: queryKeys.guild.feed(guildId) }),
    onSuccess: (feed) => {
      queryClient.setQueryData<GuildFeed | null>(
        queryKeys.guild.feed(guildId),
        feed,
      );
    },
  });
}

/**
 * 通知先に選べるチャンネルの一覧 (#181)。サーバー設定 (全般) を開いたときと、管理権限のある人が
 * カレンダーを開いたとき (投稿先の確認、#541) に取る。
 * api 側で 1 分キャッシュしているので、Discord でチャンネルや権限を変えた直後は少し遅れて反映される。
 * `refetchInterval` は {@link useGuildConfigQuery} と同じ
 */
export function useGuildChannelsQuery(
  guildId: string,
  enabled = true,
  refetchInterval?: () => number | false,
) {
  return useQuery({
    queryKey: queryKeys.guild.channels(guildId),
    queryFn: ({ signal }) => api.guilds.channels(guildId, signal),
    enabled,
    staleTime: 60_000,
    refetchInterval,
  });
}

/**
 * Discord イベントの開催場所に選べるチャンネル (ボイス / ステージ) の一覧 (#325)。
 * api 側で 1 分キャッシュし、「権限を再確認」で取り直せる
 */
export function useGuildEventChannelsQuery(guildId: string, enabled = true) {
  return useQuery({
    queryKey: queryKeys.guild.eventChannels(guildId),
    queryFn: ({ signal }) => api.guilds.eventChannels(guildId, signal),
    enabled,
    staleTime: 60_000,
  });
}

/** フィードの無効化 (管理権限が必要)。成功したらキャッシュを「未発行」にする */
export function useRevokeGuildFeed(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.guilds.revokeFeed(guildId),
    onMutate: () =>
      queryClient.cancelQueries({ queryKey: queryKeys.guild.feed(guildId) }),
    onSuccess: () => {
      queryClient.setQueryData<GuildFeed | null>(
        queryKeys.guild.feed(guildId),
        null,
      );
    },
  });
}

/**
 * 予定を編集できるか。restricted モードでは管理権限または編集ロールを持つユーザーが編集できる (API 側でも強制される)。
 * 取得できていない間は閲覧のみ扱いにする
 */
export function canEditEvents(permissions: MyPermissions | undefined): boolean {
  return permissions?.can_edit_events ?? false;
}

/**
 * 予定を作成できるサーバー (#490)。`permissions` は `guilds` と同じ並び ({@link useJoinedPermissions} の結果)。
 * 権限を取得できていない・取得に失敗したサーバーは含めない (閲覧のみに倒す)
 */
export function editableGuilds<T>(
  guilds: readonly T[],
  permissions: readonly (MyPermissions | undefined)[],
): T[] {
  return guilds.filter((_, index) => canEditEvents(permissions[index]));
}

/**
 * 横断カレンダーの作成の導線の出し方 (#490)。
 * - `available`: 作成できるサーバーが 1 つ以上分かっている (残りを確認中でも、分かった分から選べる)
 * - `checking`: まだ 1 つも分かっておらず、確認が残っている
 * - `unavailable`: 確認が済んで、作成できるサーバーが無い (導線を出さない)
 */
export type CreateEntry = "available" | "checking" | "unavailable";

export function createEntry(
  editableCount: number,
  isChecking: boolean,
): CreateEntry {
  if (editableCount > 0) return "available";
  return isChecking ? "checking" : "unavailable";
}

/** 詳細を開いたときだけ必要な人を取得する。ギルドと ID の組でキャッシュする。 */
export function useMemberProfilesQuery(
  guildId: string,
  ids: string[],
  enabled: boolean,
) {
  const uniqueIds = [...new Set(ids)].sort();
  return useQuery({
    queryKey: queryKeys.guild.members(guildId, uniqueIds),
    queryFn: ({ signal }) => api.guilds.members(guildId, uniqueIds, signal),
    enabled: enabled && uniqueIds.length > 0,
    staleTime: 60_000,
    retry: false,
  });
}

/** `/guilds/{id}/members` が一度に受け付ける ID の数 */
const MEMBER_PROFILES_MAX_IDS = 20;

/**
 * [`useMemberProfilesQuery`] の上限 (20 件) を超えうる ID を、20 件ずつに分けて解決する (変更履歴 #165 の操作者など)。
 * `data` は取得できた分だけを返す。`isPending` はどれかがまだ読み込み中、`isError` はどれかが失敗
 */
export function useMemberProfilesInChunks(
  guildId: string,
  ids: string[],
  enabled: boolean,
) {
  const uniqueIds = [...new Set(ids)];
  const chunks: string[][] = [];
  for (let i = 0; i < uniqueIds.length; i += MEMBER_PROFILES_MAX_IDS) {
    chunks.push(uniqueIds.slice(i, i + MEMBER_PROFILES_MAX_IDS).sort());
  }
  return useQueries({
    queries: chunks.map((chunk) => ({
      queryKey: queryKeys.guild.members(guildId, chunk),
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        api.guilds.members(guildId, chunk, signal),
      enabled,
      staleTime: 60_000,
      retry: false,
    })),
    combine: (results) => ({
      data: results.flatMap((result) => result.data ?? []),
      isPending: results.some((result) => result.isPending),
      isError: results.some((result) => result.isError),
    }),
  });
}

/** サーバー設定 (全般) を開いている間に取得する。Discord 側はギルドの既存キャッシュを共有する。 */
export function useGuildRolesQuery(
  guildId: string,
  enabled: boolean,
  forMentions = false,
) {
  return useQuery({
    enabled,
    queryKey: forMentions
      ? [...queryKeys.guild.roles(guildId), "mentions"]
      : queryKeys.guild.roles(guildId),
    queryFn: ({ signal }) => api.guilds.roles(guildId, signal, forMentions),
    refetchOnMount: "always",
    retry: false,
  });
}

export function useGuildDigestQuery(guildId: string) {
  return useQuery({
    queryKey: queryKeys.guild.digest(guildId),
    queryFn: ({ signal }) => api.guilds.digest(guildId, signal),
    refetchOnMount: "always",
  });
}

export function useUpdateGuildDigest(guildId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (input: GuildDigestSettings) =>
      api.guilds.updateDigest(guildId, input),
    onMutate: () =>
      queryClient.cancelQueries({ queryKey: queryKeys.guild.digest(guildId) }),
    onSuccess: (settings) =>
      queryClient.setQueryData(queryKeys.guild.digest(guildId), settings),
  });
}

/**
 * 登録済みの Webhook (管理権限が必要)。配信ログと連続失敗の回数を追えるよう 5 秒ごとに取り直す。
 * 作成者ごとの一覧と Webhook の節で同じキャッシュを使う
 */
export function useGuildWebhooksQuery(guildId: string, enabled = true) {
  return useQuery({
    queryKey: queryKeys.guild.webhooks(guildId),
    queryFn: () => api.webhooks.list(guildId),
    enabled,
    refetchInterval: 5000,
    staleTime: 0,
  });
}

/** サーバー用 API トークン (#405、管理権限が必要)。作成者ごとの一覧と API トークンの節で同じキャッシュを使う */
export function useGuildApiTokensQuery(guildId: string, enabled = true) {
  return useQuery({
    queryKey: queryKeys.guild.apiTokens(guildId),
    queryFn: () => api.apiTokens.list(guildId),
    enabled,
    staleTime: 0,
  });
}

/**
 * サーバーの設定を変更できるか (`can_manage_server`)。取得中は undefined、取得に失敗したときは false に倒す
 * (Bot が外れて 403 になっても、直前に成功した「権限あり」を使い続けないため)
 */
export function useCanManageServer(guildId: string): boolean | undefined {
  const permissions = useMyPermissionsQuery(guildId);
  if (permissions.isError) return false;
  return permissions.data?.can_manage_server;
}
