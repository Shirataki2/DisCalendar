// E2E テストで使う固定データ。Discord モック (discord-mock.ts)・DB の初期データ (seed.ts)・テスト本体で共有する。
// ID は Snowflake 風の 18 桁 (api の is_snowflake を通す値) で、本物の Discord には存在しない

/**
 * スクリーンショット撮影 (pnpm shot) のときだけ true。
 * LP や使い方に載せる画像に "E2E Admin Guild" のような名前を写さないよう、表示名だけ差し替える。
 * globalSetup (Discord モックの起動と seed) が読むので、撮影用のテストが動き出す前に決まっている
 */
const SCREENSHOT = process.env.E2E_SCREENSHOT === "1";

/** テストで使う名前と、撮影のときに代わりに見せる名前 */
function displayName(normal: string, forScreenshot: string): string {
  return SCREENSHOT ? forScreenshot : normal;
}

/** テストでログインしているユーザー (Better Auth の user + Discord アカウント) */
export const E2E_USER = {
  /** Better Auth の user.id */
  id: "e2e-user-1",
  name: displayName("E2E User", "user"),
  email: "e2e-user@example.com",
  /** Discord のユーザー ID (account.accountId、api の AuthUser.discord_user_id) */
  discordId: "100000000000000001",
  /** account.accessToken。web が Discord モックの /users/@me/guilds を呼ぶときの Bearer トークン */
  accessToken: "e2e-discord-user-access-token",
} as const;

/**
 * 管理コンソールのテスト (announcements.spec.ts) だけで使う管理者 (#502)。
 * api の ADMIN_DISCORD_USER_IDS にはこのユーザーだけを入れ、E2E_USER は管理者にしない
 * (管理者だとナビゲーションに管理コンソールが増え、他のテストの前提が変わるため)。
 * セッションは必要なテストが createAdminSession で作る
 */
export const E2E_ADMIN = {
  id: "e2e-admin-1",
  name: "E2E Admin",
  email: "e2e-admin@example.com",
  discordId: "100000000000000002",
} as const;

/** api が Discord モックを呼ぶときの Bot トークン (DISCORD_BOT_TOKEN) */
export const E2E_BOT_TOKEN = "e2e-discord-bot-token";

/** Discord の Activity (#350) の authorize で得たことにするコード。Discord モックの POST /oauth2/token だけが受け付ける */
export const E2E_ACTIVITY_CODE = "e2e-activity-code";

/** メールアドレスを登録していない Discord アカウント (#515)。DB には無く、ログイン時に作られる */
export const E2E_NO_EMAIL_USER = {
  discordId: "100000000000000515",
  accessToken: "e2e-no-email-access-token",
  activityCode: "e2e-no-email-activity-code",
};

/** Bot 自身の Discord ユーザー ID (`GET /users/@me`。api が Bot の権限計算に使う) */
export const E2E_BOT_USER_ID = "100000000000000050";

/** 名前で探せるメンバー (日程調整で回答してほしい人、#545)。Discord のモックだけが知っていて、ログインはしない */
export const E2E_MEMBER = {
  discordId: "100000000000000060",
  name: "回答 花子",
  username: "hanako",
};

/** botCreateEvents のギルドで Bot に付いているロール (「イベントの作成」を持つ) */
export const E2E_BOT_ROLE_ID = "300000000000000001";

/** userCreateEvents のギルドでテストユーザーに付いているロール (「イベントの作成」を持つ) */
export const E2E_USER_ROLE_ID = "300000000000000002";

/**
 * Bot 参加済みの全ギルドに共通で見えるチャンネル (Discord モックの `GET /guilds/{id}/channels`、#181)。
 * Bot の基本権限は @everyone ロールの「チャンネルを見る」だけなので、投稿できるかはチャンネルの
 * 権限上書き (permission_overwrites) で決まる:
 * - general / notices: @everyone に「メッセージを送信」「埋め込みリンク」を許可 → 通知先にできる
 * - staffOnly: @everyone の「チャンネルを見る」を禁止 → Bot が投稿できず、選択肢では無効
 * - voice (ボイス) と category (カテゴリ) は一覧に出ない
 */
export const E2E_CHANNELS = {
  general: { id: "400000000000000001", name: "general" },
  notices: { id: "400000000000000002", name: "予定の通知" },
  staffOnly: { id: "400000000000000003", name: "staff-only" },
  voice: { id: "400000000000000004", name: "雑談" },
  category: { id: "400000000000000005", name: "予定" },
  stage: { id: "400000000000000006", name: "発表会ステージ" },
  voiceNoPerm: { id: "400000000000000007", name: "制限ボイス" },
} as const;

/** テストに出てくるギルド (Discord モックの応答と guilds テーブルの行のもと) */
export interface E2EGuild {
  /** Discord のギルド ID (Snowflake。API 境界では必ず文字列) */
  id: string;
  name: string;
  /** Discord の /users/@me/guilds が返す permissions */
  permissions: string;
  /** テストユーザーがオーナーか */
  owner: boolean;
  /** Bot が参加しているか (guilds テーブルに行が入る) */
  botJoined: boolean;
  /** Bot 自身が「イベントの作成」権限を持つか (#94。Discord モックのロール応答に反映される) */
  botCreateEvents: boolean;
  /**
   * テストユーザー自身が「イベントの作成」権限を持つか (#94)。
   * オーナー (owner: true) は ADMINISTRATOR 扱いなのでこの値に関わらず持つ
   */
  userCreateEvents: boolean;
}

/**
 * テストが参照するギルド。
 * - admin: ユーザーがオーナー (can_manage_server) で Bot 参加済み。予定の CRUD とサーバー設定の切替に使う
 * - member: ユーザーは一般メンバー (権限なし) で Bot 参加済み、restricted 設定済み。非管理者の表示に使う
 * - invitable: ユーザーに「サーバー管理」権限があるが Bot 未参加。サーバー選択画面の「Bot を招待できるサーバー」に出る
 * - noEventsPerm: Bot 参加済みだが Bot に「イベントの作成」権限がない。Discord 連携 (#94) の無効化表示に使う
 * - noUserEventsPerm: Bot には権限があるが、ユーザー自身に「イベントの作成」権限がない (#94)
 * - reinvited: 「権限を再確認」(#122) 専用。テスト中に Bot の権限を付け替えるので、
 *   他のテストからは参照しない (api の権限キャッシュが変わったまま残るため)
 */
export const E2E_GUILDS = {
  polls: {
    id: "200000000000000010",
    name: "E2E Polls Guild",
    permissions: "8",
    owner: true,
    botJoined: true,
    botCreateEvents: true,
    userCreateEvents: true,
  },
  editorRoles: {
    id: "200000000000000009",
    name: displayName(
      "E2E Editor Roles Guild With A Very Long Name For Narrow Screens",
      "運営チーム",
    ),
    permissions: "1024",
    owner: false,
    botJoined: true,
    botCreateEvents: true,
    userCreateEvents: false,
  },
  admin: {
    id: "200000000000000001",
    name: displayName("E2E Admin Guild", "ゲーム部"),
    /** ADMINISTRATOR */
    permissions: "8",
    owner: true,
    botJoined: true,
    botCreateEvents: true,
    userCreateEvents: true,
  },
  member: {
    id: "200000000000000002",
    name: displayName("E2E Member Guild", "DisCalendar サポート"),
    /** VIEW_CHANNEL のみ */
    permissions: "1024",
    owner: false,
    botJoined: true,
    botCreateEvents: true,
    userCreateEvents: true,
  },
  invitable: {
    id: "200000000000000003",
    name: displayName("E2E Invitable Guild", "バンドサークル"),
    /** MANAGE_GUILD (canInviteBot が true になる) */
    permissions: "32",
    owner: false,
    botJoined: false,
    botCreateEvents: false,
    userCreateEvents: false,
  },
  noEventsPerm: {
    id: "200000000000000006",
    name: displayName("E2E No Events Guild", "写真部"),
    /** VIEW_CHANNEL のみ (restricted ではないので予定の編集はできる) */
    permissions: "1024",
    owner: false,
    botJoined: true,
    botCreateEvents: false,
    userCreateEvents: true,
  },
  noUserEventsPerm: {
    id: "200000000000000007",
    name: displayName("E2E No User Events Guild", "料理サークル"),
    /** VIEW_CHANNEL のみ (restricted ではないので予定の編集はできる) */
    permissions: "1024",
    owner: false,
    botJoined: true,
    botCreateEvents: true,
    userCreateEvents: false,
  },
  reinvited: {
    id: "200000000000000008",
    name: displayName("E2E Reinvite Guild", "映画部"),
    /** VIEW_CHANNEL のみ (restricted ではないので予定の編集はできる) */
    permissions: "1024",
    owner: false,
    botJoined: true,
    // 招待し直す前の状態から始める (テストの途中で setGuildEventPermissions が付ける)
    botCreateEvents: false,
    userCreateEvents: true,
  },
} satisfies Record<string, E2EGuild>;

/**
 * サーバー選択の画像を実際の使用感に近づけるため、撮影のときだけ一覧に足すギルド。
 * テストからは参照しない (テストの前提を増やさないため)
 */
const SCREENSHOT_GUILDS: E2EGuild[] = SCREENSHOT
  ? [
      {
        id: "200000000000000004",
        name: "研究室",
        permissions: "1024",
        owner: false,
        botJoined: true,
        botCreateEvents: true,
        userCreateEvents: true,
      },
      {
        id: "200000000000000005",
        name: "読書会",
        permissions: "32",
        owner: false,
        botJoined: false,
        botCreateEvents: false,
        userCreateEvents: false,
      },
    ]
  : [];

/** Discord モックが返し、seed が DB に入れるギルドの全体 */
export const E2E_ALL_GUILDS: E2EGuild[] = [
  ...Object.values(E2E_GUILDS).filter(
    (guild) =>
      !SCREENSHOT ||
      (guild.id !== E2E_GUILDS.editorRoles.id &&
        guild.id !== E2E_GUILDS.polls.id),
  ),
  ...SCREENSHOT_GUILDS,
];

/** member ギルドのオーナー (テストユーザーではない誰か) */
export const OTHER_OWNER_ID = "100000000000000099";

/** 編集ロールの権限と件数上限を検証する専用ロール。管理権限は付けない。 */
export const E2E_EDITOR_ROLES = Array.from({ length: 26 }, (_, i) => ({
  id: `3000000000000001${String(i).padStart(2, "0")}`,
  name: i === 0 ? "カレンダー運営" : `編集チーム ${i + 1}`,
  color: i === 0 ? 0x22c55e : 0x5865f2,
  position: 30 - i,
  managed: false,
  permissions: "0",
}));
export const E2E_MANAGER_ROLE_ID = "300000000000000099";
