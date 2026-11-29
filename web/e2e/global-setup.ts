import { mkdirSync, writeFileSync } from "node:fs";
import path from "node:path";
import type { FullConfig } from "@playwright/test";
import { startAttachmentStorage } from "./attachment-storage";
import { startDiscordMock } from "./discord-mock";
import {
  BETTER_AUTH_SECRET,
  DATABASE_URL,
  DISCORD_MOCK_PORT,
  STORAGE_STATE,
  WEB_URL,
} from "./env";
import { E2E_ALL_GUILDS } from "./fixtures";
import { seedDatabase, sessionCookie } from "./seed";

/**
 * 全テストの前に 1 回だけ行うこと (Playwright は webServer の起動後にこれを呼ぶ):
 * 1. Discord API のモックを起動する (web / api の DISCORD_API_BASE_URL の向き先)
 * 2. DB を初期化してテストユーザー・ギルドを入れる
 * 3. セッション cookie を storageState に書き出し、各テストがログイン済みの状態で始まるようにする。
 *    最初の予定の案内 (#377) も全ギルドで閉じた扱いにしておく。案内は予定が 1 件もないギルドで画面の下に浮かび、
 *    日付セルのタップを遮る。予定の有無は先に動いたテストで変わる (CI は --shard でファイルの組み合わせが変わる) ので、
 *    それに左右されないようにする。案内そのものは first-event-guide.spec.ts がこの記録を外して確かめる
 */
export default async function globalSetup(_config: FullConfig) {
  const storage = await startAttachmentStorage();
  const mock = await startDiscordMock(DISCORD_MOCK_PORT);

  const token = await seedDatabase(DATABASE_URL);
  mkdirSync(path.dirname(STORAGE_STATE), { recursive: true });
  writeFileSync(
    STORAGE_STATE,
    JSON.stringify(
      {
        cookies: [sessionCookie(token, BETTER_AUTH_SECRET)],
        origins: [
          {
            origin: WEB_URL,
            localStorage: E2E_ALL_GUILDS.map((guild) => ({
              name: firstEventGuideDismissedKey(guild.id),
              value: "1",
            })),
          },
        ],
      },
      null,
      2,
    ),
  );

  return async () => {
    await new Promise<void>((resolve) => storage.close(() => resolve()));
    await new Promise<void>((resolve) => mock.close(() => resolve()));
  };
}

/** components/first-event-guide.tsx の dismissedKey と同じ */
export function firstEventGuideDismissedKey(guildId: string): string {
  return `discalendar-first-event-guide-dismissed:${guildId}`;
}
