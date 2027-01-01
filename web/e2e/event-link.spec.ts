import { expect, type Locator, type Page, test } from "@playwright/test";
import { Pool } from "pg";
import { calendarToday, dayCell, eventOn, isoDate } from "./calendar";
import { DATABASE_URL, WEB_URL } from "./env";
import { E2E_GUILDS } from "./fixtures";
import { deleteEventsNamed, insertEvent, trashEvent } from "./seed";

// 予定の詳細を開くリンク (`/dashboard/{guild}?date=YYYY-MM-DD&event={id}`、#542)。
// 通知などに載せたリンクは後から直せないので、日時が変わった・削除された後に開いたときの動きと、
// 詳細・日程調整のページからのコピーを確かめる

const admin = E2E_GUILDS.admin.id;
const member = E2E_GUILDS.member.id;
const stamp = Date.now().toString(36);
const names: string[] = [];

/** 後片付けの対象に入れて、予定を DB に直接入れる */
async function seed(
  name: string,
  date: Date,
  time = "10:00:00",
  guild = admin,
): Promise<number> {
  names.push(name);
  const day = isoDate(date);
  return insertEvent(DATABASE_URL, guild, {
    name,
    start_at: `${day}T${time}`,
    end_at: `${day}T${time.slice(0, 2)}:30:00`,
  });
}

/** 今日から months か月後の day 日 */
function monthsLater(today: Date, months: number, day = 15): Date {
  return new Date(today.getFullYear(), today.getMonth() + months, day);
}

function linkTo(date: Date, eventId: number, guild = admin): string {
  return `/dashboard/${guild}?date=${isoDate(date)}&event=${eventId}`;
}

function titleOf(date: Date): string {
  return `${date.getFullYear()}年${date.getMonth() + 1}月`;
}

function toolbarTitle(page: Page): Locator {
  return page.locator(".calendar-shell").getByRole("heading").first();
}

async function moveMonth(page: Page, arrow: "←" | "→") {
  await page.locator(`.calendar-shell button[title$=" (${arrow})"]`).click();
}

function popoverOf(page: Page, name: string): Locator {
  return page
    .locator('[data-slot="popover-content"]')
    .filter({ hasText: name });
}

const missing = (page: Page) =>
  page.getByText("開こうとした予定が見つかりませんでした。");

/** 1 件取得 (`GET /events/{guild}/{id}`) だけに一致する */
const detailApi = (eventId: number) => (url: URL) =>
  url.pathname === `/local/api/events/${admin}/${eventId}`;

let today: Date;
test.beforeEach(async ({ page }) => {
  today = await calendarToday(page);
});

test.afterEach(async () => {
  await deleteEventsNamed(DATABASE_URL, names.splice(0));
});

test("リンクを作った後に日時が変わった予定は、今の日付へ移って詳細を開く", async ({
  page,
}) => {
  const name = `リンク 変更 ${stamp}`;
  const before = monthsLater(today, 2);
  const after = monthsLater(today, 4, 20);
  const id = await seed(name, after);

  await page.goto(linkTo(before, id));
  await expect(toolbarTitle(page)).toHaveText(titleOf(after));
  await expect(popoverOf(page, name)).toBeVisible();
  await expect(popoverOf(page, name)).toContainText(
    isoDate(after).replaceAll("-", "/"),
  );
  await expect(missing(page)).toHaveCount(0);

  // 閉じた後に元の月へ戻っても、もう一度は開かない
  await page.keyboard.press("Escape");
  await expect(popoverOf(page, name)).toHaveCount(0);
  await moveMonth(page, "←");
  await moveMonth(page, "→");
  await expect(eventOn(dayCell(page, after), name)).toBeVisible();
  // 詳細は予定の描画が落ち着いてから開く (最大 500ms) ので、それを待ってから確かめる
  await page.waitForTimeout(700);
  await expect(popoverOf(page, name)).toHaveCount(0);
});

test("日付が合っているリンクは引き直さず、月表示で隠れている予定の詳細も開く", async ({
  page,
}) => {
  const date = monthsLater(today, 3);
  for (let i = 0; i < 12; i++) {
    const hour = String(8 + i).padStart(2, "0");
    await seed(`リンク 混雑${i} ${stamp}`, date, `${hour}:00:00`);
  }
  const name = `リンク 隠れ ${stamp}`;
  const id = await seed(name, date, "20:00:00");
  let lookups = 0;
  await page.route(detailApi(id), (route) => {
    lookups++;
    return route.continue();
  });

  await page.goto(linkTo(date, id));
  await expect(toolbarTitle(page)).toHaveText(titleOf(date));
  await expect(popoverOf(page, name)).toBeVisible();
  expect(lookups).toBe(0);
});

test("削除された予定・ほかのサーバーの予定のリンクでは、見つからないことを知らせる", async ({
  page,
}) => {
  const date = monthsLater(today, 2);
  const name = `リンク 削除済み ${stamp}`;
  const id = await seed(name, date);
  await trashEvent(DATABASE_URL, id);

  await page.goto(linkTo(date, id));
  await expect(missing(page)).toBeVisible();
  await expect(toolbarTitle(page)).toHaveText(titleOf(date));
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page
    .getByRole("alert")
    .filter({ has: missing(page) })
    .getByRole("button", { name: "閉じる" })
    .click();
  await expect(missing(page)).toHaveCount(0);

  // サーバーと予定 ID の組が合わなければ、中身は出さない
  const otherName = `リンク 他サーバー ${stamp}`;
  const other = await seed(otherName, date, "10:00:00", member);
  await page.goto(linkTo(date, other));
  await expect(missing(page)).toBeVisible();
  await expect(page.getByText(otherName)).toHaveCount(0);
});

test("メンバーでないサーバーの予定のリンクでは、予定の内容は分からない", async ({
  page,
}) => {
  const outside = "999999999999999999";
  const name = `リンク 部外秘 ${stamp}`;
  const date = monthsLater(today, 1);
  const id = await seed(name, date, "10:00:00", outside);
  await page.goto(linkTo(date, id, outside));
  await expect(page.getByRole("main")).toBeVisible();
  await expect(page.getByRole("table")).toHaveCount(0);
  expect(await page.content()).not.toContain(name);
  const response = await page.request.get(`/local/api/events/${outside}/${id}`);
  expect(response.status()).toBe(403);
  expect(await response.text()).not.toContain(name);
});

test("引き直しに失敗したときは、削除されたとは言わずにエラーを出す", async ({
  page,
}) => {
  const name = `リンク 通信失敗 ${stamp}`;
  const id = await seed(name, monthsLater(today, 4));
  await page.route(detailApi(id), (route) =>
    route.fulfill({
      status: 502,
      json: { error: "discord_error", message: "discord is unavailable" },
    }),
  );
  await page.goto(linkTo(monthsLater(today, 2), id));
  const alert = page
    .locator(".calendar-shell")
    .locator("..")
    .getByRole("alert");
  await expect(alert).toBeVisible();
  await expect(missing(page)).toHaveCount(0);
  await expect(popoverOf(page, name)).toHaveCount(0);

  // 検索から開き直せたら、前のエラーは残さない
  await page.unroute(detailApi(id));
  await page.keyboard.press("/");
  const search = page.getByRole("dialog", { name: "予定を検索" });
  await search.getByLabel("キーワード").fill(name);
  await search.getByRole("button", { name: new RegExp(name) }).click();
  await expect(popoverOf(page, name)).toBeVisible();
  await expect(alert).toHaveCount(0);
});

test("引き直しを待つ間に隣の月へ移ったら、その月の表に見えている日付でも飛ばない", async ({
  page,
}) => {
  // 月の 1 日は、前の月の表にもはみ出して見えている
  const name = `リンク 月初 ${stamp}`;
  const before = monthsLater(today, 3, 1);
  const id = await seed(name, monthsLater(today, 5, 20));
  let release!: () => void;
  const ready = new Promise<void>((resolve) => {
    release = resolve;
  });
  let held = 0;
  await page.route(detailApi(id), async (route) => {
    held++;
    await ready;
    await route.continue();
  });
  await page.goto(linkTo(before, id));
  await expect.poll(() => held).toBe(1);
  await moveMonth(page, "←");
  const shown = monthsLater(today, 2);
  await expect(toolbarTitle(page)).toHaveText(titleOf(shown));
  await expect(dayCell(page, before)).toBeVisible();
  const answered = page.waitForResponse((response) =>
    detailApi(id)(new URL(response.url())),
  );
  release();
  await answered;
  await page.waitForTimeout(700);
  await expect(toolbarTitle(page)).toHaveText(titleOf(shown));
  await expect(popoverOf(page, name)).toHaveCount(0);
  await expect(missing(page)).toHaveCount(0);
});

test("読み込みを待つ間にほかの月へ移ったら、後から詳細を開かない", async ({
  page,
}) => {
  const name = `リンク 途中 ${stamp}`;
  const date = monthsLater(today, 2);
  const id = await seed(name, date);
  let release!: () => void;
  const ready = new Promise<void>((resolve) => {
    release = resolve;
  });
  let held = 0;
  await page.route(
    (url) => url.pathname === `/local/api/events/${admin}`,
    async (route) => {
      held++;
      await ready;
      await route.continue();
    },
  );
  await page.goto(linkTo(date, id));
  await expect.poll(() => held).toBeGreaterThan(0);
  await moveMonth(page, "→");
  await expect(toolbarTitle(page)).toHaveText(titleOf(monthsLater(today, 3)));
  release();
  await moveMonth(page, "←");
  await expect(eventOn(dayCell(page, date), name)).toBeVisible();
  await page.waitForTimeout(700);
  await expect(popoverOf(page, name)).toHaveCount(0);
  await expect(missing(page)).toHaveCount(0);
});

test.describe("リンクのコピー", () => {
  test.use({ permissions: ["clipboard-read", "clipboard-write"] });

  const clipboard = (page: Page) =>
    page.evaluate(() => navigator.clipboard.readText());

  test("予定の詳細からコピーしたリンクで、同じ予定の詳細が開く", async ({
    page,
  }) => {
    const name = `リンク コピー ${stamp}`;
    const date = monthsLater(today, 2);
    const id = await seed(name, date);
    // 表示中の URL (date が別の日) ではなく、予定の日付のリンクになる
    await page.goto(
      `/dashboard/${admin}?date=${isoDate(monthsLater(today, 2, 3))}`,
    );
    await eventOn(page, name).click();
    const popover = popoverOf(page, name);
    await popover
      .getByRole("button", { name: "リンクをコピー", exact: true })
      .click();
    await expect(popover.getByRole("status")).toContainText(
      "リンクをコピーしました。",
    );
    await expect(popover.getByRole("status")).toContainText(
      "開けるのはサーバーのメンバーだけです。",
    );
    const copied = await clipboard(page);
    expect(copied).toBe(`${WEB_URL}${linkTo(date, id)}`);

    // 詳細を開き直すと、前のコピーの結果は残っていない
    await page.keyboard.press("Escape");
    await expect(popover).toHaveCount(0);
    await eventOn(page, name).click();
    await expect(popover).toBeVisible();
    await expect(popover.getByText("リンクをコピーしました。")).toHaveCount(0);

    await page.goto(copied);
    await expect(popoverOf(page, name)).toBeVisible();
  });

  test("編集できない人と「すべての予定」でもコピーできる", async ({ page }) => {
    const name = `リンク 閲覧 ${stamp}`;
    const id = await seed(name, today, "10:00:00", member);
    const link = `${WEB_URL}${linkTo(today, id, member)}`;
    for (const path of [`/dashboard/${member}`, "/dashboard/all"]) {
      await page.goto(path);
      await eventOn(page, name).click();
      const popover = popoverOf(page, name);
      await expect(popover.getByRole("button", { name: "編集" })).toHaveCount(
        0,
      );
      await page.evaluate(() => navigator.clipboard.writeText(""));
      await popover
        .getByRole("button", { name: "リンクをコピー", exact: true })
        .click();
      await expect(popover.getByRole("status")).toContainText(
        "リンクをコピーしました。",
      );
      expect(await clipboard(page)).toBe(link);
    }
  });

  test("コピーできない環境では、手でコピーできる URL を出す", async ({
    page,
  }) => {
    const name = `リンク 失敗 ${stamp}`;
    const id = await seed(name, today);
    await page.addInitScript(() => {
      navigator.clipboard.writeText = () =>
        Promise.reject(new DOMException("denied", "NotAllowedError"));
    });
    await page.goto(linkTo(today, id));
    const popover = popoverOf(page, name);
    await popover
      .getByRole("button", { name: "リンクをコピー", exact: true })
      .click();
    await expect(popover.getByRole("status")).toContainText(
      "コピーできませんでした。",
    );
    const input = popover.getByRole("textbox", { name: "リンクの URL" });
    await expect(input).toHaveValue(`${WEB_URL}${linkTo(today, id)}`);
    // 欄を選ぶだけで全体が選択され、そのままコピーできる
    await input.focus();
    expect(
      await input.evaluate(
        (el: HTMLInputElement) =>
          el.selectionStart === 0 && el.selectionEnd === el.value.length,
      ),
    ).toBe(true);
  });

  test("日程調整のページのリンクを、編集できない人もコピーできる", async ({
    page,
  }) => {
    const db = new Pool({ connectionString: DATABASE_URL });
    const title = `リンク 日程調整 ${stamp}`;
    try {
      const inserted = await db.query<{ id: number }>(
        "INSERT INTO schedule_polls(guild_id,title,created_by,created_at) VALUES ($1,$2,'123',now()) RETURNING id",
        [member, title],
      );
      const pollId = inserted.rows[0].id;
      await db.query(
        "INSERT INTO schedule_poll_options(poll_id,start_at,end_at,is_all_day,position) VALUES ($1,'2099-10-01T20:00:00','2099-10-01T21:00:00',false,0)",
        [pollId],
      );
      // 作成直後に付くクエリはコピーに含めない
      const path = `/dashboard/${member}/polls/${pollId}`;
      await page.goto(`${path}?announcement=failed`);
      await expect(page.getByRole("heading", { name: title })).toBeVisible();
      await expect(
        page.getByRole("button", { name: "候補を編集" }),
      ).toHaveCount(0);
      await page
        .getByRole("button", { name: "リンクをコピー", exact: true })
        .click();
      await expect(
        page
          .getByRole("status")
          .filter({ hasText: "リンクをコピーしました。" }),
      ).toBeVisible();
      const copied = await clipboard(page);
      expect(copied).toBe(`${WEB_URL}${path}`);
      await page.goto(copied);
      await expect(page.getByRole("heading", { name: title })).toBeVisible();
    } finally {
      await db.query("DELETE FROM schedule_polls WHERE title=$1", [title]);
      await db.end();
    }
  });
});
