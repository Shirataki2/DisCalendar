import { expect, type Page, test } from "@playwright/test";
import { calendarToday, eventOn, isoDate, openEventPopover } from "./calendar";
import { setBotJoined } from "./discord-mock";
import { DATABASE_URL } from "./env";
import { E2E_GUILDS, E2E_USER } from "./fixtures";
import { addGuild, deleteEventsNamed, insertEvent, removeGuild } from "./seed";

// 参加している全サーバーの予定をまとめて見る「すべての予定」(#98)。
// 管理権限のあるギルド (admin) と、restricted で一般メンバーのギルド (member) の予定が
// 1 つのカレンダーに出て、凡例で絞り込め、ポップオーバーからそのサーバーへ移動できる。閲覧のみで作成はできない

test.describe.configure({ mode: "serial" });

// 他のテストと同じ DB を使うので、実行ごとに違う名前にして最後に消す
// (list-view.spec.ts は admin ギルドの当月に予定が無いことを前提にしている)
const stamp = Date.now().toString(36);
const adminTitle = `E2E 横断 ${stamp} admin`;
const memberTitle = `E2E 横断 ${stamp} member`;
const yearEndTitle = `E2E 横断 ${stamp} 年越し`;

test.afterAll(async () => {
  await deleteEventsNamed(DATABASE_URL, [
    adminTitle,
    memberTitle,
    yearEndTitle,
  ]);
});

test("両方のサーバーの予定がまとめて表示され、作成はできない", async ({
  page,
}) => {
  // 予定を仕込む。admin ギルドは API で、member ギルドは restricted で API が 403 を返すので DB に直接入れる
  await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
  const today = isoDate(await calendarToday(page));
  const created = await page.request.post(
    `/local/api/events/${E2E_GUILDS.admin.id}`,
    {
      data: {
        name: adminTitle,
        description: null,
        notifications: [],
        color: "#F44336",
        is_all_day: false,
        start_at: `${today}T10:00:00`,
        end_at: `${today}T11:00:00`,
        discord_scheduled_event: false,
      },
    },
  );
  expect(created.status(), await created.text()).toBe(201);
  await insertEvent(DATABASE_URL, E2E_GUILDS.member.id, {
    name: memberTitle,
    start_at: `${today}T13:00:00`,
    end_at: `${today}T14:00:00`,
  });

  await page.goto("/dashboard/all");
  await expect(
    page.getByRole("heading", { name: "すべての予定" }),
  ).toBeVisible();
  await expect(page.getByRole("table")).toBeVisible();
  await expect(eventOn(page, adminTitle)).toBeVisible();
  await expect(eventOn(page, memberTitle)).toBeVisible();
  await expect(page.getByRole("button", { name: "新規作成" })).toHaveCount(0);

  // 凡例に両方のサーバーが出ている
  const legend = page.getByRole("list", { name: "サーバーの凡例" });
  await expect(
    legend.getByRole("button", { name: E2E_GUILDS.admin.name }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(
    legend.getByRole("button", { name: E2E_GUILDS.member.name }),
  ).toHaveAttribute("aria-pressed", "true");
});

test("凡例のチップでサーバーごとに表示を絞り込める", async ({ page }) => {
  await page.goto("/dashboard/all");
  await expect(eventOn(page, memberTitle)).toBeVisible();

  const chip = page
    .getByRole("list", { name: "サーバーの凡例" })
    .getByRole("button", { name: E2E_GUILDS.member.name });
  await chip.click();
  await expect(chip).toHaveAttribute("aria-pressed", "false");
  await expect(eventOn(page, memberTitle)).toHaveCount(0);
  await expect(eventOn(page, adminTitle)).toBeVisible();

  await chip.click();
  await expect(chip).toHaveAttribute("aria-pressed", "true");
  await expect(eventOn(page, memberTitle)).toBeVisible();
});

// 隠したサーバーの記憶 (#163)。localStorage はテストごとの browser context で分かれるので、
// 再読込 (同じ context) で残ること・他のテストに持ち越さないことの両方が成り立つ
const HIDDEN_GUILDS_KEY = "discalendar-all-events-hidden-guilds";

async function storedHiddenGuildIds(page: Page): Promise<unknown> {
  return await page.evaluate((key) => {
    const raw = localStorage.getItem(key);
    return raw === null ? null : JSON.parse(raw);
  }, HIDDEN_GUILDS_KEY);
}

test("隠したサーバーは再読込しても隠れたままで、「すべて表示」で戻せる", async ({
  page,
}) => {
  await page.goto("/dashboard/all");
  await expect(eventOn(page, memberTitle)).toBeVisible();
  const legend = page.getByRole("list", { name: "サーバーの凡例" });
  const chip = legend.getByRole("button", { name: E2E_GUILDS.member.name });
  const showAll = page.getByRole("button", { name: "すべて表示" });
  // 何も隠していなければ件数もリセットも出ない
  await expect(page.getByText(/サーバーを非表示中/)).toHaveCount(0);
  await expect(showAll).toHaveCount(0);

  await chip.click();
  await expect(chip).toHaveAttribute("aria-pressed", "false");
  await expect(page.getByText("1 サーバーを非表示中")).toBeVisible();
  expect(await storedHiddenGuildIds(page)).toEqual([E2E_GUILDS.member.id]);

  await page.reload();
  await expect(eventOn(page, adminTitle)).toBeVisible();
  await expect(chip).toHaveAttribute("aria-pressed", "false");
  await expect(eventOn(page, memberTitle)).toHaveCount(0);
  await expect(page.getByText("1 サーバーを非表示中")).toBeVisible();

  await showAll.click();
  await expect(chip).toHaveAttribute("aria-pressed", "true");
  await expect(eventOn(page, memberTitle)).toBeVisible();
  await expect(showAll).toHaveCount(0);
  expect(await storedHiddenGuildIds(page)).toEqual([]);

  await page.reload();
  await expect(eventOn(page, memberTitle)).toBeVisible();
  await expect(chip).toHaveAttribute("aria-pressed", "true");
});

test("Bot が参加しなくなったサーバーの記憶は、次に開いたときに消える", async ({
  page,
}) => {
  const left = E2E_GUILDS.invitable;
  // 一時的に Bot が参加している状態にする (bot/ が guilds に行を入れ、Discord 側も参加済み)
  // 準備が途中で失敗しても finally で戻す (他のテストと DB・Discord モックを共有している)
  try {
    await addGuild(DATABASE_URL, left);
    await setBotJoined(left.id, true);
    await page.goto("/dashboard/all");
    const legend = page.getByRole("list", { name: "サーバーの凡例" });
    await expect(page.getByRole("table")).toBeVisible();
    // スマホ幅でなくても 1 行からあふれることがあるので、凡例を開いてから押す
    const expand = page.getByRole("button", {
      name: /^他 \d+ サーバーを表示$/,
    });
    if (await expand.isVisible()) await expand.click();
    await legend.getByRole("button", { name: left.name }).click();
    await legend.getByRole("button", { name: E2E_GUILDS.member.name }).click();
    await expect(page.getByText("2 サーバーを非表示中")).toBeVisible();
    expect(await storedHiddenGuildIds(page)).toEqual([
      left.id,
      E2E_GUILDS.member.id,
    ]);

    // Bot が退出した (guilds から行が消えた) 状態で開き直す
    await removeGuild(DATABASE_URL, left.id);
    await setBotJoined(left.id, false);
    await page.reload();
    await expect(page.getByRole("table")).toBeVisible();
    await expect(legend.getByRole("button", { name: left.name })).toHaveCount(
      0,
    );
    await expect(page.getByText("1 サーバーを非表示中")).toBeVisible();
    await expect
      .poll(() => storedHiddenGuildIds(page))
      .toEqual([E2E_GUILDS.member.id]);
  } finally {
    // 片方の復元が失敗しても、もう片方は試みる。finally で投げるとテスト本体の失敗を
    // 上書きしてしまうので、失敗はログに残すだけにする
    const restored = await Promise.allSettled([
      removeGuild(DATABASE_URL, left.id),
      setBotJoined(left.id, false),
    ]);
    for (const result of restored) {
      if (result.status === "rejected") {
        console.error("[e2e] 招待前の状態に戻せませんでした", result.reason);
      }
    }
  }
});

test("予定のポップオーバーにサーバー名が出て、そのサーバーのカレンダーへ移動できる", async ({
  page,
}) => {
  await page.goto("/dashboard/all");
  const popover = await openEventPopover(page, adminTitle);
  await expect(popover).toContainText(`作成:${E2E_USER.name}`);
  await expect(popover).toContainText(E2E_GUILDS.admin.name);
  // 閲覧のみ (編集の操作は無い)
  await expect(popover.getByRole("button", { name: "編集" })).toHaveCount(0);
  await expect(popover.getByRole("button", { name: "削除" })).toHaveCount(0);

  const link = popover.getByRole("link", {
    name: "このサーバーのカレンダーを開く",
  });
  await expect(link).toHaveAttribute(
    "href",
    new RegExp(
      `^/dashboard/${E2E_GUILDS.admin.id}\\?date=\\d{4}-\\d{2}-\\d{2}&event=\\d+$`,
    ),
  );
  await link.click();
  await expect(page).toHaveURL(
    new RegExp(
      `/dashboard/${E2E_GUILDS.admin.id}\\?date=\\d{4}-\\d{2}-\\d{2}&event=\\d+$`,
    ),
  );
  await expect(
    page.getByRole("main").getByText(E2E_GUILDS.admin.name),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "新規作成" })).toBeEnabled();
  await expect(
    page.getByRole("dialog").filter({ hasText: adminTitle }),
  ).toBeVisible();
});

test("当月外の年をまたぐ終日予定を、移動先でも開く", async ({ page }) => {
  await insertEvent(DATABASE_URL, E2E_GUILDS.admin.id, {
    name: yearEndTitle,
    start_at: "2026-12-31T00:00:00",
    end_at: "2027-01-01T00:00:00",
    is_all_day: true,
  });
  await page.clock.setFixedTime(new Date("2026-12-15T12:00:00+09:00"));
  await page.goto("/dashboard/all");

  const popover = await openEventPopover(page, yearEndTitle);
  const link = popover.getByRole("link", {
    name: "このサーバーのカレンダーを開く",
  });
  await expect(link).toHaveAttribute(
    "href",
    new RegExp(
      `^/dashboard/${E2E_GUILDS.admin.id}\\?date=2026-12-31&event=\\d+$`,
    ),
  );
  await link.click();

  await expect(page.getByText("2026年12月", { exact: true })).toBeVisible();
  const target = page.getByRole("dialog").filter({ hasText: yearEndTitle });
  await expect(target).toBeVisible();
  await expect(target.getByRole("button", { name: "編集" })).toBeVisible();

  const url = page.url();
  await deleteEventsNamed(DATABASE_URL, [yearEndTitle]);
  await page.goto(url);
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page.goto(`/dashboard/${E2E_GUILDS.admin.id}?date=invalid&event=1`);
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("サイドバーとサーバー選択画面から開ける", async ({ page }) => {
  await page.goto("/dashboard/all");
  const nav = page.getByRole("navigation", { name: "サイト内メニュー" });
  await expect(nav.getByRole("link", { name: "すべての予定" })).toHaveAttribute(
    "aria-current",
    "page",
  );
  // 「サーバー一覧」の配下の URL だが、こちらは現在地にしない
  await expect(
    nav.getByRole("link", { name: "サーバー一覧" }),
  ).not.toHaveAttribute("aria-current", "page");

  // サーバー選択画面のカード (サイドバーにも同名のリンクがあるので本文に絞る)
  await page.goto("/dashboard");
  await expect(
    page.getByRole("main").getByRole("link", { name: "すべての予定" }),
  ).toHaveAttribute("href", "/dashboard/all");
});

test.describe("スマホ幅", () => {
  test.use({ viewport: { width: 375, height: 812 }, hasTouch: true });

  test("凡例は 1 行に折り畳まれ、あふれたサーバーは開いてから選べる", async ({
    page,
  }) => {
    await page.goto("/dashboard/all");
    await expect(page.getByRole("table")).toBeVisible();
    const legend = page.getByRole("list", { name: "サーバーの凡例" });
    // 折り畳み時も先頭のチップとフォーカス枠を切らない。
    const first = legend.getByRole("button").first();
    const bounds = await legend.boundingBox();
    const chip = await first.boundingBox();
    if (!bounds || !chip) throw new Error("凡例の位置を取得できません");
    expect(chip.y + chip.height + 3).toBeLessThanOrEqual(
      bounds.y + bounds.height,
    );
    // 5 サーバーは 375px の 1 行に収まらないので、あふれた分の数を出す開閉ボタンが出る
    const expand = page.getByRole("button", {
      name: /^他 \d+ サーバーを表示$/,
    });
    await expect(expand).toHaveAttribute("aria-expanded", "false");
    const last = legend.getByRole("button", {
      name: E2E_GUILDS.reinvited.name,
    });
    await expect(last).not.toBeInViewport();

    await expand.click();
    await last.scrollIntoViewIfNeeded();
    await expect(last).toBeInViewport();
    const collapse = page.getByRole("button", { name: "凡例を折りたたむ" });
    await expect(collapse).toHaveAttribute("aria-expanded", "true");
    // 開いた状態でも絞り込みは効く
    await last.click();
    await expect(last).toHaveAttribute("aria-pressed", "false");
    await collapse.click();
    await expect(last).not.toBeInViewport();
  });
});
