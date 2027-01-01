import { expect, type Page, test } from "@playwright/test";
import { ATTACHMENT_MOCK_URL } from "./attachment-storage";
import {
  calendarToday,
  dayCell,
  eventOn,
  isoDate,
  neighborDay,
  openEventPopover,
  openEventTab,
} from "./calendar";
import { setBotJoined } from "./discord-mock";
import { DATABASE_URL } from "./env";
import { E2E_GUILDS, E2E_USER } from "./fixtures";
import { addGuild, deleteEventsNamed, insertEvent, removeGuild } from "./seed";

// 参加している全サーバーの予定をまとめて見る「すべての予定」(#98)。
// 管理権限のあるギルド (admin) と、restricted で一般メンバーのギルド (member) の予定が
// 1 つのカレンダーに出て、凡例で絞り込め、ポップオーバーからそのサーバーへ移動できる。
// 予定は、編集できるサーバー (admin など) を保存先に選んで作成できる (#490)。既存の予定の編集はできない

test.describe.configure({ mode: "serial" });

// 他のテストと同じ DB を使うので、実行ごとに違う名前にして最後に消す
// (list-view.spec.ts は admin ギルドの当月に予定が無いことを前提にしている)
const stamp = Date.now().toString(36);
const adminTitle = `E2E 横断 ${stamp} admin`;
const memberTitle = `E2E 横断 ${stamp} member`;
const yearEndTitle = `E2E 横断 ${stamp} 年越し`;
// 横断カレンダーから作成する予定 (#490)
const createdTitle = `E2E 横断 ${stamp} 作成`;
const hiddenTitle = `E2E 横断 ${stamp} 非表示`;
const attachmentTitle = `E2E 横断 ${stamp} 添付`;
const englishTitle = `E2E 横断 ${stamp} mobile`;

/** 保存先を選ぶポップオーバーの名前 */
const PICKER = "保存先のサーバーを選択";

test.afterAll(async () => {
  await deleteEventsNamed(DATABASE_URL, [
    adminTitle,
    memberTitle,
    yearEndTitle,
    createdTitle,
    hiddenTitle,
    attachmentTitle,
    englishTitle,
  ]);
});

test.beforeEach(async ({ page }) => {
  // 23 時台は既定の「次の正時」が翌日になり、ここで作った予定が翌日のセル (予定の無い日として
  // クリックする) を埋めてしまうので、日本時間の正午で確認する (#559)
  const noon = new Date();
  noon.setUTCHours(3, 0, 0, 0);
  await page.clock.setFixedTime(noon);
});

/** 日付セルの下端付近をクリックする (セルの中央だと、同じ日に置いた予定に当たることがある) */
async function clickDayCell(page: Page, date: Date) {
  const box = await dayCell(page, date).boundingBox();
  if (!box) throw new Error("日付セルが表示されていません");
  await page.mouse.click(box.x + box.width / 2, box.y + box.height - 10);
}

/**
 * 自分の権限の応答を差し替える。`true` / `false` は `can_edit_events` だけを書き換え、`"fail"` は取得の失敗にする。
 * 実際に作成できるかは api が決めるので、ここで確かめるのは横断カレンダーの出し分けだけ
 */
async function overridePermissions(
  page: Page,
  verdict: (guildId: string) => boolean | "fail",
) {
  await page.route(
    /\/local\/api\/guilds\/\d+\/@me\/permissions$/,
    async (route) => {
      const guildId =
        /\/guilds\/(\d+)\//.exec(route.request().url())?.[1] ?? "";
      const result = verdict(guildId);
      if (result === "fail") {
        await route.fulfill({
          status: 403,
          json: { error: "forbidden", message: "e2e: permissions unavailable" },
        });
        return;
      }
      const response = await route.fetch();
      await route.fulfill({
        response,
        json: { ...(await response.json()), can_edit_events: result },
      });
    },
  );
}

test("両方のサーバーの予定がまとめて表示され、編集できないサーバーは保存先に出ない", async ({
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

  // 保存先に選べるのは予定を編集できるサーバーだけ (member は restricted で権限が無い)
  await page.getByRole("button", { name: "新規作成" }).click();
  const picker = page.getByRole("dialog", { name: PICKER });
  await expect(
    picker.getByRole("button", { name: E2E_GUILDS.admin.name }),
  ).toBeVisible();
  await expect(
    picker.getByRole("button", { name: E2E_GUILDS.member.name }),
  ).toHaveCount(0);
  // 選ばずに閉じれば何も開かない
  await page.keyboard.press("Escape");
  await expect(picker).toBeHidden();
  await expect(page.getByRole("dialog")).toHaveCount(0);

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

test("保存先を選んで作成でき、選んだサーバーの既定の通知と権限で作成画面が開く", async ({
  page,
}) => {
  // polls ギルドだけ既定の事前通知を変えておく (admin は 1 日前と 1 時間前のまま)
  const pollsConfig = `/local/api/guilds/${E2E_GUILDS.polls.id}/config`;
  const before = (await (await page.request.get(pollsConfig)).json()) as {
    restricted: boolean;
    default_notifications: unknown[];
  };
  const changed = await page.request.put(pollsConfig, {
    data: {
      restricted: before.restricted,
      default_notifications: [{ num: 45, unit: "minutes" }],
    },
  });
  expect(changed.status(), await changed.text()).toBe(200);
  try {
    await page.goto("/dashboard/all");
    await expect(page.getByRole("table")).toBeVisible();
    const create = page.getByRole("button", { name: "新規作成" });
    const picker = page.getByRole("dialog", { name: PICKER });
    const form = page.getByRole("dialog", { name: "予定を作成" });
    const nums = form.getByLabel("通知のタイミング (数値)");
    const discord = form.getByRole("checkbox", {
      name: "Discord のイベントとしても作成する",
    });

    // polls: このサーバーの既定の通知 (45 分前の 1 件)
    await create.click();
    await picker.getByRole("button", { name: E2E_GUILDS.polls.name }).click();
    await expect(form).toContainText(`保存先: ${E2E_GUILDS.polls.name}`);
    await expect(nums).toHaveCount(1);
    await expect(nums).toHaveValue("45");
    await form.getByRole("button", { name: "キャンセル" }).click();
    await expect(form).toBeHidden();

    // Bot に「イベントの作成」権限が無いサーバー: 前に開いたサーバーの値を引きずらず、連携は選べない
    await create.click();
    await picker
      .getByRole("button", { name: E2E_GUILDS.noEventsPerm.name })
      .click();
    await expect(form).toContainText(`保存先: ${E2E_GUILDS.noEventsPerm.name}`);
    await expect(nums).toHaveCount(2);
    await expect(discord).toBeDisabled();
    await expect(
      form.getByText("Bot に「イベントの作成」権限がないため利用できません"),
    ).toBeVisible();
    await form.getByRole("button", { name: "キャンセル" }).click();
    await expect(form).toBeHidden();

    // admin: 既定の通知は 2 件で、Discord 連携も選べる。作成するとそのままカレンダーに出る
    await create.click();
    await picker.getByRole("button", { name: E2E_GUILDS.admin.name }).click();
    await expect(form).toContainText(`保存先: ${E2E_GUILDS.admin.name}`);
    await expect(nums).toHaveCount(2);
    await expect(discord).toBeEnabled();
    await form.getByLabel("タイトル").fill(createdTitle);
    const created = page.waitForResponse(
      (res) =>
        res.url().endsWith(`/local/api/events/${E2E_GUILDS.admin.id}`) &&
        res.request().method() === "POST",
    );
    await form.getByRole("button", { name: "作成", exact: true }).click();
    const response = await created;
    expect(response.status()).toBe(201);
    expect(await response.json()).toMatchObject({
      guild_id: E2E_GUILDS.admin.id,
      name: createdTitle,
      notifications: [
        { num: 1, unit: "days" },
        { num: 1, unit: "hours" },
      ],
    });
    await expect(form).toBeHidden();
    // 画面を移動せずに反映され、予定のポップオーバーにも保存先のサーバー名が出る
    await expect(page).toHaveURL(/\/dashboard\/all$/);
    const popover = await openEventPopover(page, createdTitle);
    await expect(popover).toContainText(E2E_GUILDS.admin.name);
  } finally {
    await page.request.put(pollsConfig, {
      data: {
        restricted: before.restricted,
        default_notifications: before.default_notifications,
      },
    });
  }
});

test("日付のクリックと n キーからも保存先を選べて、選んだ日付で作成画面が開く", async ({
  page,
}) => {
  await page.goto("/dashboard/all");
  await expect(page.getByRole("table")).toBeVisible();
  await expect(page.getByRole("button", { name: "新規作成" })).toBeEnabled();
  const target = await neighborDay(page, await calendarToday(page));
  const date = isoDate(target).replaceAll("-", "/");
  const picker = page.getByRole("dialog", { name: PICKER });
  const form = page.getByRole("dialog", { name: "予定を作成" });

  // 日付のクリック: 選んだ日を出して保存先を選ばせる (サーバーのカレンダーのクイック追加は開かない)
  await clickDayCell(page, target);
  await expect(picker).toContainText(date);
  await expect(
    page.getByRole("dialog", { name: "予定をクイック追加" }),
  ).toHaveCount(0);
  await picker.getByRole("button", { name: E2E_GUILDS.admin.name }).click();
  await expect(form).toContainText(`保存先: ${E2E_GUILDS.admin.name}`);
  await expect(form.getByLabel("開始日")).toContainText(date);
  await expect(form.getByRole("checkbox", { name: "終日" })).toBeChecked();
  await form.getByRole("button", { name: "キャンセル" }).click();
  await expect(form).toBeHidden();

  // n キー: 「新規作成」と同じ
  await page.keyboard.press("n");
  await expect(picker).toBeVisible();
  // ポップオーバーを開いている間は、ほかのショートカットで画面を切り替えない。
  // 開いた直後のようにフォーカスがポップオーバーの外にあっても同じ
  await page.evaluate(() => {
    if (document.activeElement instanceof HTMLElement)
      document.activeElement.blur();
  });
  await page.keyboard.press("d");
  await expect(
    page.getByRole("tab", { name: "日", exact: true }),
  ).toHaveAttribute("aria-selected", "false");
  await picker.getByRole("button", { name: E2E_GUILDS.polls.name }).click();
  await expect(form).toContainText(`保存先: ${E2E_GUILDS.polls.name}`);
  await form.getByRole("button", { name: "キャンセル" }).click();
  await expect(form).toBeHidden();
});

test("予定を編集できるサーバーが 1 つだけなら、保存先を選ばずに作成画面が開く", async ({
  page,
}) => {
  await overridePermissions(page, (id) => id === E2E_GUILDS.admin.id);
  await page.goto("/dashboard/all");
  await expect(page.getByRole("table")).toBeVisible();
  const form = page.getByRole("dialog", { name: "予定を作成" });

  await page.getByRole("button", { name: "新規作成" }).click();
  await expect(form).toContainText(`保存先: ${E2E_GUILDS.admin.name}`);
  await expect(page.getByRole("dialog", { name: PICKER })).toHaveCount(0);
  await form.getByRole("button", { name: "キャンセル" }).click();
  await expect(form).toBeHidden();

  // 日付のクリックからも同じ
  const target = await neighborDay(page, await calendarToday(page));
  await clickDayCell(page, target);
  await expect(form).toContainText(`保存先: ${E2E_GUILDS.admin.name}`);
  await expect(form.getByLabel("開始日")).toContainText(
    isoDate(target).replaceAll("-", "/"),
  );
  await expect(page.getByRole("dialog", { name: PICKER })).toHaveCount(0);
  await form.getByRole("button", { name: "キャンセル" }).click();
});

test("どのサーバーも編集できなければ作成の導線を出さない", async ({ page }) => {
  await overridePermissions(page, () => false);
  const checked = page.waitForResponse((res) =>
    res
      .url()
      .endsWith(`/local/api/guilds/${E2E_GUILDS.reinvited.id}/@me/permissions`),
  );
  await page.goto("/dashboard/all");
  await expect(page.getByRole("table")).toBeVisible();
  await checked;
  await expect(page.getByRole("button", { name: "新規作成" })).toHaveCount(0);

  // ショートカットと日付のクリックでも何も開かない (続けて押したキーは効く)
  await page.keyboard.press("n");
  await clickDayCell(page, await neighborDay(page, await calendarToday(page)));
  await page.keyboard.press("w");
  await expect(
    page.getByRole("tab", { name: "週", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test("権限を取得できなかったサーバーだけを保存先から外し、ほかのサーバーには作成できる", async ({
  page,
}) => {
  await overridePermissions(page, (id) =>
    id === E2E_GUILDS.admin.id ? "fail" : true,
  );
  await page.goto("/dashboard/all");
  await expect(page.getByRole("table")).toBeVisible();
  await page.getByRole("button", { name: "新規作成" }).click();
  const picker = page.getByRole("dialog", { name: PICKER });
  await expect(
    picker.getByRole("button", { name: E2E_GUILDS.polls.name }),
  ).toBeVisible();
  await expect(
    picker.getByRole("button", { name: E2E_GUILDS.admin.name }),
  ).toHaveCount(0);
  // 取得できたサーバーは、権限の応答を書き換えただけの member も含めて並ぶ
  await expect(
    picker.getByRole("button", { name: E2E_GUILDS.member.name }),
  ).toBeVisible();

  // 表示だけ編集できることにしても、作成できるかは api が決める (restricted で権限が無いので 403)
  await picker.getByRole("button", { name: E2E_GUILDS.member.name }).click();
  const form = page.getByRole("dialog", { name: "予定を作成" });
  await form.getByLabel("タイトル").fill(`${createdTitle} 拒否`);
  const rejected = page.waitForResponse(
    (res) =>
      res.url().endsWith(`/local/api/events/${E2E_GUILDS.member.id}`) &&
      res.request().method() === "POST",
  );
  await form.getByRole("button", { name: "作成", exact: true }).click();
  expect((await rejected).status()).toBe(403);
  await expect(form.getByRole("alert")).toBeVisible();
  await form.getByRole("button", { name: "キャンセル" }).click();
  await page.getByRole("button", { name: "破棄して閉じる" }).click();
  await expect(form).toBeHidden();
  await expect(eventOn(page, `${createdTitle} 拒否`)).toHaveCount(0);
});

test("凡例で隠したサーバーに作成すると知らせが出て、その場で表示に戻せる", async ({
  page,
}) => {
  await page.goto("/dashboard/all");
  await expect(eventOn(page, adminTitle)).toBeVisible();
  const chip = page
    .getByRole("list", { name: "サーバーの凡例" })
    .getByRole("button", { name: E2E_GUILDS.admin.name });
  await chip.click();
  await expect(chip).toHaveAttribute("aria-pressed", "false");
  await expect(eventOn(page, adminTitle)).toHaveCount(0);

  await page.getByRole("button", { name: "新規作成" }).click();
  // 隠していることは、選ぶ前にも分かる
  const destination = page
    .getByRole("dialog", { name: PICKER })
    .getByRole("button", { name: E2E_GUILDS.admin.name });
  await expect(destination).toContainText("非表示中");
  await destination.click();
  const form = page.getByRole("dialog", { name: "予定を作成" });
  await form.getByLabel("タイトル").fill(hiddenTitle);
  // 保存の応答を待たずに閉じても、作成された予定の知らせは出る
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(
    `**/local/api/events/${E2E_GUILDS.admin.id}`,
    async (route) => {
      if (route.request().method() === "POST") await held;
      await route.continue();
    },
  );
  await form.getByRole("button", { name: "作成", exact: true }).click();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "破棄して閉じる" }).click();
  await expect(form).toBeHidden();
  await expect(page.getByRole("status")).toHaveCount(0);
  release();

  // 隠しているサーバーなのでカレンダーには出ず、その旨を知らせる
  const notice = page.getByRole("status").filter({ hasText: hiddenTitle });
  await expect(notice).toContainText(E2E_GUILDS.admin.name);
  await expect(notice).toContainText("非表示にしているため");
  await expect(eventOn(page, hiddenTitle)).toHaveCount(0);

  await notice.getByRole("button", { name: "このサーバーを表示" }).click();
  await expect(notice).toHaveCount(0);
  await expect(chip).toHaveAttribute("aria-pressed", "true");
  await expect(eventOn(page, hiddenTitle)).toBeVisible();
  await expect(eventOn(page, adminTitle)).toBeVisible();
});

test("添付の送信だけ失敗しても二重に作成せず、作成した予定をその場で削除できる", async ({
  page,
}) => {
  await page.goto("/dashboard/all");
  await expect(page.getByRole("table")).toBeVisible();
  await page.getByRole("button", { name: "新規作成" }).click();
  await page
    .getByRole("dialog", { name: PICKER })
    .getByRole("button", { name: E2E_GUILDS.admin.name })
    .click();
  const form = page.getByRole("dialog", { name: "予定を作成" });
  await form.getByLabel("タイトル").fill(attachmentTitle);
  await openEventTab(form, "添付・共有");
  await form.getByLabel("ファイルを添付", { exact: true }).setInputFiles({
    name: "資料.pdf",
    mimeType: "application/pdf",
    buffer: Buffer.from("%PDF-1.7\n横断カレンダー\n%%EOF"),
  });
  await page.route(`${ATTACHMENT_MOCK_URL}/**`, async (route) => {
    if (route.request().method() === "PUT") await route.abort();
    else await route.continue();
  });
  const eventsApi = `/local/api/events/${E2E_GUILDS.admin.id}`;
  const writes: string[] = [];
  page.on("request", (request) => {
    const path = new URL(request.url()).pathname;
    if (
      (path === eventsApi && request.method() === "POST") ||
      (/^\/local\/api\/events\/\d+\/\d+$/.test(path) &&
        request.method() !== "GET")
    ) {
      writes.push(request.method());
    }
  });
  const created = page.waitForResponse(
    (res) => res.url().endsWith(eventsApi) && res.request().method() === "POST",
  );
  await form.getByRole("button", { name: "作成", exact: true }).click();
  const event = (await (await created).json()) as { id: number };

  // 予定は保存済みなので編集に切り替わり、押し直しても作成し直さない (同じ予定の更新になる)
  const edit = page.getByRole("dialog", { name: "予定を編集" });
  await expect(
    edit.getByText("予定は保存済みです。", { exact: false }),
  ).toBeVisible();
  await expect(edit).toContainText(`保存先: ${E2E_GUILDS.admin.name}`);
  const updated = page.waitForResponse(
    (res) =>
      res.url().endsWith(`${eventsApi}/${event.id}`) &&
      res.request().method() === "PUT",
  );
  await edit.getByRole("button", { name: "保存", exact: true }).click();
  expect((await updated).status()).toBe(200);
  await expect(
    edit.getByRole("button", { name: "添付を再試行" }),
  ).toBeEnabled();
  expect(writes).toEqual(["POST", "PUT"]);

  // 「削除」で、作成した予定を取り消せる
  await edit.getByRole("button", { name: "削除", exact: true }).click();
  const confirmation = page.getByRole("alertdialog");
  await expect(confirmation).toContainText(attachmentTitle);
  // 削除は scope をクエリに付けて送る
  const deleted = page.waitForResponse(
    (res) =>
      new URL(res.url()).pathname === `${eventsApi}/${event.id}` &&
      res.request().method() === "DELETE",
  );
  await confirmation.getByRole("button", { name: "削除", exact: true }).click();
  expect((await deleted).status()).toBe(204);
  await expect(edit).toBeHidden();
  await expect(eventOn(page, attachmentTitle)).toHaveCount(0);
  // 削除に失敗したときの知らせは出ていない (Next のルート読み上げ用の alert は main の外にある)
  await expect(page.getByRole("main").getByRole("alert")).toHaveCount(0);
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

  test("英語表示でも、日付のタップから保存先を選んで作成できる", async ({
    page,
  }) => {
    await page.addInitScript(() =>
      localStorage.setItem("discalendar-language", "en"),
    );
    await page.goto("/dashboard/all");
    await expect(page.getByRole("table")).toBeVisible();
    // 「新規作成」は凡例と同じ行に並び、画面の幅からはみ出さない
    const create = page.getByRole("button", { name: "New event", exact: true });
    await expect(create).toBeEnabled();
    await expect(create).toBeInViewport({ ratio: 1 });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);

    // 予定の無い日の、セルの下端をタップする (今日はこのファイルで作った予定で埋まっている)
    const target = await neighborDay(page, await calendarToday(page));
    const box = await dayCell(page, target).boundingBox();
    if (!box) throw new Error("日付セルが表示されていません");
    await page.touchscreen.tap(box.x + box.width / 2, box.y + box.height - 10);
    const picker = page.getByRole("dialog", {
      name: "Choose a server to save to",
    });
    await expect(picker).toBeInViewport({ ratio: 1 });
    await expect(
      picker.getByRole("button", { name: E2E_GUILDS.member.name }),
    ).toHaveCount(0);
    await picker.getByRole("button", { name: E2E_GUILDS.admin.name }).tap();
    const form = page.getByRole("dialog", { name: "Create event" });
    await expect(form).toContainText(`Save to: ${E2E_GUILDS.admin.name}`);
    await form
      .getByRole("textbox", { name: "Title", exact: true })
      .fill(englishTitle);
    await form.getByRole("button", { name: "Create", exact: true }).tap();
    await expect(form).toBeHidden();
    await expect(eventOn(page, englishTitle)).toBeVisible();
  });
});
