import { createECDH } from "node:crypto";
import { defineConfig, devices } from "@playwright/test";
import { ATTACHMENT_MOCK_URL } from "./e2e/attachment-storage";
import {
  API_PORT,
  API_URL,
  BETTER_AUTH_SECRET,
  DATABASE_URL,
  DISCORD_MOCK_URL,
  REPO_ROOT,
  STORAGE_STATE,
  WEB_DIR,
  WEB_PORT,
  WEB_URL,
} from "./e2e/env";
import { E2E_ADMIN, E2E_BOT_TOKEN } from "./e2e/fixtures";

// E2E テスト (Playwright)。実行: pnpm e2e (手順と環境変数は docs/development.md の「テスト」)
//
// 起動するもの (webServer、この順に起動して待つ):
// 1. api (Rust)  … cargo run (CI は E2E_API_COMMAND でビルド済みバイナリ)。起動前に e2e/ensure-db.mjs で DB と Better Auth のテーブルを用意する
// 2. web (Next)  … ローカルは next dev、CI は next build + next start
// その後 e2e/global-setup.ts が Discord API のモックを起動し、DB を初期化してログイン済みの storageState を書く。
// web / api の Discord API の向き先 (DISCORD_API_BASE_URL) はそのモック。テストは Discord にもネットワークにも出ない

// 購読 UI 用の公開鍵だけを生成する。実機へ送信する秘密鍵はテストに渡さない。
const pushKey = createECDH("prime256v1");
const pushPublicKey = pushKey.generateKeys().toString("base64url");
const CI = !!process.env.CI;
/**
 * LP / 使い方のスクリーンショット撮影 (pnpm shot)。
 * e2e/screenshots/ のテストはこのときだけ動かし、fixtures.ts の表示名も撮影用に差し替わる
 */
const SCREENSHOT = process.env.E2E_SCREENSHOT === "1";

/** web / api に共通で渡す環境変数 (どちらの .env にある値も上書きする) */
const sharedEnv = {
  DATABASE_URL,
  BETTER_AUTH_SECRET,
  DISCORD_API_BASE_URL: DISCORD_MOCK_URL,
  // MCP有効の画面テストでも実資格情報は使用しない。
  MCP_INTROSPECTION_SECRET: "e2e-mcp-introspection-secret-not-for-production",
  // MCP の有効・無効はこのプロセス (テストの skip 判定と ensure-db.mjs の DDL) と揃える。
  // 渡さないと web は web/.env.local の MCP_ENABLED=true を読み、専用テーブルの無い DB で
  // Better Auth が schema mismatch を出して全ページが落ちる (新しく作った E2E 用 DB で起きる)
  MCP_ENABLED: process.env.MCP_ENABLED === "true" ? "true" : "false",
};

const apiCommand =
  process.env.E2E_API_COMMAND ??
  "cargo run -p discalendar-api --features webhook-e2e";
// CI では本番相当のビルドで動かす。output: "standalone" でも next start は動く (警告は出る。
// standalone の server.js は public/ と .next/static のコピーが要るので、ここでは使わない)
const webCommand =
  process.env.E2E_WEB_COMMAND ??
  (CI
    ? `pnpm exec next build && pnpm exec next start -p ${WEB_PORT}`
    : `pnpm exec next dev -p ${WEB_PORT}`);

export default defineConfig({
  testDir: "./e2e",
  // 撮影用のテストは重い (画像を書き出すだけでアプリの検証はしない) ので、pnpm e2e / CI では動かさない
  testIgnore: SCREENSHOT ? [] : ["**/screenshots/**"],
  globalSetup: "./e2e/global-setup.ts",
  // 並列実行 (run-parallel.mjs) では分割ごとに分ける
  outputDir: process.env.E2E_OUTPUT_DIR ?? "test-results",
  // DB を共有するので並列にしない (テストごとに予定名を変えているが、ドラッグなどで他の予定が邪魔にならないように)。
  // CI は --shard でファイル単位に分け、分割ごとに別の環境で並べて流す (.github/workflows/ci.yml の e2e)
  fullyParallel: false,
  workers: 1,
  forbidOnly: CI,
  retries: CI ? 1 : 0,
  // next dev は初回アクセス時にコンパイルするので余裕を持たせる
  timeout: 60_000,
  expect: { timeout: 10_000 },
  reporter: CI ? [["github"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL: WEB_URL,
    storageState: STORAGE_STATE,
    locale: "ja-JP",
    timezoneId: "Asia/Tokyo",
    trace: "on-first-retry",
    screenshot: "only-on-failure",
  },
  projects: [
    {
      name: "chromium",
      use: {
        ...devices["Desktop Chrome"],
        launchOptions: {
          // Playwright が期待する版の Chromium を入れられない環境 (Claude Code のクラウドセッションなど)
          // では、プリインストールの実行ファイルを E2E_CHROMIUM_PATH で指す
          executablePath: process.env.E2E_CHROMIUM_PATH,
          // 撮影ではブラウザ UI の言語も日本語にする。<input type="time"> のようなネイティブの
          // フォーム部品の表記はこれで決まり (use.locale は Intl にしか効かない)、
          // 日本語なら 24 時間制の "20:00"、既定の英語だと "08:00 PM" になる
          args: SCREENSHOT ? ["--lang=ja-JP"] : [],
          // Linux では言語フラグだけでなく環境のロケールも揃える必要がある
          env: SCREENSHOT
            ? {
                ...process.env,
                LANG: "ja_JP.UTF-8",
                LC_ALL: "ja_JP.UTF-8",
                LANGUAGE: "ja_JP:ja",
              }
            : undefined,
        },
      },
    },
  ],
  webServer: [
    {
      name: "api",
      // DB が無いと api が起動できないので、先に作る (Better Auth のテーブルもここで作る)
      command: `node web/e2e/ensure-db.mjs && ${apiCommand}`,
      cwd: REPO_ROOT,
      url: `${API_URL}/healthz`,
      // 撮影では api も立て直す (Discord モックのポートが通常のテストと違うため)
      reuseExistingServer: !CI && !SCREENSHOT,
      // 初回は cargo build に時間がかかる
      timeout: 15 * 60 * 1000,
      stdout: "pipe",
      env: {
        ...sharedEnv,
        MCP_AUTH_ORIGIN: WEB_URL,
        HOST: "127.0.0.1",
        PORT: String(API_PORT),
        DISCORD_BOT_TOKEN: E2E_BOT_TOKEN,
        // 管理コンソールのテスト専用の管理者だけ (E2E_USER は管理者にしない)
        ADMIN_DISCORD_USER_IDS: E2E_ADMIN.discordId,
        ATTACHMENTS_S3_ENDPOINT: ATTACHMENT_MOCK_URL,
        ATTACHMENTS_BUCKET: "e2e-attachments",
        ATTACHMENTS_ACCESS_KEY_ID: "e2e-attachment-key",
        ATTACHMENTS_SECRET_ACCESS_KEY: "e2e-attachment-secret",
        VAPID_PRIVATE_KEY: "",
        VAPID_SUBJECT: "",
        // query! のコンパイル時チェックは .sqlx/ のキャッシュを使う (空の E2E 用 DB に繋がせない)
        SQLX_OFFLINE: "true",
        // 起動ログと想定外のエラーだけ出す (テストが意図的に出す 401 / 403 も WARN で出る)
        RUST_LOG: "warn,discalendar_api=info",
      },
    },
    {
      name: "web",
      command: webCommand,
      cwd: WEB_DIR,
      url: WEB_URL,
      // 撮影では web も立て直す (同上。残っているサーバーは古い DISCORD_API_BASE_URL を向いている)
      reuseExistingServer: !CI && !SCREENSHOT,
      timeout: 10 * 60 * 1000,
      stdout: "pipe",
      env: {
        ...sharedEnv,
        // 本番コンテナ・CI と同じサーバー日付にする (today.spec.ts の「今日」のセルの再現条件)
        TZ: "UTC",
        PORT: String(WEB_PORT),
        BETTER_AUTH_URL: WEB_URL,
        API_URL,
        // Discord OAuth はテストでは通らない (セッションは DB に直接作る) のでダミー
        DISCORD_CLIENT_ID: "e2e-discord-client-id",
        DISCORD_CLIENT_SECRET: "e2e-discord-client-secret",
        NEXT_TELEMETRY_DISABLED: "1",
        // next dev で出る TanStack Query devtools のボタンがモバイル相当のテストでタップを遮るので消す
        NEXT_PUBLIC_E2E: "1",
        NEXT_PUBLIC_VAPID_PUBLIC_KEY: pushPublicKey,
        // 並列実行 (run-parallel.mjs) のときだけ、分割ごとの出力先を next.config.ts に渡す
        ...(process.env.E2E_NEXT_DIST_DIR && {
          E2E_NEXT_DIST_DIR: process.env.E2E_NEXT_DIST_DIR,
        }),
      },
    },
  ],
});
