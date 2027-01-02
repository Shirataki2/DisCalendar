import { createServer, type Server } from "node:http";
import { DISCORD_MOCK_URL } from "./env";
import {
  E2E_ACTIVITY_CODE,
  E2E_ALL_GUILDS,
  E2E_BOT_ROLE_ID,
  E2E_BOT_TOKEN,
  E2E_BOT_USER_ID,
  E2E_CHANNELS,
  E2E_EDITOR_ROLES,
  E2E_GUILDS,
  E2E_MANAGER_ROLE_ID,
  E2E_MEMBER,
  E2E_NO_EMAIL_USER,
  E2E_USER,
  E2E_USER_ROLE_ID,
  type E2EGuild,
  OTHER_OWNER_ID,
} from "./fixtures";

// Discord API (https://discord.com/api/v10) のモック。web と api の DISCORD_API_BASE_URL をここに向ける。
// 実装しているのは DisCalendar が呼ぶエンドポイントだけ:
// - GET /users/@me                              api (Bot 自身のユーザー ID、#94) と web (Activity のログイン、#350)
// - POST /oauth2/token                          web (Activity のコード交換、#350)
// - GET /users/@me/guilds                       web (lib/discord.ts、ユーザーのトークン) と api の管理コンソール (Bot トークン)
// - GET /guilds/{id}                            api (ギルド情報とロール一覧、権限計算)
// - GET /guilds/{id}/members/{uid}              api (メンバー確認と所持ロール。Bot 自身も含む)
// - GET /guilds/{id}/members/search             api (名前でのメンバー検索、#545)
// - GET /guilds/{id}/channels                   api (通知先に選べるチャンネルと Bot の投稿可否、#181)
// - POST/PATCH/DELETE /guilds/{id}/scheduled-events(/{sid})  api (スケジュールイベントの同期、#94)
// それ以外と未知のギルドは Discord と同じく 404 の JSON を返す。
// テスト用に Discord には無い経路を 2 つ足してある (モックは globalSetup のプロセスで動いていて
// テストからは直接触れないので、HTTP で伝える):
// - PUT / DELETE /_test/guilds/{id}              Bot の参加状況 (setBotJoined)
// - PUT / DELETE /_test/guilds/{id}/permissions  「イベントの作成」権限 (setGuildEventPermissions、#122)
// - GET /_test/channels/messages                チャンネルに投稿された内容 (postedMessages、#545)
// - GET /_test/scheduled-events/{sid}            届いたカバー画像 (scheduledEventImage、#403)
// - PUT / DELETE /_test/scheduled-events/image-failure  画像付きの要求を 500 にする (setImageFailure、#403)

/** Bot が参加しているギルド。テスト中に setBotJoined で増減する */
const joinedGuilds = new Map<string, E2EGuild>(
  E2E_ALL_GUILDS.filter((g) => g.botJoined).map((g) => [g.id, g]),
);

/** 「イベントの作成」権限の差し替え (#122)。fixtures の値は書き換えず、ここで上書きする */
type EventPermissions = Pick<E2EGuild, "botCreateEvents" | "userCreateEvents">;
const permissionOverrides = new Map<string, EventPermissions>();
const memberRoles = new Map<string, string[]>();
const removedRoles = new Map<string, string[]>();

export async function setEditorRoles(
  guildId: string,
  roles: string[],
  removed: string[] = [],
) {
  const query = new URLSearchParams({
    roles: roles.join(","),
    removed: removed.join(","),
  });
  const res = await fetch(
    `${DISCORD_MOCK_URL}/_test/guilds/${guildId}/roles?${query}`,
    { method: "PUT" },
  );
  if (!res.ok) throw new Error(`ロールの差し替えに失敗: ${res.status}`);
}

/** モックが今返すべきギルド (差し替えを反映したもの) */
function currentGuild(guildId: string): E2EGuild | undefined {
  const guild = joinedGuilds.get(guildId);
  const override = guild && permissionOverrides.get(guildId);
  return override ? { ...guild, ...override } : guild;
}

/**
 * テスト中にギルドの「イベントの作成」権限を変える (Bot の招待し直しやロール付与の再現、#122)。
 * `null` で差し替えを取り消す。
 *
 * api は権限を数分キャッシュするので、これを呼んだだけでは api から見た権限は変わらない
 * (変えたあと `POST /guilds/{id}/@me/permissions/refresh` を通ると反映される)
 */
export async function setGuildEventPermissions(
  guildId: string,
  permissions: EventPermissions | null,
): Promise<void> {
  const query = new URLSearchParams(
    permissions
      ? {
          bot: String(permissions.botCreateEvents),
          user: String(permissions.userCreateEvents),
        }
      : {},
  );
  const res = await fetch(
    `${DISCORD_MOCK_URL}/_test/guilds/${guildId}/permissions?${query}`,
    { method: permissions ? "PUT" : "DELETE" },
  );
  if (!res.ok) {
    throw new Error(
      `Discord モックの権限を変更できませんでした (${guildId}): ${res.status}`,
    );
  }
}

/**
 * テスト中に Bot がギルドに参加した / 退出した状態にする (招待の再現)。
 * モックは globalSetup のプロセスで動いていてテストからは直接触れないので、HTTP で伝える
 */
/** スケジュールイベントに届いているカバー画像 (data URI。無ければ null、イベントが無ければ undefined) */
export async function scheduledEventImage(
  scheduledEventId: string,
): Promise<string | null | undefined> {
  const state = await scheduledEventState(scheduledEventId);
  return state ? state.image : undefined;
}

/** スケジュールイベントに届いている内容 (画像・種別・チャンネル ID・場所) */
export async function scheduledEventState(scheduledEventId: string): Promise<
  | {
      image: string | null;
      entity_type: number | null;
      channel_id: string | null;
      entity_metadata: { location?: string } | null;
    }
  | undefined
> {
  const res = await fetch(
    `${DISCORD_MOCK_URL}/_test/scheduled-events/${scheduledEventId}`,
  );
  if (res.status === 404) return undefined;
  if (!res.ok) throw new Error(`イベント状態の確認に失敗: ${res.status}`);
  return (await res.json()) as {
    image: string | null;
    entity_type: number | null;
    channel_id: string | null;
    entity_metadata: { location?: string } | null;
  };
}

/** チャンネルに投稿された内容 (古い順)。並列のテストの投稿も含むので、題名などで絞り込む (#545) */
export async function postedMessages(): Promise<
  {
    content?: string;
    allowed_mentions?: { parse: string[]; users?: string[] };
    embeds?: { title?: string }[];
  }[]
> {
  const res = await fetch(`${DISCORD_MOCK_URL}/_test/channels/messages`);
  if (!res.ok) throw new Error(`投稿の確認に失敗: ${res.status}`);
  return await res.json();
}

/** 画像を含む要求 (作成・変更) を 500 で失敗させる (#403)。テストの後始末で false に戻す */
export async function setImageFailure(fail: boolean) {
  const res = await fetch(
    `${DISCORD_MOCK_URL}/_test/scheduled-events/image-failure`,
    { method: fail ? "PUT" : "DELETE" },
  );
  if (!res.ok) throw new Error(`画像の失敗設定に失敗: ${res.status}`);
}

export async function setBotJoined(
  guildId: string,
  botJoined: boolean,
): Promise<void> {
  const res = await fetch(`${DISCORD_MOCK_URL}/_test/guilds/${guildId}`, {
    method: botJoined ? "PUT" : "DELETE",
  });
  if (!res.ok) {
    throw new Error(
      `Discord モックの参加状況を変更できませんでした (${guildId}): ${res.status}`,
    );
  }
}

/** `GET /users/@me/guilds` の 1 件 (ユーザーから見たギルド) */
function userGuild(guild: E2EGuild) {
  return {
    id: guild.id,
    name: guild.name,
    icon: null,
    owner: guild.owner,
    permissions: guild.permissions,
    features: [],
  };
}

/** `GET /guilds/{id}` (Bot から見たギルド)。@everyone ロールは id == guild_id */
function botGuild(guild: E2EGuild) {
  return {
    id: guild.id,
    name: guild.name,
    icon: null,
    owner_id: guild.owner ? E2E_USER.discordId : OTHER_OWNER_ID,
    roles: [
      ...(guild.id === E2E_GUILDS.editorRoles.id
        ? [
            ...E2E_EDITOR_ROLES,
            {
              id: E2E_MANAGER_ROLE_ID,
              name: "サーバー管理",
              color: 0,
              position: 50,
              managed: false,
              permissions: "32",
            },
          ].filter((role) => !removedRoles.get(guild.id)?.includes(role.id))
        : [E2E_EDITOR_ROLES[0]]),
      {
        id: guild.id,
        name: "@everyone",
        permissions: "1024",
        color: 0,
        position: 0,
        managed: false,
      },
      // botCreateEvents / userCreateEvents のギルドでは「イベントの作成」(1<<44) のロールが付いている
      ...(guild.botCreateEvents
        ? [
            {
              id: E2E_BOT_ROLE_ID,
              name: "DisCalendar",
              color: 0,
              position: 1,
              managed: true,
              mentionable: true,
              permissions: "17592186044416",
            },
          ]
        : []),
      ...(guild.userCreateEvents
        ? [
            {
              id: E2E_USER_ROLE_ID,
              name: "イベント担当",
              color: 0,
              position: 2,
              managed: false,
              permissions: "17592186044416",
            },
          ]
        : []),
    ],
  };
}

/**
 * `GET /guilds/{id}/channels` (Bot から見えるチャンネル。スレッドは含まない)。
 * 権限のビットは Discord と同じ:
 * 16 = チャンネルの管理、1024 = チャンネルを見る、2048 = メッセージを送信、
 * 16384 = 埋め込みリンク、1048576 = 接続、4194304 = メンバーをミュート、16777216 = メンバーを移動
 */
function guildChannels(guild: E2EGuild) {
  const everyoneAllowsPosting = {
    id: guild.id,
    type: 0,
    allow: String(2048 + 16384),
    deny: "0",
  };
  const everyoneAllowsConnect = {
    id: guild.id,
    type: 0,
    allow: String(1048576),
    deny: "0",
  };
  const everyoneAllowsStageMod = {
    id: guild.id,
    type: 0,
    allow: String(16 + 4194304 + 16777216),
    deny: "0",
  };
  return [
    {
      id: E2E_CHANNELS.general.id,
      type: 0,
      name: E2E_CHANNELS.general.name,
      position: 0,
      parent_id: null,
      permission_overwrites: [everyoneAllowsPosting],
    },
    {
      id: E2E_CHANNELS.voice.id,
      type: 2,
      name: E2E_CHANNELS.voice.name,
      position: 1,
      parent_id: null,
      permission_overwrites: [everyoneAllowsConnect],
    },
    {
      id: E2E_CHANNELS.stage.id,
      type: 13,
      name: E2E_CHANNELS.stage.name,
      position: 2,
      parent_id: null,
      permission_overwrites: [everyoneAllowsStageMod],
    },
    {
      id: E2E_CHANNELS.voiceNoPerm.id,
      type: 2,
      name: E2E_CHANNELS.voiceNoPerm.name,
      position: 3,
      parent_id: null,
      permission_overwrites: [
        { id: guild.id, type: 0, allow: "0", deny: String(1048576) },
        { id: E2E_BOT_ROLE_ID, type: 0, allow: "0", deny: String(1048576) },
      ],
    },
    {
      id: E2E_CHANNELS.category.id,
      type: 4,
      name: E2E_CHANNELS.category.name,
      position: 0,
      parent_id: null,
      permission_overwrites: [],
    },
    {
      id: E2E_CHANNELS.notices.id,
      type: 5,
      name: E2E_CHANNELS.notices.name,
      position: 0,
      parent_id: E2E_CHANNELS.category.id,
      permission_overwrites: [everyoneAllowsPosting],
    },
    {
      id: E2E_CHANNELS.staffOnly.id,
      type: 0,
      name: E2E_CHANNELS.staffOnly.name,
      position: 1,
      parent_id: E2E_CHANNELS.category.id,
      permission_overwrites: [
        { id: guild.id, type: 0, allow: "0", deny: "1024" },
      ],
    },
  ];
}

/** Bot が作ったスケジュールイベント (scheduled_event_id → ギルド)。テスト実行中だけ持つ */
const scheduledEvents = new Map<string, string>();
/** スケジュールイベントのカバー画像 (#403)。キーの無い PATCH では変えない (Discord と同じ) */
const scheduledImages = new Map<string, string | null>();
/** スケジュールイベントの開催場所ペイロード (#325) */
const scheduledLocations = new Map<
  string,
  {
    entity_type: number | null;
    channel_id: string | null;
    entity_metadata: { location?: string } | null;
  }
>();
/** チャンネルに投稿された本文 (#545) */
const channelMessages: unknown[] = [];
let failImages = false;
let nextScheduledEventId = 1;

export function startDiscordMock(port: number): Promise<Server> {
  const server = createServer((req, res) => {
    // ボディはスケジュールイベント (#403) と Activity のコード交換だけが読む。
    // それ以外は読み捨てる (未読のままだと接続の後始末で詰まることがある)
    req.resume();
    const url = new URL(req.url ?? "/", "http://discord.local");
    const auth = req.headers.authorization ?? "";
    const json = (status: number, body: unknown) => {
      res.writeHead(status, { "content-type": "application/json" });
      res.end(JSON.stringify(body));
    };
    const notFound = (message: string, code: number) =>
      json(404, { message, code });

    const rolesMatch = /^\/_test\/guilds\/(\d+)\/roles$/.exec(url.pathname);
    if (rolesMatch && req.method === "PUT") {
      memberRoles.set(
        rolesMatch[1],
        url.searchParams.get("roles")?.split(",").filter(Boolean) ?? [],
      );
      removedRoles.set(
        rolesMatch[1],
        url.searchParams.get("removed")?.split(",").filter(Boolean) ?? [],
      );
      return json(200, {});
    }

    // テスト専用 (Discord には無い): 「イベントの作成」権限を差し替える (#122)
    const permissionsMatch = /^\/_test\/guilds\/(\d+)\/permissions$/.exec(
      url.pathname,
    );
    if (permissionsMatch && (req.method === "PUT" || req.method === "DELETE")) {
      const guildId = permissionsMatch[1];
      if (!E2E_ALL_GUILDS.some((g) => g.id === guildId)) {
        return notFound("Unknown Guild", 10004);
      }
      if (req.method === "PUT") {
        permissionOverrides.set(guildId, {
          botCreateEvents: url.searchParams.get("bot") === "true",
          userCreateEvents: url.searchParams.get("user") === "true",
        });
      } else {
        permissionOverrides.delete(guildId);
      }
      return json(200, permissionOverrides.get(guildId) ?? null);
    }

    // テスト専用 (Discord には無い): Bot の参加状況を変える
    const testMatch = /^\/_test\/guilds\/(\d+)$/.exec(url.pathname);
    if (testMatch && (req.method === "PUT" || req.method === "DELETE")) {
      const guild = E2E_ALL_GUILDS.find((g) => g.id === testMatch[1]);
      if (!guild) {
        return notFound("Unknown Guild", 10004);
      }
      if (req.method === "PUT") {
        joinedGuilds.set(guild.id, guild);
      } else {
        joinedGuilds.delete(guild.id);
      }
      return json(200, { joined: joinedGuilds.has(guild.id) });
    }

    // 日程調整の案内投稿 (#169)。
    if (
      /^\/channels\/40000000000000000[12]\/messages$/.test(url.pathname) &&
      req.method === "POST"
    ) {
      if (auth !== `Bot ${E2E_BOT_TOKEN}`)
        return json(401, { message: "Unauthorized" });
      const chunks: Buffer[] = [];
      req.on("data", (chunk: Buffer) => chunks.push(chunk));
      req.on("end", () => {
        channelMessages.push(JSON.parse(Buffer.concat(chunks).toString()));
        json(200, { id: "900000000000001001" });
      });
      return;
    }
    // テスト専用 (Discord には無い): 投稿された内容の確認 (#545)
    if (url.pathname === "/_test/channels/messages" && req.method === "GET")
      return json(200, channelMessages);

    // テスト専用 (Discord には無い): カバー画像の確認と失敗の注入 (#403)
    if (url.pathname === "/_test/scheduled-events/image-failure") {
      failImages = req.method === "PUT";
      return json(200, { fail: failImages });
    }
    const imageMatch = /^\/_test\/scheduled-events\/(\d+)$/.exec(url.pathname);
    if (imageMatch && req.method === "GET") {
      if (!scheduledEvents.has(imageMatch[1]))
        return notFound("Unknown Guild Scheduled Event", 180000);
      const loc = scheduledLocations.get(imageMatch[1]);
      return json(200, {
        image: scheduledImages.get(imageMatch[1]) ?? null,
        entity_type: loc?.entity_type ?? null,
        channel_id: loc?.channel_id ?? null,
        entity_metadata: loc?.entity_metadata ?? null,
      });
    }

    // スケジュールイベント (#94)。Bot トークン + 「イベントの作成」権限が必要
    const scheduledMatch =
      /^\/guilds\/(\d+)\/scheduled-events(?:\/(\d+))?$/.exec(url.pathname);
    if (scheduledMatch) {
      if (auth !== `Bot ${E2E_BOT_TOKEN}`) {
        return json(401, { message: "401: Unauthorized", code: 0 });
      }
      const [, guildId, scheduledEventId] = scheduledMatch;
      const guild = currentGuild(guildId);
      if (!guild) {
        return notFound("Unknown Guild", 10004);
      }
      if (!guild.botCreateEvents) {
        return json(403, { message: "Missing Permissions", code: 50013 });
      }
      const chunks: Buffer[] = [];
      req.on("data", (chunk: Buffer) => chunks.push(chunk));
      req.on("end", () => {
        let body: {
          image?: string | null;
          entity_type?: number;
          channel_id?: string | null;
          entity_metadata?: { location?: string } | null;
        } = {};
        try {
          body = JSON.parse(Buffer.concat(chunks).toString() || "{}");
        } catch {
          return json(400, { message: "400: Bad Request", code: 50109 });
        }
        if (failImages && typeof body.image === "string") {
          return json(500, { message: "500: Internal Server Error", code: 0 });
        }
        if (req.method === "POST" && scheduledEventId === undefined) {
          const id = `900000000000000${String(nextScheduledEventId++).padStart(3, "0")}`;
          scheduledEvents.set(id, guildId);
          scheduledImages.set(id, body.image ?? null);
          scheduledLocations.set(id, {
            entity_type: body.entity_type ?? null,
            channel_id: body.channel_id ?? null,
            entity_metadata: body.entity_metadata ?? null,
          });
          return json(200, { id, guild_id: guildId });
        }
        if (
          (req.method === "PATCH" || req.method === "DELETE") &&
          scheduledEventId !== undefined
        ) {
          if (scheduledEvents.get(scheduledEventId) !== guildId) {
            return notFound("Unknown Guild Scheduled Event", 180000);
          }
          if (req.method === "DELETE") {
            scheduledEvents.delete(scheduledEventId);
            scheduledImages.delete(scheduledEventId);
            scheduledLocations.delete(scheduledEventId);
            res.writeHead(204);
            return res.end();
          }
          if ("image" in body)
            scheduledImages.set(scheduledEventId, body.image ?? null);
          if ("entity_type" in body) {
            scheduledLocations.set(scheduledEventId, {
              entity_type: body.entity_type ?? null,
              channel_id: body.channel_id ?? null,
              entity_metadata: body.entity_metadata ?? null,
            });
          }
          return json(200, { id: scheduledEventId, guild_id: guildId });
        }
        return json(405, { message: "Method Not Allowed", code: 0 });
      });
      return;
    }

    // Discord の Activity (#350) のコード交換。E2E_ACTIVITY_CODE だけを受け付け、テストユーザーと同じアクセストークンを返す
    // (web が account を更新しても、他のテストが使うトークンが変わらないようにする)
    if (url.pathname === "/oauth2/token" && req.method === "POST") {
      const chunks: Buffer[] = [];
      req.on("data", (chunk: Buffer) => chunks.push(chunk));
      req.on("end", () => {
        const form = new URLSearchParams(Buffer.concat(chunks).toString());
        const noEmail = form.get("code") === E2E_NO_EMAIL_USER.activityCode;
        if (
          form.get("grant_type") !== "authorization_code" ||
          (form.get("code") !== E2E_ACTIVITY_CODE && !noEmail)
        ) {
          return json(400, { error: "invalid_grant" });
        }
        json(200, {
          access_token: noEmail
            ? E2E_NO_EMAIL_USER.accessToken
            : E2E_USER.accessToken,
          token_type: "Bearer",
          expires_in: 604800,
          refresh_token: "e2e-activity-refresh-token",
          scope: "identify email guilds",
        });
      });
      return;
    }

    if (req.method !== "GET") {
      return json(405, { message: "Method Not Allowed", code: 0 });
    }

    // Bot 自身のユーザー情報 (#94。api が Bot の権限計算に使う)。
    // ユーザーのトークンなら Activity のログイン (#350) で使うテストユーザーの情報を返す
    if (url.pathname === "/users/@me") {
      if (auth === `Bot ${E2E_BOT_TOKEN}`) {
        return json(200, { id: E2E_BOT_USER_ID, username: "DisCalendar" });
      }
      if (auth === `Bearer ${E2E_USER.accessToken}`) {
        return json(200, {
          id: E2E_USER.discordId,
          username: "e2e-user",
          global_name: E2E_USER.name,
          avatar: null,
          discriminator: "0",
          email: E2E_USER.email,
          verified: true,
        });
      }
      if (auth === `Bearer ${E2E_NO_EMAIL_USER.accessToken}`) {
        return json(200, {
          id: E2E_NO_EMAIL_USER.discordId,
          username: "e2e-no-email",
          global_name: null,
          avatar: null,
          discriminator: "0",
          email: null,
          verified: false,
        });
      }
      return json(401, { message: "401: Unauthorized", code: 0 });
    }

    if (url.pathname === "/users/@me/guilds") {
      // チュートリアルへの入口。別トークンにして Next の取得キャッシュも分ける。
      if (auth === `Bearer ${E2E_USER.accessToken}-no-guilds`)
        return json(200, []);
      if (auth === `Bearer ${E2E_USER.accessToken}-invitable-only`)
        return json(200, [userGuild(E2E_GUILDS.invitable)]);
      if (auth === `Bearer ${E2E_USER.accessToken}`) {
        return json(200, E2E_ALL_GUILDS.map(userGuild));
      }
      if (auth === `Bot ${E2E_BOT_TOKEN}`) {
        return json(
          200,
          [...joinedGuilds.values()].map((g) => ({
            id: g.id,
            name: g.name,
            icon: null,
          })),
        );
      }
      return json(401, { message: "401: Unauthorized", code: 0 });
    }

    // チャンネル一覧 (#181)。Bot トークンが必要
    const channelsMatch = /^\/guilds\/(\d+)\/channels$/.exec(url.pathname);
    if (channelsMatch) {
      if (auth !== `Bot ${E2E_BOT_TOKEN}`) {
        return json(401, { message: "401: Unauthorized", code: 0 });
      }
      const guild = currentGuild(channelsMatch[1]);
      if (!guild) {
        return notFound("Unknown Guild", 10004);
      }
      return json(200, guildChannels(guild));
    }

    // 名前でのメンバー検索 (#545)。Discord と同じく、ユーザー名・ニックネームの先頭が一致する人を返す
    const searchMatch = /^\/guilds\/(\d+)\/members\/search$/.exec(url.pathname);
    if (searchMatch) {
      if (auth !== `Bot ${E2E_BOT_TOKEN}`)
        return json(401, { message: "401: Unauthorized", code: 0 });
      if (!currentGuild(searchMatch[1]))
        return notFound("Unknown Guild", 10004);
      const query = url.searchParams.get("query")?.toLowerCase() ?? "";
      return json(
        200,
        [
          {
            id: E2E_MEMBER.discordId,
            username: E2E_MEMBER.username,
            nick: E2E_MEMBER.name,
          },
          {
            id: E2E_BOT_USER_ID,
            username: "DisCalendar",
            nick: "回答 Bot",
            bot: true,
          },
        ]
          .filter((m) =>
            [m.username, m.nick].some((name) =>
              name.toLowerCase().startsWith(query),
            ),
          )
          .map(({ nick, ...user }) => ({
            user,
            nick,
            avatar: null,
            roles: [],
          })),
      );
    }

    const guildMatch = /^\/guilds\/(\d+)(?:\/members\/(\d+))?$/.exec(
      url.pathname,
    );
    if (guildMatch) {
      if (auth !== `Bot ${E2E_BOT_TOKEN}`) {
        return json(401, { message: "401: Unauthorized", code: 0 });
      }
      const [, guildId, userId] = guildMatch;
      const guild = currentGuild(guildId);
      if (!guild) {
        return notFound("Unknown Guild", 10004);
      }
      if (userId === undefined) {
        return json(200, botGuild(guild));
      }
      // Bot 自身のメンバー情報 (#94。api の bot_create_events が読む)
      if (userId === E2E_BOT_USER_ID) {
        return json(200, {
          user: { id: E2E_BOT_USER_ID, username: "DisCalendar" },
          roles: guild.botCreateEvents ? [E2E_BOT_ROLE_ID] : [],
        });
      }
      if (userId === E2E_MEMBER.discordId) {
        return json(200, {
          user: { id: userId, username: E2E_MEMBER.username },
          nick: E2E_MEMBER.name,
          avatar: null,
          roles: [],
        });
      }
      if (userId !== E2E_USER.discordId) {
        return notFound("Unknown Member", 10007);
      }
      return json(200, {
        user: {
          id: E2E_USER.discordId,
          username: E2E_USER.name,
          global_name: E2E_USER.name,
          avatar: null,
        },
        nick: E2E_USER.name,
        avatar: null,
        roles: [
          ...(guild.userCreateEvents ? [E2E_USER_ROLE_ID] : []),
          ...(memberRoles.get(guildId) ?? []),
        ],
      });
    }

    return notFound("404: Not Found", 0);
  });

  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, "127.0.0.1", () => resolve(server));
  });
}
