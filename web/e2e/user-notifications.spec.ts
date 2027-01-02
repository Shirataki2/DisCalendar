import { expect, type Locator, type Page, test } from "@playwright/test";
import { isoDate } from "./calendar";
import { DATABASE_URL } from "./env";
import { E2E_GUILDS, OTHER_OWNER_ID } from "./fixtures";
import {
  deleteEventsNamed,
  deleteNotifications,
  deletePoll,
  insertEvent,
  insertNotification,
  insertPassedPoll,
  trashEvent,
} from "./seed";

// 自分宛てのお知らせ (ヘッダーの 🔔、#526)。お知らせは DB に直接入れる
// (確定からの書き込み・宛先・退出したサーバーの除外は api/tests/user_notifications.rs で確かめている)

const stamp = Date.now().toString(36);
const names: string[] = [];

test.beforeEach(async () => {
  await deleteNotifications(DATABASE_URL);
});
test.afterEach(async () => {
  await deleteNotifications(DATABASE_URL);
  await deleteEventsNamed(DATABASE_URL, names.splice(0));
});

/** 今日から months か月後の 15 日の予定と、その予定を指すお知らせを入れる */
async function seedEvent(
  guildId: string,
  name: string,
  months: number,
): Promise<{ id: number; date: Date }> {
  names.push(name);
  const now = new Date();
  const date = new Date(now.getFullYear(), now.getMonth() + months, 15);
  const day = isoDate(date);
  const id = await insertEvent(DATABASE_URL, guildId, {
    name,
    start_at: `${day}T10:00:00`,
    end_at: `${day}T11:00:00`,
  });
  return { id, date };
}

function bell(page: Page): Locator {
  return page
    .getByRole("banner")
    .getByRole("button", { name: /^自分宛てのお知らせ/ });
}

function panel(page: Page): Locator {
  return page.getByRole("dialog", { name: "自分宛てのお知らせ" });
}

function badge(page: Page): Locator {
  return page.locator('[data-slot="unread-badge"]');
}

/** 予定の詳細。お知らせのパネルにも同じ名前が出るので、編集ボタンのある方で見分ける */
function details(page: Page, name: string): Locator {
  return page
    .locator('[data-slot="popover-content"]')
    .filter({ hasText: name })
    .filter({ has: page.getByRole("button", { name: "編集", exact: true }) });
}

async function expectMonth(page: Page, date: Date) {
  await expect(
    page.locator(".calendar-shell").getByRole("heading").first(),
  ).toHaveText(`${date.getFullYear()}年${date.getMonth() + 1}月`);
}

test("未読数のバッジと一覧を出し、開いただけでは既読にしない", async ({
  page,
}) => {
  const opened = `お知らせ 合宿 ${stamp}`;
  const event = await seedEvent(E2E_GUILDS.admin.id, opened, 0);
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.member.id,
    title: `お知らせ 削除済み ${stamp}`,
    minutesAgo: 2 * 60,
  });
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: opened,
    eventId: event.id,
    minutesAgo: 5,
  });
  // 他人宛てと、Bot のいない (所属を確認できない) サーバーの分は、一覧にも未読数にも出ない
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: `他人宛て ${stamp}`,
    to: OTHER_OWNER_ID,
  });
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.invitable.id,
    title: `未所属 ${stamp}`,
  });

  await page.goto("/dashboard");
  await expect(badge(page)).toHaveText("2");
  await expect(bell(page)).toHaveAccessibleName(
    "自分宛てのお知らせ (未読 2 件)",
  );
  await bell(page).click();
  const items = panel(page).getByRole("listitem");
  await expect(items).toHaveCount(2);
  await expect(items.nth(0)).toContainText(`「${opened}」の日時が決まりました`);
  await expect(items.nth(0)).toContainText("2099/10/01 20:00 - 21:00");
  await expect(items.nth(0)).toContainText(E2E_GUILDS.admin.name);
  await expect(items.nth(0)).toContainText("5 分前");
  await expect(items.nth(1)).toContainText(E2E_GUILDS.member.name);
  await expect(items.nth(1)).toContainText("2 時間前");

  // 完全に削除された予定はリンクにならず、押すと既読になるだけ
  await expect(items.nth(1)).toContainText("この予定は削除されています");
  await expect(items.nth(1).getByRole("link")).toHaveCount(0);
  await expect(items.nth(0).getByRole("link")).toHaveCount(1);
  await expect(badge(page)).toHaveText("2");
  await items.nth(1).getByRole("button").click();
  await expect(badge(page)).toHaveText("1");
  await expect(panel(page)).toBeVisible();
  await expect(items.nth(1).getByText("未読")).toHaveCount(0);
  await expect(items.nth(0).getByText("未読")).toHaveCount(1);

  // 閉じて読み直しても、押していない方は未読のまま
  await page.keyboard.press("Escape");
  await expect(panel(page)).toBeHidden();
  await expect(bell(page)).toBeFocused();
  await page.reload();
  await expect(badge(page)).toHaveText("1");
});

test("ほかのページから押すと、既読になりカレンダーで予定の詳細が開く", async ({
  page,
}) => {
  const name = `お知らせ 別ページ ${stamp}`;
  const event = await seedEvent(E2E_GUILDS.admin.id, name, 4);
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: name,
    eventId: event.id,
  });
  await page.goto(`/dashboard/${E2E_GUILDS.member.id}`);
  await expect(page.getByRole("table")).toBeVisible();
  await bell(page).click();
  await panel(page).getByRole("link").click();

  // お知らせの本文にある日時 (2099 年) ではなく、予定の現在の開始日で開く
  await expect(page).toHaveURL(
    `/dashboard/${E2E_GUILDS.admin.id}?date=${isoDate(event.date)}&event=${event.id}`,
  );
  await expect(details(page, name)).toBeVisible();
  await expectMonth(page, event.date);
  await expect(panel(page)).toHaveCount(0);
  await expect(badge(page)).toHaveCount(0);
});

test("締切を過ぎたお知らせを押すと、日程調整のページが開く", async ({
  page,
}) => {
  const title = `締切 合宿 ${stamp}`;
  const poll = await insertPassedPoll(DATABASE_URL, E2E_GUILDS.polls.id, title);
  try {
    // 同じサーバーのカレンダーを開いていても、カレンダーではなく日程調整のページに移る
    await page.goto(`/dashboard/${E2E_GUILDS.polls.id}`);
    await expect(badge(page)).toHaveText("1");
    await bell(page).click();
    const item = panel(page).getByRole("listitem");
    await expect(item).toContainText(`「${title}」の回答が締め切られました`);
    await expect(item).toContainText("日時を確定してください");
    await expect(item).not.toContainText("削除されています");
    await item.getByRole("link").click();
    await expect(page).toHaveURL(
      `/dashboard/${E2E_GUILDS.polls.id}/polls/${poll}`,
    );
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await expect(panel(page)).toHaveCount(0);
    await expect(badge(page)).toHaveCount(0);

    // 日程調整が削除された後は、お知らせだけが残る
    await deletePoll(DATABASE_URL, poll);
    await page.goto("/dashboard");
    await bell(page).click();
    await expect(item).toContainText("この日程調整は削除されています");
    await expect(item.getByRole("link")).toHaveCount(0);
  } finally {
    await deletePoll(DATABASE_URL, poll);
  }
});

test("同じサーバーのカレンダーを開いたままでも、押した予定の詳細が開く", async ({
  page,
}) => {
  const first = `お知らせ 一つ目 ${stamp}`;
  const second = `お知らせ 二つ目 ${stamp}`;
  await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
  await expect(page.getByRole("table")).toBeVisible();
  await expect(page.getByText("読み込み中…")).toHaveCount(0);
  // カレンダーを開いた後に作られた予定でも、取り直して開ける
  const near = await seedEvent(E2E_GUILDS.admin.id, first, 0);
  const far = await seedEvent(E2E_GUILDS.admin.id, second, 7);
  for (const [title, eventId] of [
    [first, near.id],
    [second, far.id],
  ] as const) {
    await insertNotification(DATABASE_URL, {
      guildId: E2E_GUILDS.admin.id,
      title,
      eventId,
    });
  }

  await bell(page).click();
  await panel(page).getByRole("link", { name: first }).click();
  await expect(details(page, first)).toBeVisible();
  await expect(panel(page)).toHaveCount(0);
  await expect(badge(page)).toHaveText("1");
  // 閉じるアニメーションの後も、詳細は開いたまま
  await page.waitForTimeout(300);
  await expect(details(page, first)).toBeInViewport({ ratio: 0.95 });

  // 続けて別の月の予定も開ける
  await bell(page).click();
  await expect(details(page, first)).toHaveCount(0);
  await panel(page).getByRole("link", { name: second }).click();
  await expect(details(page, second)).toBeVisible();
  await expectMonth(page, far.date);
  await expect(badge(page)).toHaveCount(0);
});

test("すべて既読にしても、一覧を開いた後に届いたものは未読のまま残る", async ({
  page,
}) => {
  const name = `お知らせ ゴミ箱 ${stamp}`;
  const event = await seedEvent(E2E_GUILDS.admin.id, name, 0);
  await trashEvent(DATABASE_URL, event.id);
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: name,
    eventId: event.id,
  });
  // 一覧は 30 件ずつ。続きにある分も「すべて既読」の対象になる
  for (let i = 0; i < 30; i++) {
    await insertNotification(DATABASE_URL, {
      guildId: E2E_GUILDS.admin.id,
      title: `お知らせ ${i} ${stamp}`,
    });
  }
  await page.goto("/dashboard");
  await expect(badge(page)).toHaveText("31");
  await bell(page).click();
  const rows = panel(page).getByText("の日時が決まりました");
  await expect(rows).toHaveCount(30);
  const late = `お知らせ 後から ${stamp}`;
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: late,
  });
  const readAll = panel(page).getByRole("button", { name: "すべて既読にする" });
  await readAll.click();
  await expect(badge(page)).toHaveText("1");
  // 一覧も取り直され、後から届いたものだけが未読で出る
  await expect(
    panel(page).getByRole("listitem").filter({ hasText: "未読" }),
  ).toHaveText([new RegExp(late)]);

  // 続きを出すと、ゴミ箱の予定のお知らせがリンクにならずに出る
  await panel(page).getByRole("button", { name: "さらに表示" }).click();
  await expect(rows).toHaveCount(32);
  const trashed = panel(page).getByRole("listitem").filter({ hasText: name });
  await expect(trashed).toContainText("この予定は削除されています");
  await expect(trashed.getByRole("link")).toHaveCount(0);

  await readAll.click();
  await expect(badge(page)).toHaveCount(0);
  await expect(readAll).toBeDisabled();
});

test("お知らせが無いときと、取得・既読に失敗したときの表示", async ({
  page,
}) => {
  await page.goto("/dashboard");
  await bell(page).click();
  await expect(panel(page)).toContainText("お知らせはまだありません。");
  await expect(
    panel(page).getByRole("button", { name: "すべて既読にする" }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");

  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: `お知らせ 失敗 ${stamp}`,
  });
  await page.route("**/users/@me/notifications/read", (route) =>
    route.fulfill({
      status: 500,
      json: { error: "internal", message: "test" },
    }),
  );
  await page.reload();
  await expect(badge(page)).toHaveText("1");
  await bell(page).click();
  await panel(page).getByRole("listitem").getByRole("button").click();
  await expect(panel(page).getByRole("alert")).toContainText(
    "既読にできませんでした",
  );
  await expect(badge(page)).toHaveText("1");
  await expect(panel(page).getByText("未読")).toHaveCount(1);
});

test("英語でも表示できる", async ({ page }) => {
  await insertNotification(DATABASE_URL, {
    guildId: E2E_GUILDS.admin.id,
    title: `Camp ${stamp}`,
    minutesAgo: 60,
  });
  await page.goto("/dashboard");
  await page
    .getByRole("combobox", { name: "Language / 言語" })
    .selectOption("en");
  await page
    .getByRole("button", { name: "Your notifications (1 unread)" })
    .click();
  const dialog = page.getByRole("dialog", { name: "Your notifications" });
  const item = dialog.getByRole("listitem");
  await expect(item).toContainText(`A time was chosen for “Camp ${stamp}”`);
  await expect(item).toContainText("Oct 1, 2099, 20:00");
  await expect(item).toContainText("This event has been deleted");
  await expect(item).toContainText("1 hour ago");
  await expect(
    dialog.getByRole("button", { name: "Mark all as read" }),
  ).toBeEnabled();
});

test.describe("スマホ", () => {
  test.use({ viewport: { width: 375, height: 812 }, hasTouch: true });

  test("シートで開き、押した予定の詳細がカレンダーで開く", async ({ page }) => {
    const name = `お知らせ スマホ ${stamp}`;
    const event = await seedEvent(E2E_GUILDS.admin.id, name, 3);
    await insertNotification(DATABASE_URL, {
      guildId: E2E_GUILDS.admin.id,
      title: name,
      eventId: event.id,
    });
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    await expect(page.getByRole("table")).toBeVisible();
    await expect(badge(page)).toHaveText("1");
    // 🔔 を足しても、幅の狭い画面でヘッダーがはみ出さない
    for (const width of [320, 360, 375]) {
      await page.setViewportSize({ width, height: 812 });
      expect(
        await page.evaluate(() => {
          const header = document.querySelector("header");
          return (
            document.documentElement.scrollWidth <= innerWidth &&
            header !== null &&
            header.scrollWidth <= header.clientWidth
          );
        }),
      ).toBe(true);
    }

    await bell(page).tap();
    const sheet = page.locator('[data-slot="sheet-content"]');
    await expect(sheet).toBeVisible();
    await expect(sheet).toHaveAccessibleName("自分宛てのお知らせ");
    await sheet.getByRole("link").tap();
    await expect(sheet).toHaveCount(0);
    await expect(details(page, name)).toBeVisible();
    await expectMonth(page, event.date);
    await expect(badge(page)).toHaveCount(0);
  });
});
