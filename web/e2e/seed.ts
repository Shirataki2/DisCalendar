import { createHmac, randomBytes } from "node:crypto";
import { Pool } from "pg";
import {
  E2E_ADMIN,
  E2E_ALL_GUILDS,
  E2E_GUILDS,
  E2E_USER,
  type E2EGuild,
} from "./fixtures";

// E2E 用 DB の初期データ。Discord OAuth を通さずにログイン済みの状態を作るため、
// Better Auth のテーブル (user / account / session) に直接行を入れ、api が読む guilds / guild_config も用意する。
// テーブルは api (起動時のマイグレーション) と ensure-db.mjs (Better Auth) が作っている前提

/** Better Auth のセッション cookie 名 (baseURL が http なので `__Secure-` は付かない) */
export const SESSION_COOKIE_NAME = "better-auth.session_token";

/**
 * Better Auth (better-call の signCookieValue) と同じ形の署名付き cookie 値:
 * `encodeURIComponent("<token>.<base64(HMAC-SHA256(secret, token))>")`。
 * api/src/auth.rs はこの署名を検証してから session テーブルを引く
 */
export function signSessionCookie(token: string, secret: string): string {
  const signature = createHmac("sha256", secret).update(token).digest("base64");
  return encodeURIComponent(`${token}.${signature}`);
}

/** Playwright の storageState / addCookies に渡す形のセッション cookie */
export function sessionCookie(token: string, secret: string) {
  return {
    name: SESSION_COOKIE_NAME,
    value: signSessionCookie(token, secret),
    domain: "localhost",
    path: "/",
    expires: -1,
    httpOnly: true,
    secure: false,
    sameSite: "Lax" as const,
  };
}

/**
 * テストユーザーのセッションをもう 1 つ作ってトークンを返す
 * (ログアウトのテストなど、共有のセッションを壊したくないときに使う)
 */
export async function createExtraSession(databaseUrl: string): Promise<string> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    const token = randomBytes(32).toString("hex");
    await pool.query(
      `INSERT INTO "session" (id, "expiresAt", token, "createdAt", "updatedAt", "ipAddress", "userAgent", "userId")
       VALUES ($1, now() + interval '1 day', $2, now(), now(), NULL, 'playwright', $3)`,
      [`e2e-session-${token.slice(0, 8)}`, token, E2E_USER.id],
    );
    return token;
  } finally {
    await pool.end();
  }
}

/** 管理者 (E2E_ADMIN) のセッションを作ってトークンを返す (#502)。ユーザーと Discord 連携は seedDatabase が入れる */
export async function createAdminSession(databaseUrl: string): Promise<string> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    const token = randomBytes(32).toString("hex");
    await pool.query(
      `INSERT INTO "session" (id, "expiresAt", token, "createdAt", "updatedAt", "ipAddress", "userAgent", "userId")
       VALUES ($1, now() + interval '1 day', $2, now(), now(), NULL, 'playwright', $3)`,
      [`e2e-admin-session-${token.slice(0, 8)}`, token, E2E_ADMIN.id],
    );
    return token;
  } finally {
    await pool.end();
  }
}

/** 管理コンソールのテストで作ったお知らせを本文で消す (失敗して途中で止まったときの後始末) */
export async function deleteAnnouncementsNamed(
  databaseUrl: string,
  bodies: string[],
) {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM announcements WHERE body = ANY($1)", [
      bodies,
    ]);
  } finally {
    await pool.end();
  }
}

/**
 * テスト中に Bot がギルドに参加したことにする (bot/ が guilds テーブルに行を入れるのと同じ)。
 * Discord 側の参加状況は discord-mock.ts の setBotJoined で合わせる。
 * 他のテストと DB を共有しているので、使ったら removeGuild で戻す
 */
export async function addGuild(
  databaseUrl: string,
  guild: E2EGuild,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query(
      `INSERT INTO guilds (guild_id, name, avatar_url, locale) VALUES ($1, $2, NULL, 'ja')
       ON CONFLICT (guild_id) DO NOTHING`,
      [guild.id, guild.name],
    );
  } finally {
    await pool.end();
  }
}

/** DB に直接入れる予定 (API を通さない最小限の項目。通知は無し、色は固定) */
export interface SeedEvent {
  name: string;
  /** JST の naive 文字列 (`2026-09-01T10:00:00`) */
  start_at: string;
  end_at: string;
  location?: string;
  is_all_day?: boolean;
  created_by?: string;
  updated_by?: string;
}

/**
 * 予定を DB に直接入れる (bot/ や api の書き込みと同じ形)。
 * restricted なギルドの予定など、テストユーザーでは API から作れないものを用意するのに使う。
 * 他のテストと DB を共有しているので、使ったら deleteEventsNamed で消す。返り値は予定の ID
 */
export async function insertEvent(
  databaseUrl: string,
  guildId: string,
  event: SeedEvent,
): Promise<number> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    const result = await pool.query<{ id: number }>(
      `INSERT INTO events (guild_id, name, description, location, notifications, color, is_all_day, start_at, end_at, created_at, created_by, updated_by)
       VALUES ($1, $2, NULL, $3, '[]'::jsonb, '#2196F3', $4, $5, $6, now(), $7, $8)
       RETURNING id`,
      [
        guildId,
        event.name,
        event.location ?? null,
        event.is_all_day ?? false,
        event.start_at,
        event.end_at,
        event.created_by ?? null,
        event.updated_by ?? null,
      ],
    );
    return result.rows[0].id;
  } finally {
    await pool.end();
  }
}

/** 名前が一致する予定を (どのギルドのものでも) 消す。insertEvent や API で作った予定の後片付け用 */
export async function deleteEventsNamed(
  databaseUrl: string,
  names: readonly string[],
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM events WHERE name = ANY($1)", [names]);
  } finally {
    await pool.end();
  }
}

/** DB に直接入れる自分宛てのお知らせ (#526)。宛先はテストユーザー、種類は poll_confirmed */
export interface SeedNotification {
  guildId: string;
  title: string;
  /** 対象の予定。省略すると、予定が完全に削除された後の状態になる */
  eventId?: number;
  /** 何分前に届いたか */
  minutesAgo?: number;
  /** 宛先の Discord ユーザー ID。省略するとテストユーザー */
  to?: string;
}

/**
 * 自分宛てのお知らせを DB に直接入れる (日程調整を他の人が確定した状態を作る)。
 * 使ったら deleteNotifications で消す
 */
export async function insertNotification(
  databaseUrl: string,
  notification: SeedNotification,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query(
      `INSERT INTO user_notifications (discord_user_id, guild_id, kind, event_id, params, created_at)
       VALUES ($1, $2, 'poll_confirmed', $3, $4, now() - make_interval(mins => $5))`,
      [
        notification.to ?? E2E_USER.discordId,
        notification.guildId,
        notification.eventId ?? null,
        {
          poll_title: notification.title,
          event_name: notification.title,
          start_at: "2099-10-01T20:00:00",
          end_at: "2099-10-01T21:00:00",
          is_all_day: false,
        },
        notification.minutesAgo ?? 0,
      ],
    );
  } finally {
    await pool.end();
  }
}

/**
 * テストユーザーが作った日程調整と、締切を過ぎたお知らせ (#545) を DB に直接入れる (Bot の定期タスクが書いた状態を作る)。
 * 使ったら deletePoll と deleteNotifications で消す
 */
export async function insertPassedPoll(
  databaseUrl: string,
  guildId: string,
  title: string,
): Promise<number> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    const { rows } = await pool.query(
      `INSERT INTO schedule_polls (guild_id, title, created_by, created_at, deadline)
       VALUES ($1, $2, $3, now(), '2020-01-01') RETURNING id`,
      [guildId, title, E2E_USER.discordId],
    );
    const id: number = rows[0].id;
    await pool.query(
      `INSERT INTO schedule_poll_options (poll_id, start_at, end_at, is_all_day, position)
       VALUES ($1, '2099-10-01T20:00:00', '2099-10-01T21:00:00', false, 0)`,
      [id],
    );
    await pool.query(
      `INSERT INTO user_notifications (discord_user_id, guild_id, kind, poll_id, params)
       VALUES ($1, $2, 'poll_deadline_passed', $3, $4)`,
      [E2E_USER.discordId, guildId, id, { poll_title: title }],
    );
    return id;
  } finally {
    await pool.end();
  }
}

/** 日程調整を消す (もう無ければ何もしない) */
export async function deletePoll(
  databaseUrl: string,
  id: number,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM schedule_polls WHERE id = $1", [id]);
  } finally {
    await pool.end();
  }
}

/** 自分宛てのお知らせを (誰宛てのものも) 全部消す */
export async function deleteNotifications(databaseUrl: string): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM user_notifications");
  } finally {
    await pool.end();
  }
}

/** 予定をゴミ箱へ入れる (#159) */
export async function trashEvent(
  databaseUrl: string,
  eventId: number,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("UPDATE events SET deleted_at = now() WHERE id = $1", [
      eventId,
    ]);
  } finally {
    await pool.end();
  }
}

/**
 * ギルドの予定 (単発・繰り返し。ゴミ箱も含む) を全部消す。予定が 1 件もない状態 (#377) を作るのに使う。
 * テストは 1 ワーカーで順に動くので、他のテストが作った予定と取り合うことはない
 */
export async function deleteGuildEvents(
  databaseUrl: string,
  guildId: string,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM events WHERE guild_id = $1", [guildId]);
    await pool.query("DELETE FROM event_series WHERE guild_id = $1", [guildId]);
  } finally {
    await pool.end();
  }
}

/**
 * 予定の通知先と日程調整の投稿先を DB に直接入れる (null なら未設定に戻す)。
 * api は Bot が投稿できないチャンネルを保存させないので、設定した後で権限を外された・チャンネルを
 * 削除された状態 (#541) を作るのに使う
 */
export async function setGuildChannels(
  databaseUrl: string,
  guildId: string,
  channels: { notification: string | null; poll: string | null },
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM event_settings WHERE guild_id = $1", [
      guildId,
    ]);
    if (channels.notification !== null) {
      await pool.query(
        "INSERT INTO event_settings (guild_id, channel_id) VALUES ($1, $2)",
        [guildId, channels.notification],
      );
    }
    await pool.query(
      `INSERT INTO guild_config (guild_id, poll_channel_id) VALUES ($1, $2)
       ON CONFLICT (guild_id) DO UPDATE SET poll_channel_id = EXCLUDED.poll_channel_id`,
      [guildId, channels.poll],
    );
  } finally {
    await pool.end();
  }
}

/**
 * iCal フィード (#95) のトークンを DB に直接入れる (管理者が発行した状態を作る)。
 * 一般メンバーのギルドでは API から発行できないので、閲覧側の表示を確かめるのに使う。
 * 使ったら deleteFeedToken で消す
 */
export async function setFeedToken(
  databaseUrl: string,
  guildId: string,
  token: string,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query(
      `INSERT INTO guild_feed_tokens (guild_id, token, created_at, created_by)
       VALUES ($1, $2, now(), $3)
       ON CONFLICT (guild_id) DO UPDATE SET token = EXCLUDED.token, created_at = EXCLUDED.created_at`,
      [guildId, token, E2E_USER.discordId],
    );
  } finally {
    await pool.end();
  }
}

/** ギルドのフィードを未発行に戻す (無ければ何もしない) */
export async function deleteFeedToken(
  databaseUrl: string,
  guildId: string,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM guild_feed_tokens WHERE guild_id = $1", [
      guildId,
    ]);
  } finally {
    await pool.end();
  }
}

/** addGuild で入れたギルドを消す (設定と予定ごと) */
export async function removeGuild(
  databaseUrl: string,
  guildId: string,
): Promise<void> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    await pool.query("DELETE FROM events WHERE guild_id = $1", [guildId]);
    await pool.query("DELETE FROM event_series WHERE guild_id = $1", [guildId]);
    await pool.query("DELETE FROM guild_config WHERE guild_id = $1", [guildId]);
    await pool.query(
      "DELETE FROM guild_all_day_notification_times WHERE guild_id = $1",
      [guildId],
    );
    await pool.query("DELETE FROM guilds WHERE guild_id = $1", [guildId]);
  } finally {
    await pool.end();
  }
}

/** DB を空にしてテストデータを入れ、セッショントークン (cookie に入れる前の値) を返す */
export async function seedDatabase(databaseUrl: string): Promise<string> {
  const pool = new Pool({ connectionString: databaseUrl });
  try {
    const tables = await pool.query<{ table_name: string }>(
      `SELECT table_name FROM information_schema.tables
       WHERE table_schema = 'public' AND table_name IN ('guilds', 'guild_config', 'events', 'user', 'session', 'account')`,
    );
    const found = new Set(tables.rows.map((r) => r.table_name));
    for (const table of [
      "guilds",
      "guild_config",
      "events",
      "user",
      "session",
      "account",
    ]) {
      if (!found.has(table)) {
        throw new Error(
          `テーブル ${table} がありません。api のマイグレーション (起動時) と ensure-db.mjs (Better Auth) が ${databaseUrl} に適用されているか確認してください`,
        );
      }
    }

    const token = randomBytes(32).toString("hex");
    const client = await pool.connect();
    try {
      await client.query("BEGIN");
      // 前回の実行で残ったものを消す (旧 Bot と共有するスキーマでも、ここは E2E 専用 DB)。
      // CASCADE は events を参照する子テーブル (event_discord_links #94 など) も一緒に空にするため。
      // guild_feed_tokens (#95) や guild_all_day_notification_times (#548) は FK を持たないので明示する
      await client.query(
        "TRUNCATE schedule_polls, events, event_series, guild_config, guild_digest_settings, guild_all_day_notification_times, guilds, guild_feed_tokens, announcements RESTART IDENTITY CASCADE",
      );
      await client.query('DELETE FROM "session"');
      await client.query('DELETE FROM "account"');
      await client.query('DELETE FROM "user"');

      await client.query(
        `INSERT INTO "user" (id, name, email, "emailVerified", image, "createdAt", "updatedAt")
         VALUES ($1, $2, $3, true, NULL, now(), now())`,
        [E2E_USER.id, E2E_USER.name, E2E_USER.email],
      );
      // Discord 連携アカウント。accessToken は平文 (account.encryptOAuthTokens は未設定) で、
      // 期限が先なので Better Auth の getAccessToken は refresh せずこの値を返す
      await client.query(
        `INSERT INTO "account" (id, issuer, "accountId", "providerId", "userId", "accessToken", "refreshToken",
                                "accessTokenExpiresAt", scope, "createdAt", "updatedAt")
         VALUES ($1, 'local:oauth:discord', $2, 'discord', $3, $4, NULL, now() + interval '1 year',
                 'identify,email,guilds', now(), now())`,
        [
          "e2e-account-1",
          E2E_USER.discordId,
          E2E_USER.id,
          E2E_USER.accessToken,
        ],
      );
      await client.query(
        `INSERT INTO "session" (id, "expiresAt", token, "createdAt", "updatedAt", "ipAddress", "userAgent", "userId")
         VALUES ($1, now() + interval '7 days', $2, now(), now(), NULL, 'playwright', $3)`,
        ["e2e-session-1", token, E2E_USER.id],
      );
      // 管理コンソールのテスト用の管理者 (#502)。Discord のトークンは使わないので入れない
      await client.query(
        `INSERT INTO "user" (id, name, email, "emailVerified", image, "createdAt", "updatedAt")
         VALUES ($1, $2, $3, true, NULL, now(), now())`,
        [E2E_ADMIN.id, E2E_ADMIN.name, E2E_ADMIN.email],
      );
      await client.query(
        `INSERT INTO "account" (id, issuer, "accountId", "providerId", "userId", "createdAt", "updatedAt")
         VALUES ($1, 'local:oauth:discord', $2, 'discord', $3, now(), now())`,
        ["e2e-admin-account-1", E2E_ADMIN.discordId, E2E_ADMIN.id],
      );

      // Bot が参加しているギルド (bot/ が guilds テーブルに書く内容の代わり)
      for (const guild of E2E_ALL_GUILDS) {
        if (!guild.botJoined) continue;
        await client.query(
          "INSERT INTO guilds (guild_id, name, avatar_url, locale) VALUES ($1, $2, NULL, 'ja')",
          [guild.id, guild.name],
        );
      }
      // member ギルドは restricted モード (非管理者の表示を確認する)。admin ギルドは明示的に false から始める
      await client.query(
        "INSERT INTO guild_config (guild_id, restricted) VALUES ($1, false), ($2, true)",
        [E2E_GUILDS.admin.id, E2E_GUILDS.member.id],
      );
      await client.query("COMMIT");
    } catch (error) {
      await client.query("ROLLBACK");
      throw error;
    } finally {
      client.release();
    }
    return token;
  } finally {
    await pool.end();
  }
}
