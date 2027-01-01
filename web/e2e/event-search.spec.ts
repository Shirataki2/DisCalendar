import { expect, type Locator, type Page, test } from "@playwright/test";
import { calendarToday, dayCell, eventOn, isoDate } from "./calendar";
import { BETTER_AUTH_SECRET, DATABASE_URL } from "./env";
import { E2E_GUILDS } from "./fixtures";
import {
  createAdminSession,
  deleteEventsNamed,
  insertEvent,
  sessionCookie,
} from "./seed";

// サーバー内の全期間の予定検索 (#488)。検索から日付の移動・詳細の表示までを、
// 予定が後から読み込まれる・月表示で隠れている・画面の外にある場合も含めて確かめる。
// 「未来 / 過去」は api の現在時刻で決まるので、ブラウザの時計は固定しない

const guildId = E2E_GUILDS.admin.id;
const stamp = Date.now().toString(36);
const names: string[] = [];

/** 後片付けの対象に入れて、予定を DB に直接入れる */
async function seed(
  name: string,
  date: Date,
  time = "10:00:00",
  extra: { location?: string; guild?: string } = {},
) {
  names.push(name);
  const day = isoDate(date);
  await insertEvent(DATABASE_URL, extra.guild ?? guildId, {
    name,
    start_at: `${day}T${time}`,
    end_at: `${day}T${time.slice(0, 2)}:30:00`,
    location: extra.location,
  });
}

/** 今日から months か月後の day 日 */
function monthsLater(today: Date, months: number, day = 15): Date {
  return new Date(today.getFullYear(), today.getMonth() + months, day);
}

function searchDialog(page: Page) {
  return page.getByRole("dialog", { name: "予定を検索" });
}

function toolbarTitle(page: Page) {
  return page.locator(".calendar-shell").getByRole("heading").first();
}

function titleOf(date: Date) {
  return `${date.getFullYear()}年${date.getMonth() + 1}月`;
}

function popoverOf(page: Page, name: string) {
  return page
    .locator('[data-slot="popover-content"]')
    .filter({ hasText: name });
}

function slash(date: Date) {
  return isoDate(date).replaceAll("-", "/");
}

async function openCalendar(page: Page): Promise<Date> {
  await page.goto(`/dashboard/${guildId}`);
  await expect(page.getByRole("table")).toBeVisible();
  await expect(page.getByText("読み込み中…")).toHaveCount(0);
  return calendarToday(page);
}

async function search(page: Page, keyword: string) {
  // ショートカットは、詳細や確認ダイアログが閉じ切るまで (アニメーションの間) 効かない
  await expect(
    page.locator(
      '[data-slot="popover-content"], [data-slot="alert-dialog-content"]',
    ),
  ).toHaveCount(0);
  await page.keyboard.press("/");
  const dialog = searchDialog(page);
  await expect(dialog).toBeVisible();
  await dialog.getByLabel("キーワード").fill(keyword);
  return dialog;
}

/** 詳細が開いたままで、画面に収まり、基準の要素のそばに出ている */
async function expectPopoverNear(page: Page, name: string, anchor: Locator) {
  const popover = popoverOf(page, name);
  await expect(popover).toBeVisible();
  // 検索ダイアログの閉じるアニメーションが終わっても閉じない
  await expect(searchDialog(page)).toHaveCount(0);
  await page.waitForTimeout(300);
  await expect(popover).toBeVisible();
  await expect(popover).toBeInViewport({ ratio: 0.95 });
  const box = await popover.boundingBox();
  const target = await anchor.boundingBox();
  if (!box || !target) throw new Error("詳細か予定が表示されていません");
  const gapX = Math.max(
    target.x - (box.x + box.width),
    box.x - (target.x + target.width),
  );
  const gapY = Math.max(
    target.y - (box.y + box.height),
    box.y - (target.y + target.height),
  );
  expect(Math.max(gapX, gapY)).toBeLessThan(24);
}

test.afterEach(async () => {
  await deleteEventsNamed(DATABASE_URL, names.splice(0));
});

test("/ で検索を開き、離れた月の予定へ移動して詳細を開ける", async ({
  page,
}) => {
  const today = await openCalendar(page);
  const name = `検索 合宿 ${stamp}`;
  const near = monthsLater(today, 5);
  const far = monthsLater(today, 17, 20);
  const past = monthsLater(today, -14);
  await seed(name, near);
  await seed(name, far, "13:00:00", { location: `多目的ホール ${stamp}` });
  await seed(name, past);
  await seed(name, near, "10:00:00", { guild: E2E_GUILDS.member.id });

  // 既定は未来。同名の予定は日時で見分けられる
  const dialog = await search(page, `合宿 ${stamp}`);
  const items = dialog.getByRole("list", { name: "検索結果" });
  await expect(items.getByRole("button")).toHaveCount(2);
  await expect(dialog.getByRole("status")).toHaveText("2 件見つかりました");
  await expect(items.getByRole("button").nth(0)).toContainText(slash(near));
  await expect(items.getByRole("button").nth(1)).toContainText(slash(far));

  await items.getByRole("button").nth(1).click();
  await expect(toolbarTitle(page)).toHaveText(titleOf(far));
  await expectPopoverNear(page, name, eventOn(dayCell(page, far), name));
  await expect(popoverOf(page, name)).toContainText(slash(far));
  await page.keyboard.press("Escape");
  await expect(popoverOf(page, name)).toBeHidden();

  // 閉じてもキーワードは残り、過去に切り替えて選び直せる
  await page
    .locator(".calendar-shell")
    .getByRole("button", { name: "予定を検索" })
    .click();
  await expect(dialog.getByLabel("キーワード")).toHaveValue(`合宿 ${stamp}`);
  await dialog.getByRole("radio", { name: "過去" }).check();
  await expect(items.getByRole("button")).toHaveCount(1);
  await items.getByRole("button").click();
  await expect(toolbarTitle(page)).toHaveText(titleOf(past));
  await expectPopoverNear(page, name, eventOn(dayCell(page, past), name));
  await page.keyboard.press("Escape");

  // 場所でも見つかる。一致しなければ案内を出す
  await search(page, `多目的ホール ${stamp}`);
  await dialog.getByRole("radio", { name: "すべて" }).check();
  await expect(items.getByRole("button")).toHaveCount(1);
  await expect(items).toContainText(slash(far));
  await dialog.getByLabel("キーワード").fill(`存在しない ${stamp}`);
  await expect(dialog.getByRole("status")).toContainText(
    "一致する予定はありません",
  );
});

test("表示中の月の予定は、一覧が古くても取り直して詳細を開き、削除後は候補に出ない", async ({
  page,
}) => {
  const today = await openCalendar(page);
  const name = `検索 当月 ${stamp}`;
  // カレンダーを開いた後に、ほかの人が追加した予定
  await seed(name, today);

  const dialog = await search(page, name);
  await dialog.getByRole("radio", { name: "すべて" }).check();
  await dialog.getByRole("button", { name: new RegExp(name) }).click();
  await expectPopoverNear(page, name, eventOn(dayCell(page, today), name));

  await popoverOf(page, name).getByRole("button", { name: "削除" }).click();
  await page
    .getByRole("alertdialog")
    .getByRole("button", { name: "削除" })
    .click();
  await expect(eventOn(page, name)).toHaveCount(0);
  await search(page, name);
  await expect(dialog.getByRole("status")).toContainText(
    "一致する予定はありません",
  );
});

test("検索した後に消された予定を選ぶと、見つからないことを知らせる", async ({
  page,
}) => {
  const today = await openCalendar(page);
  const name = `検索 削除済み ${stamp}`;
  const date = monthsLater(today, 2);
  await seed(name, date);
  const dialog = await search(page, name);
  const item = dialog.getByRole("button", { name: new RegExp(name) });
  await expect(item).toBeVisible();
  await deleteEventsNamed(DATABASE_URL, [name]);
  await item.click();
  await expect(toolbarTitle(page)).toHaveText(titleOf(date));
  await expect(
    page.getByText("開こうとした予定が見つかりませんでした。"),
  ).toBeVisible();
  await expect(popoverOf(page, name)).toHaveCount(0);
});

for (const [key, title] of [
  ["/", "予定を検索"],
  ["?", "キーボードショートカット"],
]) {
  test(`移動先の読み込み中に「${title}」を開いたら、前に選んだ予定の詳細は割り込まない`, async ({
    page,
  }) => {
    const today = await openCalendar(page);
    const name = `検索 割り込み ${stamp}`;
    const date = monthsLater(today, 7);
    await seed(name, date);
    const dialog = await search(page, name);
    const item = dialog.getByRole("button", { name: new RegExp(name) });
    await expect(item).toBeVisible();

    // 移動先の月の予定を、合図するまで返さない
    let release = () => {};
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route(
      (url) =>
        url.pathname.endsWith(`/events/${guildId}`) &&
        url.searchParams.has("start"),
      async (route) => {
        await held;
        await route.continue();
      },
    );
    await item.click();
    await expect(toolbarTitle(page)).toHaveText(titleOf(date));
    await expect(dialog).toHaveCount(0);
    await page.keyboard.press(key);
    const opened = page.getByRole("dialog", { name: title });
    await expect(opened).toBeVisible();
    release();
    // モーダルの背後はロールで辿れないので、要素に付けた予定 ID で待つ
    await expect(
      page.locator("[data-event-id]").filter({ hasText: name }),
    ).toHaveCount(1);
    // 描画が落ち着くのを待つ時間 (最大 500ms) を過ぎても開かない
    await page.waitForTimeout(800);
    await expect(popoverOf(page, name)).toHaveCount(0);
    await expect(opened).toBeVisible();
    await expect(opened.locator(":focus")).toHaveCount(1);
  });
}

test("同じ日に予定が多くて隠れていても詳細を開ける", async ({ page }) => {
  const today = await openCalendar(page);
  const date = monthsLater(today, 3);
  for (let i = 0; i < 12; i++) {
    const hour = String(8 + i).padStart(2, "0");
    await seed(`検索 混雑${i} ${stamp}`, date, `${hour}:00:00`);
  }
  const name = `検索 混雑11 ${stamp}`;
  const dialog = await search(page, name);
  await dialog.getByRole("button", { name: new RegExp(name) }).click();
  await expect(toolbarTitle(page)).toHaveText(titleOf(date));
  await expectPopoverNear(page, name, dayCell(page, date));
});

test("週表示では時間帯までスクロールし、リスト表示でも詳細を開ける", async ({
  page,
}) => {
  const today = await openCalendar(page);
  const date = monthsLater(today, 4);
  const early = `検索 早朝 ${stamp}`;
  const late = `検索 深夜 ${stamp}`;
  await seed(early, date, "00:00:00");
  await seed(late, date, "23:00:00");

  await page.keyboard.press("w");
  for (const name of [early, late]) {
    const dialog = await search(page, name);
    await dialog.getByRole("button", { name: new RegExp(name) }).click();
    await expect(eventOn(page, name)).toBeInViewport();
    await expectPopoverNear(page, name, eventOn(page, name));
    await page.keyboard.press("Escape");
  }

  await page.keyboard.press("l");
  const dialog = await search(page, late);
  await dialog.getByRole("button", { name: new RegExp(late) }).click();
  await expectPopoverNear(page, late, eventOn(page, late));
});

test("上限を超えたら絞り込みを案内する", async ({ page }) => {
  const today = await openCalendar(page);
  const name = `検索 上限 ${stamp}`;
  const date = monthsLater(today, 6);
  await Promise.all(Array.from({ length: 5 }, () => seedMany(name, date, 21)));
  const dialog = await search(page, name);
  await expect(dialog.getByRole("status")).toContainText(
    "先頭の 100 件だけを表示しています",
  );
  await expect(
    dialog.getByRole("list", { name: "検索結果" }).getByRole("button"),
  ).toHaveCount(100);
});

async function seedMany(name: string, date: Date, count: number) {
  for (let i = 0; i < count; i++) await seed(name, date);
}

/**
 * 検索を使えない画面のツールバー。FullCalendar は中身を渡していない要素を、名前 ("search") を
 * そのままラベルにした押しても何も起きないボタンとして描画する (#520) ので、その名前でも探す
 */
async function expectNoSearchButton(page: Page) {
  const shell = page.locator(".calendar-shell");
  await expect(page.getByRole("table")).toBeVisible();
  // 同じ並びに置く日付ジャンプは出ている (ツールバーを描画し終えている)
  await expect(
    shell.getByRole("button", { name: "日付を指定して移動" }),
  ).toBeVisible();
  await expect(
    shell.getByRole("button", { name: /^(search|予定を検索)$/i }),
  ).toHaveCount(0);
}

test("「すべての予定」には検索がなく、/ を押しても何も起きない", async ({
  page,
}) => {
  await page.goto("/dashboard/all");
  await expectNoSearchButton(page);
  await page.keyboard.press("/");
  // 続けて押したキーは効く (リスナー自体は生きている)
  await page.keyboard.press("d");
  await expect(
    page.getByRole("tab", { name: "日", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("練習用カレンダーと管理コンソールにも検索のボタンは出ない", async ({
  page,
  context,
}) => {
  await page.goto("/tutorial");
  await expectNoSearchButton(page);

  const token = await createAdminSession(DATABASE_URL);
  await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
  await page.goto(`/admin/guilds/${guildId}`);
  await expectNoSearchButton(page);
});

test.describe("スマートフォンの幅", () => {
  test.use({ viewport: { width: 375, height: 812 }, hasTouch: true });

  test("「すべての予定」にも検索のボタンは出ない", async ({ page }) => {
    await page.goto("/dashboard/all");
    await expectNoSearchButton(page);
  });

  test("ツールバーから検索して詳細を開け、英語でも使える", async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("discalendar-language", "en"),
    );
    await page.goto(`/dashboard/${guildId}`);
    await expect(page.getByRole("table")).toBeVisible();
    const today = await calendarToday(page);
    const name = `検索 スマホ ${stamp}`;
    const date = monthsLater(today, 5, 27);
    await seed(name, date);

    await page.getByRole("button", { name: "Search events" }).tap();
    const dialog = page.getByRole("dialog", { name: "Search events" });
    await dialog.getByLabel("Keyword").fill(name);
    await expect(dialog.getByRole("status")).toHaveText("1 event found");
    const overflow = await page.evaluate(
      () =>
        document.documentElement.scrollWidth -
        document.documentElement.clientWidth,
    );
    expect(overflow).toBeLessThanOrEqual(0);
    await page.screenshot({ path: test.info().outputPath("dialog.png") });
    await dialog.getByRole("button", { name: new RegExp(name) }).tap();
    await expect(dayCell(page, date)).toBeVisible();
    await expect(popoverOf(page, name)).toBeVisible();
    await expect(dialog).toHaveCount(0);
    await expect(popoverOf(page, name)).toBeInViewport({ ratio: 0.95 });
    await page.screenshot({ path: test.info().outputPath("popover.png") });
  });
});
