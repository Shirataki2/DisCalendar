import type { ApiFetcher } from "./client";
import type {
  AdminAnalytics,
  AdminAnnouncement,
  AdminAuditLogPage,
  AdminGuildDetail,
  AdminGuildPage,
  AdminGuildSyncCheck,
  AdminMe,
  AdminSession,
  AdminStats,
  AdminStatus,
  AdminUserPage,
  AnnouncementInput,
  ApiEvent,
  ApiEventInput,
  AttachmentLimits,
  AttachmentReservation,
  AttachmentUrl,
  ChangeScope,
  CoverResult,
  CreateGuildApiTokenInput,
  EventAttachment,
  EventChannel,
  EventHistoryEntry,
  EventSearchResult,
  EventSearchScope,
  ExternalCalendar,
  ExternalCalendarInput,
  ExternalCalendarResult,
  Guild,
  GuildApiToken,
  GuildChannel,
  GuildConfig,
  GuildConfigInput,
  GuildDigestSettings,
  GuildEventSummary,
  GuildFeed,
  GuildRole,
  GuildWebhook,
  ImportEventInput,
  ImportPreview,
  IssuedGuildApiToken,
  MemberCandidate,
  MemberProfile,
  MyPermissions,
  OpsResult,
  PollAnnouncement,
  PollAnswer,
  PollDetail,
  PollInput,
  PollRemindStatus,
  PublicAnnouncement,
  PushDeviceStatus,
  PushScope,
  PushSettings,
  PushSubscriptionInput,
  ReadNotificationsInput,
  RecurrenceRule,
  SchedulePoll,
  ShareLink,
  SqlHistoryEntry,
  SqlResult,
  TrashPage,
  UserNotificationPage,
} from "./types";

/**
 * 予定の CRUD。通常の `/events/{guild_id}` と管理コンソールの `/admin/guilds/{guild_id}/events` は
 * 入出力が同じなので、ベースパスだけ差し替えて同じ形のクライアントを作る (カレンダー UI を両方で使い回すため)
 */
function createEventsClient(
  request: ApiFetcher,
  base: (guildId: string) => string,
) {
  return {
    /** `[start, end)` (JST 文字列) に重なる予定 */
    list: (
      guildId: string,
      start: string,
      end: string,
      signal?: AbortSignal,
    ) => {
      const query = new URLSearchParams({ start, end });
      return request<ApiEvent[]>(`${base(guildId)}?${query}`, { signal });
    },
    create: (guildId: string, input: ApiEventInput) =>
      request<ApiEvent>(base(guildId), { method: "POST", body: input }),
    update: (guildId: string, eventId: number, input: ApiEventInput) =>
      request<ApiEvent>(`${base(guildId)}/${eventId}`, {
        method: "PUT",
        body: input,
      }),
    remove: (
      guildId: string,
      eventId: number,
      options?: { scope: ChangeScope; expected_series_version?: number },
    ) => {
      const query = new URLSearchParams();
      if (options) {
        query.set("scope", options.scope);
        if (options.expected_series_version !== undefined)
          query.set(
            "expected_series_version",
            String(options.expected_series_version),
          );
      }
      return request<void>(
        `${base(guildId)}/${eventId}${query.size ? `?${query}` : ""}`,
        { method: "DELETE" },
      );
    },
    preview: (
      guildId: string,
      start_at: string,
      recurrence: RecurrenceRule,
      signal?: AbortSignal,
      event_id?: number,
    ) =>
      request<string[]>(`${base(guildId)}/recurrence/preview`, {
        method: "POST",
        body: { start_at, recurrence, event_id },
        signal,
      }),
    previewImport: (
      guildId: string,
      ics: string,
      range?: { start_date?: string; end_date?: string },
      signal?: AbortSignal,
    ) =>
      request<ImportPreview>(`${base(guildId)}/import/preview`, {
        method: "POST",
        body: { ics, ...range },
        signal,
      }),
    bulkImport: (guildId: string, events: ImportEventInput[]) =>
      request<ApiEvent[]>(`${base(guildId)}/bulk`, {
        method: "POST",
        body: { events },
      }),
  };
}

export type EventsClient = Omit<
  ReturnType<typeof createEventsClient>,
  "bulkImport" | "preview" | "previewImport"
> &
  Partial<
    Pick<
      ReturnType<typeof createEventsClient>,
      "bulkImport" | "preview" | "previewImport"
    >
  >;

/**
 * API のエンドポイント定義。呼び出し方 (ブラウザ経由のプロキシ / RSC からの直接呼び出し) は
 * fetcher に委ねる。パスは api/src/routes と対応
 */
export function createApi(request: ApiFetcher) {
  return {
    polls: {
      list: (guild: string, signal?: AbortSignal) =>
        request<SchedulePoll[]>(`/polls/${guild}`, { signal }),
      detail: (guild: string, id: number, signal?: AbortSignal) =>
        request<PollDetail>(`/polls/${guild}/${id}`, { signal }),
      create: (guild: string, input: PollInput) =>
        request<{ poll: PollDetail; announcement: PollAnnouncement }>(
          `/polls/${guild}`,
          { method: "POST", body: input },
        ),
      update: (guild: string, id: number, input: PollInput) =>
        request<PollDetail>(`/polls/${guild}/${id}`, {
          method: "PUT",
          body: input,
        }),
      vote: (
        guild: string,
        id: number,
        option_id: number,
        answer: PollAnswer,
      ) =>
        request<void>(`/polls/${guild}/${id}/vote`, {
          method: "PUT",
          body: { option_id, answer },
        }),
      close: (guild: string, id: number, expected_version: number) =>
        request<void>(`/polls/${guild}/${id}/close`, {
          method: "POST",
          body: { expected_version },
        }),
      remove: (guild: string, id: number) =>
        request<void>(`/polls/${guild}/${id}`, { method: "DELETE" }),
      /** 未回答の人に Discord で呼びかける (#545)。投稿できない理由は status で返る */
      remind: (guild: string, id: number) =>
        request<{ status: PollRemindStatus; count: number }>(
          `/polls/${guild}/${id}/remind`,
          { method: "POST" },
        ),
      confirm: (
        guild: string,
        id: number,
        option_id: number,
        expected_version: number,
        event: ApiEventInput,
      ) =>
        request<{ event: ApiEvent; announcement: PollAnnouncement }>(
          `/polls/${guild}/${id}/confirm`,
          { method: "POST", body: { option_id, expected_version, event } },
        ),
    },
    /**
     * 削除した予定 (ゴミ箱、#159)。一覧と完全削除は管理権限が要る。
     * 元に戻すのは予定を編集できる人なら誰でもできる (削除直後の「元に戻す」で使う)
     */
    trash: {
      list: (guildId: string, cursor: string | null, signal?: AbortSignal) =>
        request<TrashPage>(
          `/events/${guildId}/trash${cursor ? `?cursor=${encodeURIComponent(cursor)}` : ""}`,
          { signal },
        ),
      restore: (guildId: string, eventId: number) =>
        request<ApiEvent>(`/events/${guildId}/${eventId}/restore`, {
          method: "POST",
        }),
      purge: (guildId: string, eventId: number) =>
        request<void>(`/events/${guildId}/${eventId}/purge`, {
          method: "DELETE",
        }),
    },
    /** サーバー内の全期間の予定のキーワード検索 (#488)。最大 100 件 */
    searchEvents: (
      guildId: string,
      keyword: string,
      scope: EventSearchScope,
      signal?: AbortSignal,
    ) =>
      request<EventSearchResult>(
        `/events/${guildId}/search?${new URLSearchParams({ q: keyword, scope })}`,
        { signal },
      ),
    /** 予定 1 件の今の内容 (#542)。削除済み・他サーバーの予定は 404 */
    event: (guildId: string, eventId: number, signal?: AbortSignal) =>
      request<ApiEvent>(`/events/${guildId}/${eventId}`, { signal }),
    /** 予定の変更履歴 (#165)。新しい順に最大 50 件 */
    eventHistory: (guildId: string, eventId: number, signal?: AbortSignal) =>
      request<EventHistoryEntry[]>(`/events/${guildId}/${eventId}/history`, {
        signal,
      }),
    attachments: {
      limits: (guildId: string) =>
        request<AttachmentLimits>(`/guilds/${guildId}/attachments`),
      list: (guildId: string, eventId: number, signal?: AbortSignal) =>
        request<EventAttachment[]>(
          `/events/${guildId}/${eventId}/attachments`,
          { signal },
        ),
      reserve: (
        guildId: string,
        eventId: number,
        input: { filename: string; size: number; content_type: string },
        signal?: AbortSignal,
      ) =>
        request<AttachmentReservation>(
          `/events/${guildId}/${eventId}/attachments`,
          { method: "POST", body: input, signal },
        ),
      complete: (
        guildId: string,
        eventId: number,
        id: string,
        signal?: AbortSignal,
      ) =>
        request<EventAttachment>(
          `/events/${guildId}/${eventId}/attachments/${id}/complete`,
          { method: "POST", signal },
        ),
      url: (guildId: string, eventId: number, id: string, preview = false) =>
        request<AttachmentUrl>(
          `/events/${guildId}/${eventId}/attachments/${id}/url?preview=${preview}`,
          { method: "POST" },
        ),
      remove: (guildId: string, eventId: number, id: string) =>
        request<void>(`/events/${guildId}/${eventId}/attachments/${id}`, {
          method: "DELETE",
        }),
      /** Discord イベントのカバーにする添付を指定する (`null` で外す。#403) */
      setCover: (guildId: string, eventId: number, id: string | null) =>
        request<CoverResult>(
          `/events/${guildId}/${eventId}/attachments/cover`,
          {
            method: "PUT",
            body: { attachment_id: id },
          },
        ),
    },
    push: {
      get: () => request<PushSettings>("/users/@me/push-subscriptions"),
      subscribe: (input: PushSubscriptionInput) =>
        request<void>("/users/@me/push-subscriptions", {
          method: "POST",
          body: input,
        }),
      /** 本人の端末の言語を更新し、本人の登録かどうかを受け取る (#531) */
      setLocale: (endpoint: string, locale: "ja" | "en") =>
        request<PushDeviceStatus>("/users/@me/push-subscriptions", {
          method: "PUT",
          body: { endpoint, locale },
        }),
      setScope: (scope: PushScope) =>
        request<void>("/users/@me/push-settings", {
          method: "PUT",
          body: { scope },
        }),
      setPersonal: (personal: boolean) =>
        request<void>("/users/@me/push-settings", {
          method: "PUT",
          body: { personal },
        }),
      remove: (id: number) =>
        request<void>(`/users/@me/push-subscriptions/${id}`, {
          method: "DELETE",
        }),
      removeCurrent: (endpoint: string) =>
        request<void>("/users/@me/push-subscriptions", {
          method: "DELETE",
          body: { endpoint },
        }),
    },
    /** 自分宛てのお知らせ (#526)。対象は常にログイン中の本人 */
    notifications: {
      /** 新しい順に 30 件ずつ。続きは前のページの最後の id を before に渡す */
      list: (before: number | null, signal?: AbortSignal) =>
        request<UserNotificationPage>(
          `/users/@me/notifications${before === null ? "" : `?before=${before}`}`,
          { signal },
        ),
      unreadCount: (signal?: AbortSignal) =>
        request<{ count: number }>("/users/@me/notifications/unread-count", {
          signal,
        }),
      read: (input: ReadNotificationsInput) =>
        request<void>("/users/@me/notifications/read", {
          method: "POST",
          body: input,
        }),
    },
    shares: {
      get: (guildId: string, eventId: number) =>
        request<ShareLink | null>(`/events/${guildId}/${eventId}/share`),
      issue: (guildId: string, eventId: number) =>
        request<ShareLink>(`/events/${guildId}/${eventId}/share`, {
          method: "POST",
        }),
      revoke: (guildId: string, eventId: number) =>
        request<void>(`/events/${guildId}/${eventId}/share`, {
          method: "DELETE",
        }),
    },
    webhooks: {
      list: (guildId: string) =>
        request<GuildWebhook[]>(`/guilds/${guildId}/webhooks`),
      create: (
        guildId: string,
        body: { url: string; kind: "json" | "discord" },
      ) =>
        request<{ id: string; secret: string }>(`/guilds/${guildId}/webhooks`, {
          method: "POST",
          body,
        }),
      setEnabled: (guildId: string, id: string, enabled: boolean) =>
        request<void>(`/guilds/${guildId}/webhooks/${id}`, {
          method: "PUT",
          body: { enabled },
        }),
      remove: (guildId: string, id: string) =>
        request<void>(`/guilds/${guildId}/webhooks/${id}`, {
          method: "DELETE",
        }),
      rotate: (guildId: string, id: string) =>
        request<{ secret: string }>(
          `/guilds/${guildId}/webhooks/${id}/secret`,
          { method: "POST" },
        ),
      test: (guildId: string, id: string) =>
        request<void>(`/guilds/${guildId}/webhooks/${id}/test`, {
          method: "POST",
        }),
    },
    apiTokens: {
      list: (guildId: string) =>
        request<GuildApiToken[]>(`/guilds/${guildId}/api-tokens`),
      create: (guildId: string, body: CreateGuildApiTokenInput) =>
        request<IssuedGuildApiToken>(`/guilds/${guildId}/api-tokens`, {
          method: "POST",
          body,
        }),
      rotate: (guildId: string, id: string) =>
        request<IssuedGuildApiToken>(
          `/guilds/${guildId}/api-tokens/${id}/rotate`,
          { method: "POST" },
        ),
      revoke: (guildId: string, id: string) =>
        request<void>(`/guilds/${guildId}/api-tokens/${id}/revoke`, {
          method: "POST",
        }),
      remove: (guildId: string, id: string) =>
        request<void>(`/guilds/${guildId}/api-tokens/${id}`, {
          method: "DELETE",
        }),
    },
    guilds: {
      mentionMembers: (
        guildId: string,
        ids: string[],
        signal?: AbortSignal,
      ) => {
        const query = new URLSearchParams({ ids: ids.join(",") });
        return request<MemberProfile[]>(
          `/guilds/${guildId}/mention-members?${query}`,
          { signal },
        );
      },
      /** 名前の先頭かユーザー ID でメンバーを探す (#545)。予定の編集権限が要る */
      searchMembers: (guildId: string, q: string, signal?: AbortSignal) =>
        request<MemberCandidate[]>(
          `/guilds/${guildId}/member-search`,
          // 検索語 (人の名前) を URL に入れると、サーバーのログに残りうる
          { method: "POST", body: { q }, signal },
        ),
      roles: (guildId: string, signal?: AbortSignal, forMentions = false) =>
        request<GuildRole[]>(
          `/guilds/${guildId}/roles${forMentions ? "?for_mentions=true" : ""}`,
          { signal },
        ),
      members: (guildId: string, ids: string[], signal?: AbortSignal) => {
        const query = new URLSearchParams({ ids: ids.join(",") });
        return request<MemberProfile[]>(`/guilds/${guildId}/members?${query}`, {
          signal,
        });
      },
      /** 指定したギルドのうち Bot が参加しているもの */
      joined: (guildIds: string[]) => {
        const query = new URLSearchParams({ guild_ids: guildIds.join(",") });
        return request<Guild[]>(`/guilds/joined?${query}`);
      },
      get: (guildId: string) => request<Guild>(`/guilds/${guildId}`),
      eventSummary: (guildId: string, signal?: AbortSignal) =>
        request<GuildEventSummary>(`/guilds/${guildId}/event-summary`, {
          signal,
        }),
      digest: (guildId: string, signal?: AbortSignal) =>
        request<GuildDigestSettings>(`/guilds/${guildId}/digest`, { signal }),
      updateDigest: (guildId: string, input: GuildDigestSettings) =>
        request<GuildDigestSettings>(`/guilds/${guildId}/digest`, {
          method: "PUT",
          body: input,
        }),
      config: (guildId: string) =>
        request<GuildConfig>(`/guilds/${guildId}/config`),
      /** サーバー設定の更新 (管理権限が必要。通知先は Bot が投稿できるチャンネルでないと 400) */
      updateConfig: (guildId: string, input: GuildConfigInput) =>
        request<GuildConfig>(`/guilds/${guildId}/config`, {
          method: "PUT",
          body: input,
        }),
      /** 通知先に選べるチャンネルの一覧 (#181)。メンバーなら誰でも取れる */
      channels: (guildId: string, signal?: AbortSignal) =>
        request<GuildChannel[]>(`/guilds/${guildId}/channels`, { signal }),
      /** Discord イベント開催場所に選べるチャンネル (ボイス / ステージ) の一覧 (#325) */
      eventChannels: (guildId: string, signal?: AbortSignal) =>
        request<EventChannel[]>(`/guilds/${guildId}/event-channels`, {
          signal,
        }),
      myPermissions: (guildId: string, signal?: AbortSignal) =>
        request<MyPermissions>(`/guilds/${guildId}/@me/permissions`, {
          signal,
        }),
      /**
       * 権限のキャッシュを捨てて取り直す (#122)。Bot を招待し直したりロールを付けてもらった直後に、
       * api 側のキャッシュ (最大 5 分) の期限を待たずに反映させる
       */
      refreshMyPermissions: (guildId: string) =>
        request<MyPermissions>(`/guilds/${guildId}/@me/permissions/refresh`, {
          method: "POST",
        }),
      /** iCal フィード (#95) の発行状況。メンバーなら誰でも見られる。未発行なら null */
      feed: (guildId: string) =>
        request<GuildFeed | null>(`/guilds/${guildId}/feed`),
      /** フィードの発行・再発行 (管理権限が必要。発行済みなら新しい URL に置き換わり、古い URL は使えなくなる) */
      issueFeed: (guildId: string) =>
        request<GuildFeed>(`/guilds/${guildId}/feed`, { method: "POST" }),
      /** フィードの無効化 (管理権限が必要) */
      revokeFeed: (guildId: string) =>
        request<void>(`/guilds/${guildId}/feed`, { method: "DELETE" }),
      externalCalendars: (guildId: string) =>
        request<ExternalCalendar[]>(`/guilds/${guildId}/external-calendars`),
      addExternalCalendar: (guildId: string, input: ExternalCalendarInput) =>
        request<ExternalCalendar>(`/guilds/${guildId}/external-calendars`, {
          method: "POST",
          body: input,
        }),
      updateExternalCalendar: (
        guildId: string,
        id: number,
        input: ExternalCalendarInput,
      ) =>
        request<ExternalCalendar>(
          `/guilds/${guildId}/external-calendars/${id}`,
          { method: "PUT", body: input },
        ),
      removeExternalCalendar: (guildId: string, id: number) =>
        request<void>(`/guilds/${guildId}/external-calendars/${id}`, {
          method: "DELETE",
        }),
      refreshExternalCalendar: (guildId: string, id: number) =>
        request<ExternalCalendar>(
          `/guilds/${guildId}/external-calendars/${id}/refresh`,
          { method: "POST" },
        ),
    },
    events: createEventsClient(request, (guildId) => `/events/${guildId}`),
    externalEvents: (
      guildId: string,
      start: string,
      end: string,
      signal?: AbortSignal,
    ) =>
      request<ExternalCalendarResult[]>(
        `/events/${guildId}/external?${new URLSearchParams({ start, end })}`,
        { signal },
      ),
    /**
     * 参加している複数サーバーの予定をまとめて取る (横断カレンダー #98)。閲覧専用で書き込みは無い。
     * guildIds は Bot 参加済みのもの (`guilds.joined` の結果) を渡す。メンバーでないサーバーは api が除外する。
     * 一度に渡せるのは JOINED_EVENTS_MAX_GUILDS 件まで
     */
    joinedEvents: {
      /** `[start, end)` (JST 文字列) に重なる予定 */
      list: (
        guildIds: readonly string[],
        start: string,
        end: string,
        signal?: AbortSignal,
      ) => {
        const query = new URLSearchParams({
          guild_ids: guildIds.join(","),
          start,
          end,
        });
        return request<ApiEvent[]>(`/events/@me?${query}`, { signal });
      },
    },
    /**
     * 表示中のお知らせ (#502)。ログイン不要で、api が 60 秒のブラウザキャッシュを許す。
     * 障害 → メンテナンス → お知らせの順に最大 3 件
     */
    announcements: {
      active: (signal?: AbortSignal) =>
        request<PublicAnnouncement[]>("/announcements", { signal }),
    },
    /** 管理コンソール (api/src/routes/admin*.rs)。管理者以外は 403 */
    admin: {
      me: () => request<AdminMe>("/admin/me"),
      /** 概要の件数と直近のギルドの出入り (#37) */
      stats: () => request<AdminStats>("/admin/stats"),
      /** DB 疎通・マイグレーション・ビルド情報 (#37) */
      status: () => request<AdminStatus>("/admin/status"),
      /** アクティブユーザー・予定の作成数とその推移 (#79)。stats より重い */
      analytics: () => request<AdminAnalytics>("/admin/analytics"),
      guilds: {
        members: (guildId: string, ids: string[], signal?: AbortSignal) => {
          const query = new URLSearchParams({ ids: ids.join(",") });
          return request<MemberProfile[]>(
            `/guilds/${guildId}/members?${query}`,
            { signal },
          );
        },
        /** 全ギルドの一覧・検索 (q: guild_id の完全一致 or 名前の部分一致、page: 1 始まり) */
        list: (q: string, page: number) => {
          const query = new URLSearchParams({ q, page: String(page) });
          return request<AdminGuildPage>(`/admin/guilds?${query}`);
        },
        get: (guildId: string) =>
          request<AdminGuildDetail>(`/admin/guilds/${guildId}`),
        /** Bot の参加ギルド (Discord API) と guilds テーブルの差分 (#37) */
        syncCheck: () =>
          request<AdminGuildSyncCheck>("/admin/guilds/sync-check"),
        /** restricted の切替 (監査ログに残る) */
        updateConfig: (guildId: string, restricted: boolean) =>
          request<GuildConfig>(`/admin/guilds/${guildId}/config`, {
            method: "PUT",
            body: { restricted },
          }),
      },
      /** 任意のギルドの予定 (メンバーシップに関係なく扱える。書き込みは監査ログに残る) */
      events: createEventsClient(
        request,
        (guildId) => `/admin/guilds/${guildId}/events`,
      ),
      /** 読み取り専用 SQL コンソール (#36)。実行は成功・失敗とも監査ログに残る */
      sql: {
        /** 実行できない文や Postgres のエラーは 400 (bad_request) で、message にそのまま入る */
        run: (sql: string) =>
          request<SqlResult>("/admin/sql", { method: "POST", body: { sql } }),
        history: () => request<SqlHistoryEntry[]>("/admin/sql/history"),
      },
      /** 定型の書き込み操作 (#36)。すべて監査ログに残る */
      ops: {
        /** 指定ギルドの予定をすべて削除する (未知のギルドは 404) */
        deleteGuildEvents: (guildId: string) =>
          request<OpsResult>("/admin/ops/delete-guild-events", {
            method: "POST",
            body: { guild_id: guildId },
          }),
        /** Better Auth の期限切れセッションを削除する */
        purgeExpiredSessions: () =>
          request<OpsResult>("/admin/ops/purge-expired-sessions", {
            method: "POST",
          }),
      },
      /** ユーザーとセッション (#37)。セッショントークンは返らない */
      users: {
        /** 一覧・検索 (q: user.id / Discord ID の完全一致か名前・メールの部分一致) */
        list: (q: string, page: number) => {
          const query = new URLSearchParams({ q, page: String(page) });
          return request<AdminUserPage>(`/admin/users?${query}`);
        },
        sessions: (userId: string) =>
          request<AdminSession[]>(
            `/admin/users/${encodeURIComponent(userId)}/sessions`,
          ),
        /** 強制ログアウト (全セッションの削除。監査ログに残る) */
        revokeSessions: (userId: string) =>
          request<OpsResult>(
            `/admin/users/${encodeURIComponent(userId)}/sessions`,
            { method: "DELETE" },
          ),
      },
      /** 利用者向けのお知らせ (#502)。書き込みはすべて監査ログに残る */
      announcements: {
        /** 公開中・予約中・終了済みをすべて (表示開始の新しい順に ADMIN_ANNOUNCEMENTS_LIMIT 件) */
        list: () => request<AdminAnnouncement[]>("/admin/announcements"),
        create: (input: AnnouncementInput) =>
          request<AdminAnnouncement>("/admin/announcements", {
            method: "POST",
            body: input,
          }),
        update: (id: number, input: AnnouncementInput) =>
          request<AdminAnnouncement>(`/admin/announcements/${id}`, {
            method: "PUT",
            body: input,
          }),
        /** 今すぐ表示を終える (終了日時を現在時刻にする) */
        end: (id: number) =>
          request<AdminAnnouncement>(`/admin/announcements/${id}/end`, {
            method: "POST",
          }),
        remove: (id: number) =>
          request<void>(`/admin/announcements/${id}`, { method: "DELETE" }),
      },
      /** 監査ログの閲覧 (#37) */
      auditLogs: {
        list: (action: string, actor: string, page: number) => {
          const query = new URLSearchParams({
            action,
            actor,
            page: String(page),
          });
          return request<AdminAuditLogPage>(`/admin/audit-logs?${query}`);
        },
      },
    },
  };
}

export type Api = ReturnType<typeof createApi>;
