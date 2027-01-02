// Rust API (api/) の入出力の型。api/src/models と api/src/routes の定義に対応する。
// 日時はすべてタイムゾーンなしの JST 文字列 ("2026-08-22T10:00:00")

export type NotificationUnit = "minutes" | "hours" | "days" | "weeks";

/** 予定開始の「num unit 前」に通知する */
export interface Notification {
  /**
   * 保存できるのは 1〜100 (`event-form.ts` の `NOTIFICATION_NUM_MIN` / `NOTIFICATION_NUM_MAX`、
   * api の `models/notifications.rs` の同名の定数と同じ値)。旧版で作られた予定には範囲外の値が
   * 残っていることがあり、取得では返ってくる。更新で同じ通知を送り直すのは api が許す (#46)
   */
  num: number;
  unit: NotificationUnit;
}

export type NotificationMention =
  | { type: "everyone" }
  | { type: "role" | "user"; id: string };

export type RecurrenceEnding =
  | { type: "never" }
  | { type: "until"; date: string }
  | { type: "count"; count: number };
export type RecurrenceRule =
  | { frequency: "none" }
  | { frequency: "daily"; end: RecurrenceEnding }
  | { frequency: "yearly"; end: RecurrenceEnding }
  | {
      frequency: "weekly";
      weekdays: number[];
      end: RecurrenceEnding;
    }
  | { frequency: "biweekly"; weekdays: number[]; end: RecurrenceEnding }
  /** 日付 1〜31 を複数指定できる */
  | { frequency: "monthly_date"; days: number[]; end: RecurrenceEnding }
  /** 週の順番 (第1〜第5) と曜日の全組合せで開催する */
  | {
      frequency: "monthly_weekday";
      nths: number[];
      weekdays: number[];
      end: RecurrenceEnding;
    };
export type ChangeScope = "this" | "future";
export interface RecurrenceInfo {
  series_id: number;
  original_start_at: string;
  is_exception: boolean;
  rule: RecurrenceRule;
  version: number;
}

/** Discord スケジュールイベントの開催場所種別 (#325) */
export type DiscordEventEntityType = "external" | "voice" | "stage";

export interface ApiEvent {
  recurrence?: RecurrenceInfo | null;
  id: number;
  guild_id: string;
  name: string;
  description: string | null;
  location: string | null;
  notifications: Notification[];
  notification_mentions?: NotificationMention[];
  /** #RRGGBB */
  color: string;
  is_all_day: boolean;
  start_at: string;
  end_at: string;
  created_at: string;
  created_by: string | null;
  updated_by: string | null;
  updated_at: string | null;
  /** 連携している Discord スケジュールイベントの ID。未連携なら null */
  discord_scheduled_event_id: string | null;
  /** 連携している Discord スケジュールイベントの開催場所種別 (#325)。未連携なら null */
  discord_scheduled_event_entity_type?: DiscordEventEntityType | null;
  /** 連携している Discord スケジュールイベントの開催チャンネル ID (#325)。外部または未連携なら null */
  discord_scheduled_event_channel_id?: string | null;
}

/** 予定検索 (#488) の範囲。開始日時が現在より後か前かで分ける */
export type EventSearchScope = "future" | "past" | "all";

/** 予定検索 (#488) のキーワードの最大文字数 (api の `events::SEARCH_KEYWORD_MAX_CHARS`。超えると 400) */
export const EVENT_SEARCH_KEYWORD_MAX_CHARS = 100;

/** 予定検索 (#488) の結果 (`GET /events/{guild_id}/search`) */
export interface EventSearchResult {
  /** 過去は新しい順、それ以外は開始日時順 */
  events: ApiEvent[];
  /** 上限 (100 件) を超えて切り詰めたか */
  truncated: boolean;
}

/**
 * 変更履歴 (#165) に残る予定のスナップショット。api / bot が SQL で組み立てる
 * (`shared/event_history.rs`)。日時は予定と同じ JST naive
 */
export interface EventSnapshot {
  name: string;
  location: string | null;
  color: string;
  is_all_day: boolean;
  start_at: string;
  end_at: string;
  notifications: Notification[];
  notification_mentions: NotificationMention[];
  /** Discord のスケジュールイベントと連携しているか (#94) */
  discord_linked: boolean;
  /** Discord スケジュールイベントの開催場所種別 (#325) */
  discord_entity_type?: DiscordEventEntityType | null;
  /** Discord スケジュールイベントの開催チャンネル ID (#325) */
  discord_channel_id?: string | null;
  /** 所属する繰り返しの条件 (単発なら null)。回数で終わる条件は回数を含まない */
  recurrence: unknown;
  /**
   * 更新の after にだけ入る「説明が変わったか」。履歴はメンバー全員が読めるので、
   * 説明は本文もハッシュも返さない
   */
  description_changed?: boolean;
}

/** 予定の変更履歴 1 件 (`GET /events/{guild_id}/{event_id}/history`、新しい順) */
export interface EventHistoryEntry {
  id: number;
  event_id: number;
  /** 操作した Discord ユーザー。利用者以外の操作なら null */
  actor_discord_user_id: string | null;
  /** 操作者の表示ラベル (API トークン名など)。無ければ null */
  actor_label: string | null;
  source: "web" | "bot" | "admin" | "mcp" | "api_token";
  action: "create" | "update" | "delete" | "restore";
  /** create では null */
  before: EventSnapshot | null;
  /** delete では null */
  after: EventSnapshot | null;
  /** RFC 3339 (UTC)。予定の日時と違いタイムゾーン付き */
  created_at: string;
}

/** ゴミ箱の予定 (#159。`GET /events/{guild_id}/trash`、削除した日時の新しい順) */
export interface TrashedEvent {
  id: number;
  name: string;
  is_all_day: boolean;
  /** タイムゾーンなしの JST */
  start_at: string;
  end_at: string;
  /** 削除した日時 (タイムゾーンなしの JST) */
  deleted_at: string;
  /** 削除した人の Discord ユーザー ID */
  deleted_by: string | null;
  /** この日時 (タイムゾーンなしの JST) を過ぎると自動で完全に削除される */
  expires_at: string;
}

/** ゴミ箱の一覧の 1 ページ */
export interface TrashPage {
  events: TrashedEvent[];
  /** 続きがあるときだけ入る。`cursor` に渡すと次のページが返る */
  next_cursor: string | null;
}

/** 予定の作成・更新リクエスト (更新は全フィールド置き換え) */
export interface ApiEventInput {
  recurrence_rule?: RecurrenceRule;
  scope?: ChangeScope;
  expected_series_version?: number;
  name: string;
  description?: string | null;
  location?: string | null;
  notifications: Notification[];
  notification_mentions?: NotificationMention[];
  color: string;
  is_all_day: boolean;
  start_at: string;
  end_at: string;
  /**
   * Discord のスケジュールイベントとしても作成・同期する (#94)。
   * api 側は省略も受け付ける (更新では現在の連携状態を保持) が、web は常に明示して送る
   */
  discord_scheduled_event: boolean;
  /**
   * Discord スケジュールイベントの開催チャンネル ID (#325)。
   * 外部イベント (場所を入力) または未連携時は null
   */
  discord_scheduled_event_channel_id?: string | null;
}

/** ICS から正規化された、一括取り込み専用の予定入力 */
export interface ImportEventInput {
  name: string;
  description: string | null;
  color: string;
  is_all_day: boolean;
  start_at: string;
  end_at: string;
  recurrence_rule?: RecurrenceRule;
}

export interface ImportPreviewItem {
  /** ICS ファイル内の VEVENT の位置 (1 始まり) */
  source_index: number;
  event: ImportEventInput;
  truncated_fields: ("name" | "description")[];
  estimated_occurrences: number;
  duplicate: boolean;
}

export interface ImportSkipped {
  reason:
    | "invalid_event"
    | "recurrence_exceptions"
    | "cancelled"
    | "unsupported_recurrence"
    | "missing_title"
    | "invalid_date"
    | "unknown_timezone";
  count: number;
}

export interface ImportPreview {
  items: ImportPreviewItem[];
  total_count: number;
  matched_count: number;
  available_start_date: string | null;
  available_end_date: string | null;
  skipped: ImportSkipped[];
  over_event_limit: boolean;
  estimated_occurrences: number;
  over_occurrence_limit: boolean;
}

/** 横断カレンダー (#98) で一度に問い合わせられるサーバー数 (api の `events::JOINED_MAX_IDS`。超えると 400) */
export const JOINED_EVENTS_MAX_GUILDS = 200;

export interface Guild {
  guild_id: string;
  name: string;
  avatar_url: string | null;
  locale: string;
}

/** GET /guilds/{id}/event-summary (#377) */
export interface GuildEventSummary {
  /** 予定 (単発・繰り返し。ゴミ箱を含む) が 1 件でもあるか */
  has_events: boolean;
}

export interface GuildRole {
  mentionable?: boolean;
  id: string;
  name: string;
  color: number;
  position: number;
}

export interface GuildConfig {
  locale: string;
  guild_id: string;
  /** true なら予定の作成・更新・削除に管理権限または編集ロールが必要 */
  restricted: boolean;
  editor_role_ids: string[];
  /** 予定の開始時刻に通知するか (#181)。false なら事前通知だけが届く */
  notify_at_start: boolean;
  /**
   * 終日予定の通知時刻 (JST の "HH:mm"、#548)。当日の通知はこの時刻、「1日前」は前日のこの時刻に届く。
   * 既定は "00:00"
   */
  all_day_notification_time: string;
  /** 予定を新規作成するときの事前通知の初期値 (#181)。最大 NOTIFICATIONS_MAX 件 */
  default_notifications: Notification[];
  /**
   * 通知先チャンネルの ID (`/init` またはサーバー設定で設定)。サーバー管理権限を持つ人にだけ返り、
   * それ以外は設定済みでも null (本人に見えないチャンネルの ID を知らせないため)
   */
  notification_channel_id: string | null;
  /** 通知先チャンネルが設定されているか。false なら通知は届かない */
  notification_channel_configured: boolean;
  /**
   * 日程調整の投稿先チャンネルの ID (#478)。null なら予定の通知先と同じ。
   * notification_channel_id と同じく、サーバー管理権限を持つ人にだけ返る
   */
  poll_channel_id: string | null;
  /** 日程調整の投稿先が通知先とは別に設定されているか (ID が伏せられていても分かるように) */
  poll_channel_configured: boolean;
}

/**
 * サーバー設定の更新 (`PUT /guilds/{guild_id}/config`、api の `GuildConfigInput`)。
 * 省略した項目は変更しない。通知先は Bot が投稿できるチャンネルでないと 400 になる
 */
export interface GuildConfigInput {
  locale?: "ja" | "en";
  restricted?: boolean;
  editor_role_ids?: string[];
  notify_at_start?: boolean;
  /** 終日予定の通知時刻 (JST の "HH:mm"、#548) */
  all_day_notification_time?: string;
  default_notifications?: Notification[];
  notification_channel_id?: string;
  /** 日程調整の投稿先 (#478)。null で予定の通知先と同じに戻す */
  poll_channel_id?: string | null;
}

/** 通知の投稿に必要な権限 (api の `NotificationPermission`)。表示名は `lib/channel-permissions.ts` */
export type NotificationPermission =
  | "view_channel"
  | "send_messages"
  | "embed_links";

/**
 * 通知先に選べるチャンネル (`GET /guilds/{guild_id}/channels`、api の `GuildChannel`、#181)。
 * テキスト / アナウンスチャンネルだけで、Discord の表示順に並ぶ
 */
export interface GuildChannel {
  id: string;
  name: string;
  /** 所属するカテゴリの名前。無ければ null */
  category: string | null;
  /** Bot がこのチャンネルに通知を投稿できるか。false なら通知先にできない */
  can_post: boolean;
  /** can_post が false のときに足りない権限 */
  missing_permissions: NotificationPermission[];
}

export type EventChannelKind = "voice" | "stage";

export type EventChannelPermission =
  | "view_channel"
  | "connect"
  | "create_events"
  | "manage_channels"
  | "mute_members"
  | "move_members";

/**
 * Discord イベントの開催場所に選べるチャンネル (`GET /guilds/{guild_id}/event-channels`、#325)。
 * ボイス / ステージチャンネルのうち呼び出し元に見えるものだけで、Discord の表示順に並ぶ
 */
export interface EventChannel {
  id: string;
  name: string;
  kind: EventChannelKind;
  category: string | null;
  /** Bot と操作者の両方がこのチャンネルでイベントを作成できるか */
  can_create_event: boolean;
  /** Bot に足りない権限 */
  bot_missing_permissions: EventChannelPermission[];
  /** 操作者本人に足りない権限 */
  user_missing_permissions: EventChannelPermission[];
}

/**
 * 発行済みの iCal フィード (#95。api の `feed_tokens::FeedToken`)。
 * URL は web が自分のオリジンと token から組み立てる (`lib/feed-url.ts`)。
 * `GET /guilds/{guild_id}/feed` は未発行なら null を返す
 */
export interface GuildFeed {
  guild_id: string;
  /** `/feeds/<token>.ics` のパスに入る 64 文字の 16 進。知っている人は誰でも予定を読める */
  token: string;
  /** 発行日時 (JST) */
  created_at: string;
  /** 発行した Discord ユーザー ID */
  created_by: string;
}

/** 外部 ICS 購読。URL は管理権限があるメンバーだけに返る。 */
export interface ExternalCalendar {
  id: number;
  name: string;
  color: string;
  url: string | null;
  created_by: string;
  created_at: string;
  last_fetched_at: string | null;
  last_error: string | null;
}

export interface ExternalCalendarInput {
  url: string;
  name: string;
  color: string;
}

export interface ExternalEvent {
  id: string;
  calendar_id: number;
  name: string;
  description: string | null;
  is_all_day: boolean;
  start_at: string;
  end_at: string;
}

export interface ExternalCalendarResult {
  calendar: ExternalCalendar;
  events: ExternalEvent[];
  warning: string | null;
}

/** GET /admin/me。ADMIN_DISCORD_USER_IDS に含まれるユーザーだけ 200 (それ以外は 403) */
export interface AdminMe {
  /** Better Auth の user.id */
  user_id: string;
  name: string;
  /** 連携済み Discord アカウントのユーザー ID (Snowflake、文字列) */
  discord_user_id: string;
}

/**
 * GET /admin/guilds の 1 行 (guilds + guild_config + event_settings + 予定数)。
 * Bot が退出すると guilds の行は消えるが予定や設定は残るので、そういうギルドも含まれる
 * (name などが null、registered が false)
 */
export interface AdminGuild {
  guild_id: string;
  /** guilds の名前。退出済みで行が消えていれば null */
  name: string | null;
  avatar_url: string | null;
  locale: string | null;
  /** guilds に行があるか (Bot が参加中として登録しているか) */
  registered: boolean;
  /** guild_config.restricted (行が無ければ false) */
  restricted: boolean;
  /** /init で設定した通知先チャンネル ID。未設定なら null */
  channel_id: string | null;
  /** 予定の総数 */
  event_count: number;
}

/** GET /admin/guilds の page の上限 (api の `admin_guilds::MAX_PAGE` と同じ。超えると 400) */
export const ADMIN_GUILDS_MAX_PAGE = 1_000_000;

export interface AdminGuildPage {
  items: AdminGuild[];
  /** 検索条件に一致する総件数 */
  total: number;
  /** 1 始まり */
  page: number;
  page_size: number;
}

/** GET /admin/guilds/{guild_id}。Bot の参加状況は Discord API に聞けなかったとき null */
export interface AdminGuildDetail extends AdminGuild {
  bot_joined: boolean | null;
}

/** POST /admin/sql の 1 カラム */
export interface SqlColumn {
  name: string;
  /** Postgres の型名 (INT4 / TEXT / TIMESTAMPTZ など) */
  type: string;
}

/** POST /admin/sql の結果。値は Postgres のテキスト表現 (psql と同じ)、NULL は null */
export interface SqlResult {
  columns: SqlColumn[];
  rows: (string | null)[][];
  row_count: number;
  /** ADMIN_SQL_MAX_ROWS 行か合計サイズ (4 MiB) を超えたので打ち切った */
  truncated: boolean;
  duration_ms: number;
}

/** SQL コンソールが 1 回で返す最大行数 (api の `admin_sql::MAX_ROWS`) */
export const ADMIN_SQL_MAX_ROWS = 500;
/** SQL の長さの上限 (文字数。api の `admin_sql::MAX_SQL_CHARS`、超えると 400) */
export const ADMIN_SQL_MAX_CHARS = 10_000;
/** 1 文の実行時間の上限 (秒。api の `admin_sql::STATEMENT_TIMEOUT`) */
export const ADMIN_SQL_TIMEOUT_SECONDS = 10;
/** 1 セルの文字数の上限 (api の `admin_sql::MAX_CELL_CHARS`。超えた分は切り詰めて末尾に印が付く) */
export const ADMIN_SQL_MAX_CELL_CHARS = 4_000;

/** GET /admin/sql/history の 1 件 (監査ログの sql.select から組み立てたもの) */
export interface SqlHistoryEntry {
  id: number;
  actor_discord_user_id: string;
  /** 実行した SQL。文字列リテラルは '…' に、コメントは除いて保存されている (貼り付けた秘密値を残さないため) */
  sql: string;
  row_count: number | null;
  truncated: boolean | null;
  duration_ms: number | null;
  /** 失敗・拒否時のメッセージ */
  error: string | null;
  /** ISO 8601 (UTC) */
  created_at: string;
}

// 稼働状況・ユーザー / セッション・監査ログ (#37。api/src/routes/admin_status.rs, admin_users.rs, admin_audit.rs)

/** GET /admin/stats の件数 */
export interface AdminCounts {
  /** guilds テーブルの行数 (Bot が参加中として登録しているギルド) */
  guilds: number;
  /** 予定・設定も含めて DB に痕跡があるギルドの数 (退出済みを含む) */
  known_guilds: number;
  /** known_guilds - guilds (退出済みでデータだけ残っているギルド) */
  left_guilds: number;
  events: number;
  /** まだ終わっていない予定 */
  upcoming_events: number;
  users: number;
  /** 期限内のセッション数 (期限切れは api が 1 時間おきに消す、#44) */
  active_sessions: number;
}

/** 直近に guilds へ登録されたギルド */
export interface AdminRecentGuild {
  guild_id: string;
  name: string;
  avatar_url: string | null;
}

/** guilds に行が無いのにデータが残っているギルド (退出の痕跡) */
export interface AdminLeftGuild {
  guild_id: string;
  event_count: number;
  /** 残っている予定のうち最後に作られたもの (JST)。予定が無ければ null */
  last_event_created_at: string | null;
}

/** GET /admin/stats */
export interface AdminStats {
  counts: AdminCounts;
  /** 今日 (JST) 発火する通知の数 */
  notifications_today: number;
  /** 集計の基準にした今日の 0 時 (JST) */
  day_start: string;
  recent_guilds: AdminRecentGuild[];
  left_guilds: AdminLeftGuild[];
}

/** api の実行ファイルに埋め込まれたビルド情報 (未指定なら null) */
export interface AdminBuildInfo {
  version: string;
  git_sha: string | null;
  image_tag: string | null;
  debug: boolean;
}

/** _sqlx_migrations の 1 行 */
export interface AdminAppliedMigration {
  version: number;
  description: string;
  /** ISO 8601 (UTC) */
  installed_on: string;
  success: boolean;
  execution_time_ms: number;
}

export interface AdminPendingMigration {
  version: number;
  description: string;
}

/** マイグレーションの適用状況 */
export interface AdminMigrationStatus {
  applied_count: number;
  latest: AdminAppliedMigration | null;
  /** まだ適用されていない版 (通常は空) */
  pending: AdminPendingMigration[];
  /** success = false のまま残っている版 */
  failed: number[];
  /** 適用済みファイルを書き換えた版 (AGENTS.md の P0 に反する) */
  checksum_mismatch: number[];
  /** DB にはあるが今の api には無い版 */
  unknown: number[];
  table_missing: boolean;
}

export interface AdminDatabaseStatus {
  reachable: boolean;
  latency_ms: number | null;
  server_version: string | null;
  /** 繋がらなかったときの理由 */
  error: string | null;
  pool_connections: number;
  pool_idle: number;
}

/** GET /admin/status */
export interface AdminStatus {
  build: AdminBuildInfo;
  /** ISO 8601 (UTC) */
  started_at: string;
  uptime_seconds: number;
  database: AdminDatabaseStatus;
  /** DB に繋がらなければ null */
  migrations: AdminMigrationStatus | null;
  migrations_ok: boolean;
}

/** GET /admin/guilds/sync-check の差分の 1 件 */
export interface AdminSyncGuild {
  guild_id: string;
  name: string | null;
}

export interface AdminNameMismatch {
  guild_id: string;
  db_name: string;
  discord_name: string;
}

/** GET /admin/guilds/sync-check。一覧は種類ごとに ADMIN_SYNC_LIST_LIMIT 件まで (件数は *_count) */
export interface AdminGuildSyncCheck {
  discord_count: number;
  db_count: number;
  only_in_db: AdminSyncGuild[];
  only_in_db_count: number;
  only_in_discord: AdminSyncGuild[];
  only_in_discord_count: number;
  name_mismatch: AdminNameMismatch[];
  name_mismatch_count: number;
}

/** 差分検出が一覧で返す件数の上限 (api の `admin_status::SYNC_LIST_LIMIT`) */
export const ADMIN_SYNC_LIST_LIMIT = 200;

/** GET /admin/users の 1 行。トークン類は含まない */
export interface AdminUserSummary {
  /** Better Auth の user.id */
  id: string;
  name: string;
  email: string;
  image: string | null;
  /** ISO 8601 (UTC) */
  created_at: string;
  /** 連携済み Discord アカウントのユーザー ID (Snowflake、文字列) */
  discord_user_id: string | null;
  /** 期限内のセッション数 */
  active_sessions: number;
  /** 最後に使った日 (JST、`2026-11-14`。利用の記録 #81 から)。記録が無ければ null */
  last_active_on: string | null;
}

export interface AdminUserPage {
  items: AdminUserSummary[];
  total: number;
  /** 1 始まり */
  page: number;
  page_size: number;
}

/** GET /admin/users の page の上限 (api の `admin_users::MAX_PAGE`) */
export const ADMIN_USERS_MAX_PAGE = 1_000_000;
/** 1 ユーザーについて返すセッションの上限 (api の `admin_users::SESSION_LIMIT`) */
export const ADMIN_USER_SESSION_LIMIT = 100;

/** GET /admin/users/{id}/sessions の 1 件。**セッショントークンは含まれない** */
export interface AdminSession {
  /** session.id (認証に使う token とは別の値) */
  id: string;
  created_at: string;
  updated_at: string;
  expires_at: string;
  ip_address: string | null;
  user_agent: string | null;
  expired: boolean;
}

/** 監査ログ 1 件 (admin_audit_logs) */
export interface AdminAuditLog {
  id: number;
  actor_user_id: string;
  actor_discord_user_id: string;
  /** event.update / guild_config.update / sql.select / user.revoke_sessions など */
  action: string;
  target_type: string | null;
  target_id: string | null;
  before: unknown | null;
  after: unknown | null;
  detail: unknown | null;
  /** ISO 8601 (UTC) */
  created_at: string;
}

export interface AdminAuditLogPage {
  items: AdminAuditLog[];
  total: number;
  page: number;
  page_size: number;
  /** 記録されている操作の種類 (絞り込みの選択肢) */
  actions: string[];
}

/** GET /admin/audit-logs の page の上限 (api の `admin_audit::MAX_PAGE`) */
export const ADMIN_AUDIT_LOGS_MAX_PAGE = 1_000_000;

/** 全予定削除で監査ログに残す予定のスナップショット上限 (api の `admin_ops::DELETE_SNAPSHOT_LIMIT`)。超えた分は件数だけ残る */
export const ADMIN_DELETE_SNAPSHOT_LIMIT = 200;

/** 利用者向けのお知らせの種類 (#502)。バナーの色とラベルが変わる */
export type AnnouncementKind = "info" | "maintenance" | "incident";

/**
 * 表示中のお知らせ (`GET /announcements`、api の `PublicAnnouncement`)。ログイン不要で返る。
 * 日時は UTC の ISO 8601。閉じた記録は `id` と `revision` の組でブラウザに持つ
 */
export interface PublicAnnouncement {
  id: number;
  kind: AnnouncementKind;
  body: string;
  /** 英語表示のときの本文。無ければ日本語の本文を出す */
  body_en: string | null;
  /** 「詳しく見る」のリンク先 (http(s) の URL か / から始まるサイト内のパス) */
  link_url: string | null;
  starts_at: string;
  /** null なら終了日時なし */
  ends_at: string | null;
  /** false なら閉じるボタンを出さない */
  dismissible: boolean;
  /** 「閉じた人にも出し直す」編集で増える */
  revision: number;
}

/** 管理コンソールのお知らせ (`/admin/announcements`、api の `Announcement`) */
export interface AdminAnnouncement extends PublicAnnouncement {
  /** 作成した管理者の Discord ユーザー ID */
  created_by: string;
  created_at: string;
  updated_at: string;
}

/** お知らせの作成・更新の入力 (api の `AnnouncementInput`) */
export interface AnnouncementInput {
  kind: AnnouncementKind;
  body: string;
  body_en: string | null;
  link_url: string | null;
  /** RFC 3339 (JST で入力して `+09:00` 付きで送る) */
  starts_at: string;
  ends_at: string | null;
  dismissible: boolean;
  /** 更新のときだけ使う。true なら閉じた人にももう一度表示する */
  reshow: boolean;
}

/** お知らせの本文の最大文字数 (日本語・英語それぞれ。api の `announcements::BODY_MAX_CHARS`) */
export const ANNOUNCEMENT_BODY_MAX_CHARS = 200;

/** お知らせのリンク先 URL の最大文字数 (api の `announcements::LINK_URL_MAX_CHARS`) */
export const ANNOUNCEMENT_LINK_URL_MAX_CHARS = 500;

/** 管理コンソールのお知らせ一覧の件数 (api の `announcements::ADMIN_LIST_LIMIT`) */
export const ADMIN_ANNOUNCEMENTS_LIMIT = 200;

/** POST /admin/ops/* の結果 */
export interface OpsResult {
  deleted: number;
}

export interface MyPermissions {
  user_id: string;
  permissions: string;
  administrator: boolean;
  manage_guild: boolean;
  manage_messages: boolean;
  manage_roles: boolean;
  /** 上記 4 つのいずれか */
  can_manage_server: boolean;
  can_edit_events: boolean;
  /**
   * このユーザー自身が Discord の「イベントの作成」権限を持つか (#94)。
   * 連携は Bot が代行するので、これが false のユーザーは予定を新たに連携させられない
   */
  create_events: boolean;
  /**
   * Bot 自身が「イベントの作成」権限を持つか (#94)。
   * 予定ダイアログの「Discord のイベントとしても作成する」の出し分けに使う
   */
  bot_create_events: boolean;
}

// 分析情報 (#79。api/src/routes/admin_analytics.rs, api/src/models/admin_analytics.rs)
// 指標の定義と精度の限界は api 側のモジュールコメントに書いてある

/** ある期間の件数と、その直前の同じ長さの期間との比較 */
export interface AdminTrend {
  current: number;
  previous: number;
  /** current - previous */
  delta: number;
  /** 増減率 (%)。previous が 0 なら計算できないので null */
  change_percent: number | null;
}

/**
 * アクティブユーザー (#81)。利用の記録 (1 人 1 日 1 行) から数え、JST の日付で区切る。
 * セッションからの推定は期限切れセッションの定期削除 (#44) で使えなくなったので廃止した (#398)
 */
export interface AdminActiveUsers {
  /** 記録が始まった日 (`2026-08-28`)。まだ 1 行も無ければ null */
  since: string | null;
  /** 今日 (まだ途中)。前は昨日 */
  daily: AdminTrend;
  /** 今日までの 7 日間。前はその前の 7 日間 */
  weekly: AdminTrend;
  /** 今日までの 30 日間。前はその前の 30 日間 */
  monthly: AdminTrend;
  /**
   * DAU/MAU 比 (0〜1)。昨日までの 30 日間の日ごとの利用者数の平均 ÷ 同じ期間の利用者数。
   * 利用が無い、または記録の開始がその期間の途中なら null
   */
  stickiness: number | null;
}

/** 日別の 1 点。date は JST の日付 (`2026-08-25`) */
export interface AdminDailyPoint {
  date: string;
  events: number;
  new_users: number;
  /** その日に使った利用者 (#81)。記録開始前の日は 0 */
  active_users: number;
}

/** 月別の 1 点。month は JST の月初 (`2026-08-01`) */
export interface AdminMonthlyPoint {
  month: string;
  /** その暦月に 1 回でも使った利用者 (#81)。記録開始前の月は 0、記録開始の月は途中から */
  active_users: number;
  new_users: number;
  events: number;
}

/** 予定の作成元ごとの件数 (event_history の create) */
export interface AdminCreationSource {
  /** `web` (iCalendar の取り込みを含む) / `bot` / `admin` / `mcp` */
  source: string;
  count: number;
}

/** 登録月 1 つぶんの新規ユーザーの定着 (#398)。定義は api/src/models/user_retention.rs */
export interface AdminUserRetentionCohort {
  /** 登録月 (JST の月初、`2026-10-01`) */
  month: string;
  users: number;
  /** 登録から 7 日が過ぎ切った人の数 (分母) */
  week_eligible: number;
  /** そのうち登録の翌日〜7 日目に使った人 */
  week_returned: number;
  /** 登録から 30 日が過ぎ切った人の数 (分母) */
  month_eligible: number;
  /** そのうち登録の 8〜30 日目に使った人 */
  month_returned: number;
  /** 直近 N 日に使っている人 (分母は users) */
  active: number;
}

export interface AdminUserRetention {
  /** 利用の記録が始まった日。これより前に登録した人は数えない。記録が無ければ null */
  since: string | null;
  /** 登録月の新しい順 */
  cohorts: AdminUserRetentionCohort[];
}

/** 予定の作成数 */
export interface AdminEventCreation {
  last_day: AdminTrend;
  last_week: AdminTrend;
  last_month: AdminTrend;
  /** 今 DB にある予定の総数 (削除されたものは含まれない) */
  total: number;
}

/** 予定の内訳と設定の行き渡り具合 */
export interface AdminAnalyticsBreakdown {
  all_day_events: number;
  /**
   * 開始時刻の通知に追加で通知が飛ぶ予定の数。
   * 解釈できない旧データの設定と、発火時刻が重なる設定 (Bot が 1 回にまとめる) は含めない
   */
  events_with_notifications: number;
  /** 予定 1 件あたりの追加の通知数の平均 */
  notifications_per_event: number;
  /**
   * 参加中のギルドのうち、通知先チャンネルに形式として正しい ID を設定しているものの数。
   * チャンネルの存在や Bot の送信権限までは確認していない
   */
  guilds_with_channel: number;
  restricted_guilds: number;
}

/** 予定の作成数が多いギルド */
export interface AdminTopGuild {
  guild_id: string;
  /** guilds にある名前。退出済みで行が無ければ null */
  name: string | null;
  avatar_url: string | null;
  event_count: number;
}

export interface AdminGuildActivity {
  /** 直近 N 日に予定が作られた参加中のギルドの数 (割合の分子。退出済みは含まない) */
  active_guilds: number;
  /** 直近 N 日に予定が作られたが guilds に行が無いギルドの数 (退出済みの残骸) */
  active_left_guilds: number;
  /** guilds テーブルの行数 (割合の分母) */
  joined_guilds: number;
  /** 退出済みも含む */
  top_guilds: AdminTopGuild[];
}

/** 導入月 1 つぶんの定着状況 (#375)。定義は api/src/models/guild_retention.rs */
export interface AdminRetentionCohort {
  /** 導入月 (JST の月初、`2026-10-01`) */
  month: string;
  /** その月に導入し、今も参加しているサーバーの数 */
  guilds: number;
  /** 導入から 7 日が経ったサーバーの数 (7 日以内の割合の分母) */
  week_eligible: number;
  /** そのうち導入から 7 日以内に予定が作られた数 */
  week_created: number;
  /** 導入から 30 日が経ったサーバーの数 (30 日以内の割合の分母) */
  month_eligible: number;
  /** そのうち導入から 30 日以内に予定が作られた数 */
  month_created: number;
  /** 直近 N 日にも予定が作られている数 (分母は guilds) */
  active: number;
}

export interface AdminGuildRetention {
  /** 導入月の新しい順 */
  cohorts: AdminRetentionCohort[];
  /** 導入日 (joined_at) が分からない参加中のサーバーの数 */
  unknown_joined: number;
  unknown_joined_active: number;
}

/** 招待リンクの導入元ごとのクリック数 (#374) */
export interface AdminInviteSourceClicks {
  /** 導入元 (`lp-hero` / `topgg` / `direct` / `other` など。api/src/models/invite_clicks.rs) */
  source: string;
  /** 直近 N 日 (今日を含む) */
  recent: number;
  /** その前の N 日 */
  previous: number;
  /** 記録を始めてからの合計 */
  total: number;
}

export interface AdminInviteClicks {
  /** 記録が始まった日 (JST)。まだ 1 件も無ければ null */
  since: string | null;
  /** 直近 N 日の多い順 */
  sources: AdminInviteSourceClicks[];
}

/** GET /admin/analytics */
export interface AdminAnalytics {
  /** 集計の基準にした日 (JST、`2026-08-25`)。推移の右端で、その日はまだ途中 */
  today: string;
  daily_days: number;
  monthly_months: number;
  /** 「アクティブ」「直近」の基準にした日数 */
  recent_days: number;
  /** 利用の記録から数えたアクティブユーザー (#81) */
  active_users: AdminActiveUsers;
  event_creation: AdminEventCreation;
  /** 直近 N 日に作られた予定の作成元ごとの件数 (多い順) */
  creation_sources: AdminCreationSource[];
  /** 登録月ごとの新規ユーザーの定着 (#398) */
  user_retention: AdminUserRetention;
  breakdown: AdminAnalyticsBreakdown;
  /** 導入月ごとの定着状況 (#375) */
  retention: AdminGuildRetention;
  guilds: AdminGuildActivity;
  /** 招待リンクの導入元ごとのクリック数 (#374) */
  invite_clicks: AdminInviteClicks;
  /** 古い順 */
  daily: AdminDailyPoint[];
  /** 古い順 */
  monthly: AdminMonthlyPoint[];
}

export type ApiErrorKind =
  | "unauthorized"
  | "forbidden"
  /** Bot の権限不足 (#94)。利用者自身の権限不足と違い、Bot の再招待で直る */
  | "bot_permission"
  | "not_found"
  | "bad_request"
  | "conflict"
  /** Discord への反映結果が不明で、運営が照合するまで変更できない (#568)。やり直しても通らない */
  | "discord_unresolved"
  | "rate_limited"
  | "too_many_requests"
  | "unavailable"
  | "discord_error"
  | "database_error"
  | "internal_error";

export interface ApiErrorBody {
  error: ApiErrorKind;
  message: string;
}

/** 発行済みの予定共有リンク。 */
export interface ShareLink {
  token: string;
}
/** 公開する項目のみ。日時は JST。 */
export interface SharedEvent {
  guild_id: string;
  guild_name: string;
  guild_avatar_url: string | null;
  name: string;
  description: string | null;
  location: string | null;
  is_all_day: boolean;
  start_at: string;
  end_at: string;
}

/** ギルド内の表示情報。退出したメンバーは ID のみ。 */
export interface MemberProfile {
  user_id: string;
  display_name: string | null;
  avatar_url: string | null;
}

/** 名前で探したメンバー (#545)。Bot は含まない */
export interface MemberCandidate {
  user_id: string;
  display_name: string;
  username: string;
  avatar_url: string | null;
}

export type PushScope = "all" | "created" | "off";
export interface PushDevice {
  id: number;
  device_name: string;
  created_at: string;
  last_sent_at: string | null;
  failure_count: number;
  disabled: boolean;
}
/** 現在の端末が本人の登録か。未登録と他人の登録は区別されない */
export interface PushDeviceStatus {
  registered: boolean;
}
export interface PushSettings {
  /** 予定の通知範囲 */
  scope: PushScope;
  /** 自分宛てのお知らせ (🔔、#526) を端末にも送るか。予定の通知範囲とは独立している */
  personal: boolean;
  subscriptions: PushDevice[];
}
export interface PushSubscriptionInput {
  locale?: "ja" | "en";
  endpoint: string;
  p256dh: string;
  auth: string;
  device_name: string;
}

/** Webhook の一覧には URL のパス・クエリ、署名用シークレットを含めない。 */
export interface GuildWebhook {
  id: string;
  url: string;
  kind: "json" | "discord";
  enabled: boolean;
  consecutive_failures: number;
  disabled_reason: string | null;
  created_by: string;
  created_at: string;
  deliveries: {
    delivery_id: string;
    kind: string;
    attempted_at: string;
    status: number | null;
    error: string | null;
  }[];
}

/** 予定に確定済みの添付。署名付きURLは別途取得する。 */
export interface EventAttachment {
  id: string;
  filename: string;
  size: number;
  content_type: string;
  created_at: string;
  /** Discord スケジュールイベントのカバー画像にしている添付か (#403。1 予定 1 枚) */
  discord_cover: boolean;
}
/** カバー画像の指定結果 (#403)。カバーの保存は Discord への反映の成否に関わらず確定している */
export interface CoverResult {
  attachments: EventAttachment[];
  discord: {
    /** synced = 反映済み、not_linked = 連携していない (次に連携したときに使う)、failed = 反映に失敗 */
    status: "synced" | "not_linked" | "failed";
    error: ApiErrorBody | null;
  };
}
export interface AttachmentLimits {
  enabled: boolean;
  file_max_bytes: number;
  event_max_files: number;
  guild_max_bytes: number;
  used_bytes: number;
}
export interface AttachmentUrl {
  url: string;
  headers: Record<string, string>;
  expires_at: string;
}
export interface AttachmentReservation {
  id: string;
  upload: AttachmentUrl;
}

/** JST のまとめ投稿設定。曜日は月曜=0〜日曜=6、時刻は HH:mm。 */
export interface GuildDigestSettings {
  daily_enabled: boolean;
  daily_time: string;
  weekly_enabled: boolean;
  weekly_day: number;
  weekly_time: string;
  skip_empty: boolean;
}

/** 日程調整の日時は予定と同じJST。終日の終了日は期間に含む。 */
export interface SchedulePoll {
  id: number;
  guild_id: string;
  title: string;
  description: string | null;
  created_by: string;
  deadline: string | null;
  status: "open" | "closed" | "confirmed";
  confirmed_event_id: number | null;
  version: number;
  created_at: string;
}
export interface PollOptionInput {
  id?: number;
  start_at: string;
  end_at: string;
  is_all_day: boolean;
}
export interface PollOption extends PollOptionInput {
  id: number;
  poll_id: number;
  position: number;
  yes: number;
  maybe: number;
  no: number;
}
export type PollAnswer = "yes" | "maybe" | "no";
export interface PollDetail extends SchedulePoll {
  options: PollOption[];
  votes: { option_id: number; user_id: string; answer: PollAnswer }[];
  /** 回答してほしい人 (#545)。`answered` は回答済みの候補の件数で、候補の件数より少なければ未回答 */
  invitees: { user_id: string; answered: number }[];
  /** 次に呼びかけられる時刻 (UTC)。今すぐ呼びかけられるなら null */
  next_reminder_at: string | null;
  current_user_id: string;
}
export interface PollInput {
  title: string;
  description: string | null;
  deadline: string | null;
  options: PollOptionInput[];
  /** 回答してほしい人の Discord ユーザー ID (#545)。省略すると今の指定のまま */
  invitee_ids?: string[];
  expected_version?: number;
}
/** 回答してほしい人の上限。api の INVITEES_MAX と揃える */
export const POLL_INVITEES_MAX = 10;
/** 未回答の人への呼びかけの結果 (#545) */
export type PollRemindStatus =
  | "sent"
  | "not_configured"
  | "closed"
  | "no_unanswered"
  | "too_soon"
  | "forbidden"
  | "channel_not_found"
  | "failed"
  | "unknown";
export type PollAnnouncement = "sent" | "not_configured" | "failed";

/** サーバー用 API トークン (#405) の権限スコープ */
export type GuildApiTokenScope = "create" | "write";

/** API トークンの直近の呼び出しログ */
export interface GuildApiTokenLog {
  id: number;
  method: string;
  action: string;
  event_id: number | null;
  external_id: string | null;
  status: number;
  error_kind: string | null;
  called_at: string;
}

/** サーバー用 API トークン (ハッシュ・平文は含まない) */
export interface GuildApiToken {
  id: string;
  name: string;
  token_prefix: string;
  scope: GuildApiTokenScope;
  expires_at: string | null;
  last_used_at: string | null;
  revoked_at: string | null;
  created_by: string;
  created_at: string;
  logs: GuildApiTokenLog[];
}

export interface CreateGuildApiTokenInput {
  name: string;
  scope: GuildApiTokenScope;
  expires_in_days: number | null;
}

/** 発行・ローテーション時に 1 回だけ返る平文トークン */
export interface IssuedGuildApiToken {
  id: string;
  name: string;
  token_prefix: string;
  scope: GuildApiTokenScope;
  expires_at: string | null;
  created_at: string;
  token: string;
}

/**
 * 自分宛てのお知らせ (#526、`GET /users/@me/notifications`、api の `UserNotification`)。
 * 表示文は `kind` と `params` から lib/user-notifications.ts で組み立てる
 */
export interface UserNotification {
  id: number;
  /** 種類。画面が古いままで知らない種類が届くこともあるので、文字列のまま受ける */
  kind: string;
  guild_id: string;
  /** Bot が抜けた直後などで分からないときは null */
  guild_name: string | null;
  /** 発生時点の内容。形は `kind` ごとに違う (`poll_confirmed` は PollConfirmedParams、`poll_deadline_passed` は PollDeadlinePassedParams) */
  params: Record<string, unknown>;
  /** 対象の予定。開けないとき (ゴミ箱にある・完全に削除された) と、予定のお知らせでないときは null */
  event: NotificationEvent | null;
  /** 対象の日程調整 (`poll_deadline_passed` だけ)。削除されていれば null */
  poll: NotificationPoll | null;
  /** RFC 3339 (UTC) */
  created_at: string;
  /** 既読にした日時 (UTC)。未読なら null */
  read_at: string | null;
}

/** お知らせから開ける予定 */
export interface NotificationEvent {
  id: number;
  /** **現在の**開始日時 (タイムゾーンなしの JST)。お知らせの後に動いていれば `params` の日時とは違う */
  start_at: string;
}

/** お知らせから開ける日程調整 */
export interface NotificationPoll {
  id: number;
  /** **現在**、日時が確定しているか */
  confirmed: boolean;
}

/** `poll_deadline_passed` (作成した日程調整が締切を過ぎた) の `params` */
export interface PollDeadlinePassedParams {
  poll_title: string;
}

/** `poll_confirmed` (回答した日程調整の日時が決まった) の `params`。日時はタイムゾーンなしの JST */
export interface PollConfirmedParams {
  poll_title: string;
  event_name: string;
  start_at: string;
  end_at: string;
  is_all_day: boolean;
}

/** 自分宛てのお知らせの 1 ページ (新しい順) */
export interface UserNotificationPage {
  notifications: UserNotification[];
  /** 続きがあるか。あれば最後の `id` を `before` に渡す */
  has_more: boolean;
}

/** 既読にする対象。`up_to` はその ID 以前をまとめて既読にする (その後に届いたものは未読のまま残る) */
export type ReadNotificationsInput = { ids: number[] } | { up_to: number };
