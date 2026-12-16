import { expect, type Page, test } from "@playwright/test";
import { BETTER_AUTH_SECRET, DATABASE_URL } from "./env";
import { E2E_ADMIN } from "./fixtures";
import {
  createAdminSession,
  createExtraSession,
  deleteAnnouncementsNamed,
  sessionCookie,
} from "./seed";

// 管理コンソールから出す利用者向けのお知らせ (#502) のバナー。
// お知らせは全利用者に出るので、DB に入れると並列で動く他のテストの画面にも出てしまう。
// ここでは公開用の api (`/local/api/announcements`) をページごとにモックして表示だけを確かめる
// (作成・終了・期間の判定は api のテスト api/tests/announcements.rs で見る)

const ANNOUNCEMENTS_URL = "**/local/api/announcements";

interface MockAnnouncement {
  id: number;
  kind: "info" | "maintenance" | "incident";
  body: string;
  body_en?: string | null;
  link_url?: string | null;
  starts_at?: string;
  ends_at?: string | null;
  dismissible?: boolean;
  revision?: number;
}

/** 呼ばれるたびに `current()` の内容を返す (途中で版を上げるテストのため) */
async function mockAnnouncements(
  page: Page,
  current: () => MockAnnouncement[],
) {
  await page.route(ANNOUNCEMENTS_URL, (route) =>
    route.fulfill({
      json: current().map((item) => ({
        body_en: null,
        link_url: null,
        starts_at: new Date(Date.now() - 60_000).toISOString(),
        ends_at: null,
        dismissible: true,
        revision: 1,
        ...item,
      })),
    }),
  );
}

const MAINTENANCE: MockAnnouncement = {
  id: 9001,
  kind: "maintenance",
  body: "E2E: 12月20日 3:00〜3:30 はサーバー移行のため利用できません。",
  body_en: "E2E: DisCalendar will be unavailable on Dec 20, 3:00-3:30 JST.",
  link_url: "/changelog",
};

test("ダッシュボードの上部に出て、閉じると再読み込みしても出ない", async ({
  page,
}) => {
  await mockAnnouncements(page, () => [MAINTENANCE]);
  await page.goto("/dashboard");

  const banner = page.getByRole("status", { name: "メンテナンス" });
  await expect(banner).toContainText(MAINTENANCE.body);
  await expect(
    banner.getByRole("link", { name: "詳しく見る" }),
  ).toHaveAttribute("href", "/changelog");

  await banner.getByRole("button", { name: "このお知らせを閉じる" }).click();
  await expect(banner).toBeHidden();

  await page.reload();
  await expect(page.getByRole("heading", { level: 1 }).first()).toBeVisible();
  await expect(page.getByText(MAINTENANCE.body)).toBeHidden();
});

test("閉じた後でも、出し直す編集 (revision が増える) をすると再び出る", async ({
  page,
}) => {
  let revision = 1;
  await mockAnnouncements(page, () => [{ ...MAINTENANCE, revision }]);
  await page.goto("/dashboard");
  const banner = page.getByRole("status", { name: "メンテナンス" });
  await banner.getByRole("button", { name: "このお知らせを閉じる" }).click();
  await expect(banner).toBeHidden();

  revision = 2;
  await page.reload();
  await expect(banner).toContainText(MAINTENANCE.body);
});

test("閉じられないお知らせには閉じるボタンが無く、終了日時を過ぎたものは出ない", async ({
  page,
}) => {
  await mockAnnouncements(page, () => [
    {
      id: 9002,
      kind: "incident",
      body: "E2E: 通知が遅れています。",
      dismissible: false,
    },
    {
      id: 9003,
      kind: "info",
      body: "E2E: 終わったお知らせ",
      starts_at: new Date(Date.now() - 3_600_000).toISOString(),
      ends_at: new Date(Date.now() - 60_000).toISOString(),
    },
  ]);
  await page.goto("/dashboard");

  const incident = page.getByRole("status", { name: "障害" });
  await expect(incident).toContainText("E2E: 通知が遅れています。");
  await expect(incident.getByRole("button")).toHaveCount(0);
  await expect(page.getByText("E2E: 終わったお知らせ")).toBeHidden();
});

test("LP にも出て、英語表示では英語の本文を出す", async ({ page }) => {
  await page.addInitScript(() =>
    localStorage.setItem("discalendar-language", "en"),
  );
  await mockAnnouncements(page, () => [MAINTENANCE]);
  await page.goto("/");

  const banner = page.getByRole("status", { name: "Maintenance" });
  await expect(banner).toContainText(MAINTENANCE.body_en ?? "");
  await expect(banner.getByText(MAINTENANCE.body_en ?? "")).toHaveAttribute(
    "lang",
    "en",
  );
  await expect(
    banner.getByRole("button", { name: "Dismiss this notice" }),
  ).toBeVisible();
});

test("保存できないブラウザでも、続けて閉じたお知らせが戻ってこない", async ({
  page,
}) => {
  // 容量超過やブロックで localStorage に書けない環境 (読むことはできる)
  await page.addInitScript(() => {
    Storage.prototype.setItem = () => {
      throw new Error("blocked");
    };
  });
  await mockAnnouncements(page, () => [
    MAINTENANCE,
    { id: 9004, kind: "info", body: "E2E: もう 1 件のお知らせ" },
  ]);
  await page.goto("/dashboard");

  const maintenance = page.getByRole("status", { name: "メンテナンス" });
  const info = page.getByRole("region", { name: "お知らせ" });
  await expect(info).toContainText("E2E: もう 1 件のお知らせ");
  await maintenance
    .getByRole("button", { name: "このお知らせを閉じる" })
    .click();
  await expect(maintenance).toBeHidden();
  await info.getByRole("button", { name: "このお知らせを閉じる" }).click();
  await expect(info).toBeHidden();
  await expect(maintenance).toBeHidden();
});

test("お知らせが取れないときは何も出さない", async ({ page }) => {
  await page.route(ANNOUNCEMENTS_URL, (route) =>
    route.fulfill({ status: 500, json: { error: "internal_error" } }),
  );
  await page.goto("/dashboard");
  await expect(page.getByRole("heading", { level: 1 }).first()).toBeVisible();
  await expect(
    page.getByRole("button", { name: "このお知らせを閉じる" }),
  ).toHaveCount(0);
});

test("公開用の api はログイン不要で、ブラウザにキャッシュさせる", async ({
  playwright,
  baseURL,
}) => {
  const anonymous = await playwright.request.newContext({ baseURL });
  const response = await anonymous.get("/local/api/announcements");
  expect(response.status()).toBe(200);
  expect(response.headers()["cache-control"]).toBe("public, max-age=60");
  expect(Array.isArray(await response.json())).toBe(true);
  await anonymous.dispose();
});

test.describe("管理コンソール", () => {
  // 管理者は E2E_ADMIN だけ (共通の storageState の E2E_USER は管理者ではない)
  test.use({ storageState: { cookies: [], origins: [] } });

  // 並列で動く他のテストの画面に出さないよう、表示開始を遠い未来にした予約中のお知らせだけを扱う
  const body = `E2E 予約中のお知らせ ${Date.now().toString(36)}`;

  test.afterAll(async () => {
    await deleteAnnouncementsNamed(DATABASE_URL, [body, `${body} (改)`]);
  });

  test("作成・編集・取りやめ・削除ができ、監査ログに残る", async ({
    page,
    context,
  }) => {
    const token = await createAdminSession(DATABASE_URL);
    await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
    await page.goto("/admin/announcements");
    await expect(
      page.getByRole("heading", { level: 1, name: "お知らせ" }),
    ).toBeVisible();

    await page.getByRole("button", { name: "新しいお知らせ" }).click();
    const dialog = page.getByRole("dialog", { name: "お知らせを作成" });
    await dialog.getByLabel(/^種類/).selectOption("maintenance");
    await dialog.getByLabel(/^本文 \(日本語/).fill(body);
    await dialog.getByLabel(/^リンク先/).fill("javascript:alert(1)");
    await dialog.getByLabel(/^表示開始/).fill("2099-01-01T03:00");
    await dialog.getByLabel(/^表示終了/).fill("2099-01-01T04:00");
    await dialog.getByRole("button", { name: "作成" }).click();
    // リンク先は http(s) の URL かサイト内のパスだけ
    await expect(dialog.getByRole("alert")).toContainText("リンク先は");
    await dialog.getByLabel(/^リンク先/).fill("/changelog");
    await dialog.getByRole("button", { name: "作成" }).click();
    await expect(dialog).toBeHidden();

    const scheduled = page.getByRole("region", { name: /^予約中/ });
    const row = scheduled.getByRole("listitem").filter({ hasText: body });
    // 期間は JST で表示する
    await expect(row).toContainText(
      "2099/01/01 03:00:00 〜 2099/01/01 04:00:00",
    );
    await expect(row).toContainText("版 1");

    // 予約中なので、利用者向けの api にはまだ出ない
    const active = await page.request.get("/local/api/announcements");
    expect(JSON.stringify(await active.json())).not.toContain(body);

    await row.getByRole("button", { name: "編集" }).click();
    const edit = page.getByRole("dialog", { name: "お知らせを編集" });
    await expect(edit.getByLabel(/^表示開始/)).toHaveValue("2099-01-01T03:00");
    await edit.getByLabel(/^本文 \(日本語/).fill(`${body} (改)`);
    await edit
      .getByRole("checkbox", { name: /^閉じた人にももう一度表示する/ })
      .check();
    await edit.getByRole("button", { name: "保存" }).click();
    await expect(edit).toBeHidden();
    const edited = scheduled
      .getByRole("listitem")
      .filter({ hasText: `${body} (改)` });
    await expect(edited).toContainText("版 2");

    await edited.getByRole("button", { name: "取りやめる" }).click();
    await page
      .getByRole("alertdialog", { name: "お知らせの表示を終了しますか？" })
      .getByRole("button", { name: "終了" })
      .click();
    const ended = page
      .getByRole("region", { name: /^終了済み/ })
      .getByRole("listitem")
      .filter({ hasText: `${body} (改)` });
    await expect(ended).toBeVisible();

    // 取りやめたお知らせ (開始 = 終了) も、期間を変えずに編集して保存できる
    await ended.getByRole("button", { name: "編集" }).click();
    const editEnded = page.getByRole("dialog", { name: "お知らせを編集" });
    await editEnded
      .getByRole("checkbox", { name: /^利用者が閉じられるようにする/ })
      .uncheck();
    await editEnded.getByRole("button", { name: "保存" }).click();
    await expect(editEnded).toBeHidden();
    await expect(ended).toContainText("閉じられない");

    await ended.getByRole("button", { name: "削除" }).click();
    await page
      .getByRole("alertdialog", { name: "お知らせを削除しますか？" })
      .getByRole("button", { name: "削除" })
      .click();
    await expect(page.getByText(`${body} (改)`)).toHaveCount(0);

    await page.goto("/admin/audit-logs?action=announcement.delete");
    // 削除した本文が変更前 (before) に残り、実行者は管理者
    const log = page
      .getByRole("listitem")
      .filter({ hasText: "announcement.delete" })
      .filter({ hasText: E2E_ADMIN.discordId })
      .first();
    await expect(log).toBeVisible();
    await log.getByText("変更前後・詳細を見る").click();
    await expect(log).toContainText(`${body} (改)`);
  });

  test("管理者でなければ開けない", async ({ page, context }) => {
    const token = await createExtraSession(DATABASE_URL);
    await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
    const response = await page.goto("/admin/announcements");
    expect(response?.status()).toBe(404);
    const api = await page.request.get("/local/api/admin/announcements");
    expect(api.status()).toBe(403);
  });
});
