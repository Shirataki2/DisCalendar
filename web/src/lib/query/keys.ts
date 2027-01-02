import type { QueryKey } from "@tanstack/react-query";
import type { EventSearchScope } from "@/lib/api/types";

/** TanStack Query のキー。無効化は前方一致なので、ギルド単位でまとめて無効化できる */
export const queryKeys = {
  polls: {
    all: (guild: string) => ["polls", guild] as const,
    list: (guild: string) => ["polls", guild, "list"] as const,
    detail: (guild: string, id: number) => ["polls", guild, id] as const,
  },
  attachments: {
    all: (guildId: string) => ["attachments", guildId] as const,
    limits: (guildId: string) => ["attachments", guildId, "limits"] as const,
    event: (guildId: string, eventId: number) =>
      ["attachments", guildId, eventId] as const,
  },
  /**
   * 予定の変更履歴 (#165)。予定一覧 (`["events", guildId, ...]`) の前方一致に混ぜると
   * 一覧向けの `setQueriesData` に巻き込まれるので、別の先頭キーにする
   */
  eventHistory: {
    all: (guildId: string) => ["event-history", guildId] as const,
    event: (guildId: string, eventId: number) =>
      ["event-history", guildId, eventId] as const,
  },
  /** 予定検索 (#488)。結果の形が一覧と違うので、`setQueriesData` に巻き込まれないよう別の先頭キーにする */
  eventSearch: {
    all: (guildId: string) => ["event-search", guildId] as const,
    query: (guildId: string, scope: EventSearchScope, keyword: string) =>
      ["event-search", guildId, { scope, keyword }] as const,
  },
  /** 削除した予定 (ゴミ箱、#159)。予定一覧向けの `setQueriesData` に巻き込まれないよう別の先頭キーにする */
  trash: {
    list: (guildId: string) => ["event-trash", guildId] as const,
  },
  events: {
    all: (guildId: string) => ["events", guildId] as const,
    range: (guildId: string, start: string, end: string) =>
      ["events", guildId, { start, end }] as const,
    // 管理コンソールも同じ events 行を見ているので、こちらで変更したらあちらの一覧も古くなる。
    // 横断カレンダー (#98) は全ギルドの予定をまとめて持つので、どのギルドの変更でも捨てる
    onChanged: (guildId: string) => [
      ["admin", "events", guildId],
      ["events", "joined"],
    ],
    onCountChanged: (guildId: string) => [
      ["admin", "guild", guildId],
      // 最初の予定作りの案内 (#377) を、予定を作った時点で消す
      ["guild", guildId, "event-summary"],
    ],
  },
  external: {
    all: (guildId: string) => ["external", guildId] as const,
    displayErrors: (guildId: string) =>
      ["external-display-errors", guildId] as const,
    range: (guildId: string, start: string, end: string) =>
      ["external", guildId, { start, end }] as const,
  },
  /**
   * 横断カレンダー (#98) の予定一覧。"joined" は Snowflake ではないので、
   * ギルド単位の `["events", guildId]` の前方一致とは混ざらない
   */
  joinedEvents: {
    all: ["events", "joined"] as const,
    range: (guildIds: readonly string[], start: string, end: string) =>
      ["events", "joined", { guildIds, start, end }] as const,
  },
  guild: {
    roles: (guildId: string) => ["guild", guildId, "roles"] as const,
    members: (guildId: string, ids: string[]) =>
      ["guild", guildId, "members", ids] as const,
    /** 名前で探したメンバー (#545) */
    memberSearch: (guildId: string, keyword: string) =>
      ["guild", guildId, "member-search", keyword] as const,
    detail: (guildId: string) => ["guild", guildId] as const,
    digest: (guildId: string) => ["guild", guildId, "digest"] as const,
    config: (guildId: string) => ["guild", guildId, "config"] as const,
    myPermissions: (guildId: string) =>
      ["guild", guildId, "permissions"] as const,
    /** iCal フィードの発行状況 (#95) */
    feed: (guildId: string) => ["guild", guildId, "feed"] as const,
    externalCalendars: (guildId: string) =>
      ["guild", guildId, "external-calendars"] as const,
    /** 予定の有無 (#377)。予定の作成・削除・取り込みで変わる */
    eventSummary: (guildId: string) =>
      ["guild", guildId, "event-summary"] as const,
    /** 通知先に選べるチャンネル (#181) */
    channels: (guildId: string) => ["guild", guildId, "channels"] as const,
    /** Discord イベント開催場所に選べるチャンネル (#325) */
    eventChannels: (guildId: string) =>
      ["guild", guildId, "event-channels"] as const,
    /** 登録済みの Webhook。作成者ごとの一覧と Webhook の節で共有する */
    webhooks: (guildId: string) => ["guild", guildId, "webhooks"] as const,
    /** サーバー用 API トークン (#405)。作成者ごとの一覧と API トークンの節で共有する */
    apiTokens: (guildId: string) => ["guild", guildId, "api-tokens"] as const,
  },
  /** 表示中のお知らせ (#502)。ダッシュボードと LP のバナーで共有する */
  announcements: ["announcements"] as const,
  /** 自分宛てのお知らせ (#526)。既読にしたら all でまとめて取り直す */
  userNotifications: {
    all: ["user-notifications"] as const,
    list: ["user-notifications", "list"] as const,
    unreadCount: ["user-notifications", "unread-count"] as const,
  },
  /** 管理コンソール。通常画面とは別のエンドポイントなので、キャッシュも別に持つ */
  admin: {
    /** お知らせの一覧 (#502) */
    announcements: ["admin", "announcements"] as const,
    guild: (guildId: string) => ["admin", "guild", guildId] as const,
    /** SQL コンソールの実行履歴 (監査ログ) */
    sqlHistory: ["admin", "sql", "history"] as const,
    /** Bot の参加ギルドと guilds テーブルの差分 (#37) */
    syncCheck: ["admin", "guilds", "sync-check"] as const,
    /** あるユーザーのセッション一覧 (#37) */
    userSessions: (userId: string) =>
      ["admin", "user", userId, "sessions"] as const,
    events: {
      all: (guildId: string) => ["admin", "events", guildId] as const,
      range: (guildId: string, start: string, end: string) =>
        ["admin", "events", guildId, { start, end }] as const,
      // 通常画面 (/dashboard/[id]) と横断カレンダー (#98) の一覧を古いままにしない
      onChanged: (guildId: string) => [
        ["events", guildId],
        ["events", "joined"],
      ],
      // ギルド詳細の event_count と、通常画面の最初の予定の案内 (#377) を古いままにしない
      onCountChanged: (guildId: string) => [
        ["admin", "guild", guildId],
        ["guild", guildId, "event-summary"],
      ],
    },
  },
};

/**
 * 予定一覧のキー。通常画面 (`queryKeys.events`) と管理コンソール (`queryKeys.admin.events`) で同じ形。
 * キャッシュは分けているが DB 上は同じ予定なので、mutation 後はもう一方も無効化して
 * (同じ QueryClient のまま画面を行き来しても) 古い予定が出ないようにする
 */
export interface EventsQueryKeys {
  all: (guildId: string) => QueryKey;
  range: (guildId: string, start: string, end: string) => QueryKey;
  /** 予定が変わったとき (作成・更新・削除) に一覧と一緒に無効化するキー (もう一方の予定一覧) */
  onChanged?: (guildId: string) => QueryKey[];
  /** 予定の件数が変わったとき (作成・削除) にさらに無効化するキー (管理コンソールのギルド詳細など) */
  onCountChanged?: (guildId: string) => QueryKey[];
}
