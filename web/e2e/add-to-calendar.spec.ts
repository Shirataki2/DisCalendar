import { readFile } from "node:fs/promises";
import {
  type APIRequestContext,
  type BrowserContext,
  devices,
  expect,
  type Locator,
  type Page,
  test,
} from "@playwright/test";
import { eventOn, openEventPopover } from "./calendar";
import {
  BETTER_AUTH_SECRET,
  DATABASE_URL,
  STORAGE_STATE,
  WEB_URL,
} from "./env";
import { E2E_GUILDS } from "./fixtures";
import {
  createAdminSession,
  deleteEventsNamed,
  insertEvent,
  sessionCookie,
} from "./seed";

// 予定を自分の外部カレンダーに 1 件だけ追加する (#348)。
// 予定の詳細 (編集できる人はアイコン、できない人と横断カレンダーはボタン) と公開共有ページから、
// Google カレンダー / Outlook.com の予定作成画面を開く URL と、api が返す .ics の 3 通りで追加できる。
// 外部サービスには出ない (URL を検証し、開くところは応答を差し替える)。実際に外部カレンダーへ入るかは手元で確認する

test.describe.configure({ mode: "serial" });

const admin = E2E_GUILDS.admin.id;
const member = E2E_GUILDS.member.id;

// 他のテストと DB を共有するので、当月から離れた月に、実行ごとに違う名前で作って最後に消す
const stamp = Date.now().toString(36);
const timedName = `E2E 追加 ${stamp} 定例`;
const allDayName = `E2E 追加 ${stamp} 合宿`;
const sharedName = `E2E 追加 ${stamp} 公開`;
/** 作った予定が見える月の日付 (カレンダーの「今日」をここに固定して開く) */
const MONTH = new Date("2027-03-15T12:00:00+09:00");

const MENU = "自分のカレンダーに追加";
const NOTE =
  "いまの内容を 1 回だけ追加します。あとで予定が変更・削除されても、追加したカレンダーには反映されません。";

let api: APIRequestContext;
let timedId: number;
let sharedId: number;
let shareToken: string;

test.beforeAll(async ({ playwright }) => {
  api = await playwright.request.newContext({
    baseURL: WEB_URL,
    storageState: STORAGE_STATE,
  });
  const create = async (data: Record<string, unknown>) => {
    const response = await api.post(`/local/api/events/${admin}`, {
      data: { notifications: [], color: "#5865F2", ...data },
    });
    expect(response.status()).toBe(201);
    return (await response.json()).id as number;
  };
  timedId = await create({
    name: timedName,
    description: "持ち物: <資料> & 筆記用具\n2 行目",
    location: "https://meet.example.com/room?x=1&y=2",
    is_all_day: false,
    start_at: "2027-03-13T10:00:00",
    end_at: "2027-03-13T11:30:00",
  });
  sharedId = await create({
    name: sharedName,
    description: "どなたでも参加できます",
    location: "市民ホール",
    is_all_day: true,
    start_at: "2027-03-27T00:00:00",
    end_at: "2027-03-28T00:00:00",
  });
  const issued = await api.post(`/local/api/events/${admin}/${sharedId}/share`);
  expect(issued.status()).toBe(200);
  shareToken = (await issued.json()).token;
  // restricted で一般メンバーのサーバーには API から作れないので、DB に直接入れる。
  // 月表示で 1 つの帯に収まるよう、同じ週の中の 3 日間にする (週をまたぐと帯が 2 つに分かれる)
  await insertEvent(DATABASE_URL, member, {
    name: allDayName,
    is_all_day: true,
    start_at: "2027-03-16T00:00:00",
    end_at: "2027-03-18T00:00:00",
  });
});

test.afterAll(async () => {
  await deleteEventsNamed(DATABASE_URL, [timedName, allDayName, sharedName]);
  await api.dispose();
});

/** Google / Outlook への通信を外に出さず、空のページで応答する (開いた URL だけを確かめる) */
async function stubExternalCalendars(context: BrowserContext) {
  await context.route(
    /^https:\/\/(calendar\.google\.com|outlook\.live\.com)\//,
    (route) =>
      route.fulfill({
        status: 200,
        contentType: "text/html",
        body: "<title>stub</title>",
      }),
  );
}

/** メニューを開く。開いたあとも、元の画面 (詳細のポップオーバーなど) は閉じない */
async function openMenu(page: Page, scope: Page | Locator, label = MENU) {
  await scope.getByRole("button", { name: label, exact: true }).click();
  const menu = page.getByRole("menu");
  await expect(menu).toBeVisible();
  return menu;
}

/** 新しいタブで開く項目のリンク先 */
async function linkOf(menu: Locator, name: string): Promise<URL> {
  const item = menu.getByRole("menuitem", { name, exact: true });
  await expect(item).toHaveAttribute("target", "_blank");
  await expect(item).toHaveAttribute("rel", "noopener noreferrer");
  const href = await item.getAttribute("href");
  if (!href) throw new Error(`${name} にリンク先がありません`);
  return new URL(href);
}

/** .ics の項目を押してダウンロードし、ファイル名と中身 (折り返しを戻したもの) を返す */
async function downloadIcs(
  page: Page,
  menu: Locator,
  name = /\.ics をダウンロード/,
) {
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    menu.getByRole("menuitem", { name }).click(),
  ]);
  const body = await readFile(await download.path(), "utf8");
  return {
    filename: download.suggestedFilename(),
    lines: body.replace(/\r\n[ \t]/g, "").split("\r\n"),
  };
}

test("編集できる人は、詳細のアイコンから Google / Outlook / .ics の 3 通りで追加できる", async ({
  page,
  context,
}) => {
  await stubExternalCalendars(context);
  await page.goto(`/dashboard/${admin}?date=2027-03-13`);
  const popover = await openEventPopover(page, timedName);
  await expect(popover.getByRole("button", { name: "編集" })).toBeVisible();
  const menu = await openMenu(page, popover);
  await expect(popover).toBeVisible();
  // 購読ではないので、あとの変更が反映されないことを伝える
  await expect(menu).toContainText(NOTE);

  // 説明は HTML として渡すので記号をエスケープし、末尾にカレンダー画面のその予定へのリンクを入れる
  const body =
    "持ち物: &lt;資料&gt; &amp; 筆記用具<br>2 行目<br><br>" +
    `DisCalendar: ${WEB_URL}/dashboard/${admin}?date=2027-03-13&amp;event=${timedId}`;

  const google = await linkOf(menu, "Google カレンダー");
  expect(google.origin + google.pathname).toBe(
    "https://calendar.google.com/calendar/render",
  );
  expect(Object.fromEntries(google.searchParams)).toEqual({
    action: "TEMPLATE",
    text: timedName,
    // 10:00〜11:30 (JST) を UTC で渡す
    dates: "20270313T010000Z/20270313T023000Z",
    details: body,
    location: "https://meet.example.com/room?x=1&y=2",
  });

  const outlook = await linkOf(menu, "Outlook.com");
  expect(outlook.origin + outlook.pathname).toBe(
    "https://outlook.live.com/calendar/0/deeplink/compose",
  );
  expect(Object.fromEntries(outlook.searchParams)).toEqual({
    path: "/calendar/action/compose",
    rru: "addevent",
    startdt: "2027-03-13T01:00:00Z",
    enddt: "2027-03-13T02:30:00Z",
    subject: timedName,
    body,
    location: "https://meet.example.com/room?x=1&y=2",
  });

  // 押すと新しいタブで予定作成画面が開く
  const [googleTab] = await Promise.all([
    page.waitForEvent("popup"),
    menu.getByRole("menuitem", { name: "Google カレンダー" }).click(),
  ]);
  expect(googleTab.url()).toBe(google.href);
  await googleTab.close();
  await expect(popover).toBeVisible();
  const [outlookTab] = await Promise.all([
    page.waitForEvent("popup"),
    (await openMenu(page, popover))
      .getByRole("menuitem", { name: "Outlook.com" })
      .click(),
  ]);
  expect(outlookTab.url()).toBe(outlook.href);
  await outlookTab.close();

  // キーボードだけでも開いて選べる
  await popover.getByRole("button", { name: MENU, exact: true }).focus();
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("menuitem", { name: "Google カレンダー", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("ArrowDown");
  const [keyboardTab] = await Promise.all([
    page.waitForEvent("popup"),
    page.keyboard.press("Enter"),
  ]);
  expect(keyboardTab.url()).toBe(outlook.href);
  await keyboardTab.close();

  const ics = await downloadIcs(page, await openMenu(page, popover));
  expect(ics.filename).toBe(`${timedName}.ics`);
  expect(ics.lines).toContain(`UID:event-${timedId}@discalendar.app`);
  expect(ics.lines).toContain(`SUMMARY:${timedName}`);
  expect(ics.lines).toContain("DTSTART;TZID=Asia/Tokyo:20270313T100000");
  expect(ics.lines).toContain("DTEND;TZID=Asia/Tokyo:20270313T113000");
  expect(ics.lines.filter((line) => line === "BEGIN:VEVENT")).toHaveLength(1);
  expect(ics.lines.find((line) => line.startsWith("DESCRIPTION:"))).toContain(
    `/dashboard/${admin}?date=2027-03-13&event=${timedId}`,
  );
  // ダウンロードしてもページは離れず、詳細も開いたまま
  await expect(page).toHaveURL(new RegExp(`/dashboard/${admin}`));
  await expect(popover).toBeVisible();

  // 追加したリンクから開くと、その予定の詳細が開く
  await page.goto(`/dashboard/${admin}?date=2027-03-13&event=${timedId}`);
  await expect(
    page.getByRole("dialog").filter({ hasText: timedName }),
  ).toBeVisible();
});

test("日本以外のタイムゾーンの端末でも、同じ時刻の URL になる", async ({
  browser,
}) => {
  const hrefs: Record<string, string[]> = {};
  for (const timezoneId of [
    "Asia/Tokyo",
    "America/Los_Angeles",
    "Pacific/Kiritimati",
  ]) {
    const context = await browser.newContext({
      storageState: STORAGE_STATE,
      locale: "ja-JP",
      timezoneId,
    });
    try {
      const page = await context.newPage();
      await page.goto(
        `${WEB_URL}/dashboard/${admin}?date=2027-03-13&event=${timedId}`,
      );
      const popover = page.getByRole("dialog").filter({ hasText: timedName });
      const menu = await openMenu(page, popover);
      hrefs[timezoneId] = [
        (await linkOf(menu, "Google カレンダー")).href,
        (await linkOf(menu, "Outlook.com")).href,
      ];
    } finally {
      await context.close();
    }
  }
  expect(new URL(hrefs["Asia/Tokyo"][0]).searchParams.get("dates")).toBe(
    "20270313T010000Z/20270313T023000Z",
  );
  expect(hrefs["America/Los_Angeles"]).toEqual(hrefs["Asia/Tokyo"]);
  expect(hrefs["Pacific/Kiritimati"]).toEqual(hrefs["Asia/Tokyo"]);
});

test("編集できない人と横断カレンダーでは、詳細のボタンから終日予定を追加できる", async ({
  page,
}) => {
  await page.clock.setFixedTime(MONTH);
  const link = new RegExp(
    `^DisCalendar: ${WEB_URL}/dashboard/${member}\\?date=2027-03-16&amp;event=\\d+$`,
  );

  /** 終日 3 日間 (3/16〜3/18)。外部カレンダーへは終了日の翌日 (排他的) で渡す */
  const expectAllDayLinks = async (menu: Locator) => {
    const google = (await linkOf(menu, "Google カレンダー")).searchParams;
    expect(google.get("dates")).toBe("20270316/20270319");
    expect(google.get("details")).toMatch(link);
    expect(google.has("location")).toBe(false);
    const outlook = (await linkOf(menu, "Outlook.com")).searchParams;
    expect(outlook.get("allday")).toBe("true");
    expect(outlook.get("startdt")).toBe("2027-03-16");
    expect(outlook.get("enddt")).toBe("2027-03-19");
    expect(outlook.get("body")).toMatch(link);
  };

  await page.goto(`/dashboard/${member}?date=2027-03-16`);
  let popover = await openEventPopover(page, allDayName);
  await expect(popover.getByRole("button", { name: "編集" })).toHaveCount(0);
  let menu = await openMenu(page, popover);
  await expectAllDayLinks(menu);
  const ics = await downloadIcs(page, menu);
  expect(ics.filename).toBe(`${allDayName}.ics`);
  expect(ics.lines).toContain("DTSTART;VALUE=DATE:20270316");
  expect(ics.lines).toContain("DTEND;VALUE=DATE:20270319");
  expect(ics.lines.some((line) => line.startsWith("RRULE"))).toBe(false);

  await page.goto("/dashboard/all");
  popover = await openEventPopover(page, allDayName);
  await expect(popover).toContainText(E2E_GUILDS.member.name);
  menu = await openMenu(page, popover);
  await expectAllDayLinks(menu);
});

test("公開共有ページから、未ログインのまま 3 通りで追加できる", async ({
  browser,
  playwright,
}) => {
  const anonymous = await browser.newContext({
    storageState: { cookies: [], origins: [] },
    locale: "ja-JP",
    timezoneId: "Asia/Tokyo",
  });
  try {
    const page = await anonymous.newPage();
    await page.goto(`${WEB_URL}/share/${shareToken}`);
    await expect(page.getByRole("heading", { name: sharedName })).toBeVisible();
    const menu = await openMenu(page, page);
    await expect(menu).toContainText(NOTE);

    // リンク先はカレンダー画面ではなく共有ページ (閲覧者はメンバーとは限らない)
    const body = `どなたでも参加できます<br><br>DisCalendar: ${WEB_URL}/share/${shareToken}`;
    const google = (await linkOf(menu, "Google カレンダー")).searchParams;
    expect(Object.fromEntries(google)).toEqual({
      action: "TEMPLATE",
      text: sharedName,
      // 終日 2 日間 (3/27〜3/28)
      dates: "20270327/20270329",
      details: body,
      location: "市民ホール",
    });
    const outlook = (await linkOf(menu, "Outlook.com")).searchParams;
    expect(Object.fromEntries(outlook)).toEqual({
      path: "/calendar/action/compose",
      rru: "addevent",
      startdt: "2027-03-27",
      enddt: "2027-03-29",
      allday: "true",
      subject: sharedName,
      body,
      location: "市民ホール",
    });

    const ics = await downloadIcs(page, menu);
    expect(ics.filename).toBe(`${sharedName}.ics`);
    expect(ics.lines).toContain(`SUMMARY:${sharedName}`);
    expect(ics.lines).toContain("DTSTART;VALUE=DATE:20270327");
    expect(ics.lines).toContain("DTEND;VALUE=DATE:20270329");
    expect(ics.lines).toContain("LOCATION:市民ホール");
    expect(ics.lines.find((line) => line.startsWith("DESCRIPTION:"))).toContain(
      `/share/${shareToken}`,
    );
    // 共有ページに出していない情報 (予定の ID・サーバーの ID) は入らない
    const text = ics.lines.join("\n");
    expect(text).toMatch(/^UID:share-[0-9a-f]{32}@discalendar\.app$/m);
    expect(text).not.toContain(`event-${sharedId}@`);
    expect(text).not.toContain(admin);
    await expect(page).toHaveURL(`${WEB_URL}/share/${shareToken}`);
  } finally {
    await anonymous.close();
  }

  // .ics は共有リンクと同じ条件でしか取れない。メンバー向けの .ics は未ログインでは取れない
  const request = await playwright.request.newContext({
    baseURL: WEB_URL,
    storageState: { cookies: [], origins: [] },
  });
  try {
    const shared = await request.get(`/local/api/share/${shareToken}/ics`);
    expect(shared.status()).toBe(200);
    expect(shared.headers()["content-type"]).toContain("text/calendar");
    expect(shared.headers()["cache-control"]).toContain("no-store");
    expect(
      (
        await request.get(`/local/api/events/${admin}/${sharedId}/ics`)
      ).status(),
    ).toBe(401);
    expect(
      (await request.get(`/local/api/share/${"0".repeat(64)}/ics`)).status(),
    ).toBe(404);
  } finally {
    await request.dispose();
  }
});

test("スマートフォンの英語表示でも使え、画面からはみ出さない", async ({
  browser,
}) => {
  const context = await browser.newContext({
    storageState: { cookies: [], origins: [] },
    viewport: { width: 375, height: 812 },
    hasTouch: true,
    isMobile: true,
    userAgent: devices["iPhone 13"].userAgent,
    locale: "en-US",
    timezoneId: "Europe/London",
  });
  try {
    await context.addInitScript(() =>
      localStorage.setItem("discalendar-language", "en"),
    );
    const page = await context.newPage();
    await page.goto(`${WEB_URL}/share/${shareToken}`);
    await page
      .getByRole("button", { name: "Add to my calendar", exact: true })
      .tap();
    const menu = page.getByRole("menu");
    await expect(menu).toBeVisible();
    await expect(menu).toContainText(
      "Adds the event as it is now, once. Later changes or deletion will not be reflected in your calendar.",
    );
    await expect(
      menu.getByRole("menuitem", { name: /Download \.ics/ }),
    ).toContainText("Apple Calendar and others");

    const google = (await linkOf(menu, "Google Calendar")).searchParams;
    expect(google.get("dates")).toBe("20270327/20270329");
    // Outlook はスマートフォンでは終日の終了日を最終日そのものとして読むので、PC とは違う値を渡す
    const outlook = (await linkOf(menu, "Outlook.com")).searchParams;
    expect(outlook.get("startdt")).toBe("2027-03-27");
    expect(outlook.get("enddt")).toBe("2027-03-28");

    const box = await menu.boundingBox();
    if (!box) throw new Error("メニューが表示されていません");
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(375);
    expect(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth -
          document.documentElement.clientWidth,
      ),
    ).toBeLessThanOrEqual(0);
  } finally {
    await context.close();
  }
});

test.describe("スマートフォンの幅", () => {
  test.use({ viewport: { width: 320, height: 720 }, hasTouch: true });

  test("英語表示でも、詳細の操作行がはみ出さない", async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("discalendar-language", "en"),
    );
    await page.goto(`/dashboard/${admin}?date=2027-03-13&event=${timedId}`);
    const popover = page.getByRole("dialog").filter({ hasText: timedName });
    await expect(popover).toBeVisible();
    // 文字の幅で結果が変わるので Web フォントの読み込みを、開く動き (拡大) の途中だと枠の幅が
    // 変わるのでその終了を待ってから測る
    await page.evaluate(() => document.fonts.ready);
    await popover.evaluate((element) =>
      Promise.all(
        element.getAnimations({ subtree: true }).map((a) => a.finished),
      ),
    );
    const box = await popover.boundingBox();
    if (!box) throw new Error("詳細が表示されていません");
    // 操作行のボタンはすべて、詳細の枠の左右の余白 (8px) の内側に収まる。
    // 枠の端ぎりぎりまで許すと、余白を食いつぶしてはみ出しかけた状態を見逃す
    const inset = 8;
    for (const name of [
      "Edit",
      "Duplicate",
      "Add to my calendar",
      "Copy link",
      "History",
      "Delete",
    ]) {
      const button = popover.getByRole("button", { name, exact: true });
      await expect(button).toBeVisible();
      const rect = await button.boundingBox();
      if (!rect) throw new Error(`${name} が表示されていません`);
      expect(rect.x).toBeGreaterThanOrEqual(box.x + inset - 0.5);
      expect(rect.x + rect.width).toBeLessThanOrEqual(
        box.x + box.width - inset + 0.5,
      );
    }
    await popover
      .getByRole("button", { name: "Add to my calendar", exact: true })
      .tap();
    const menu = page.getByRole("menu");
    await expect(menu).toBeVisible();
    const menuBox = await menu.boundingBox();
    if (!menuBox) throw new Error("メニューが表示されていません");
    expect(menuBox.x).toBeGreaterThanOrEqual(0);
    expect(menuBox.x + menuBox.width).toBeLessThanOrEqual(320);
    await expect(
      menu.getByRole("menuitem", { name: "Google Calendar", exact: true }),
    ).toBeVisible();
  });
});

test("練習用カレンダーと管理コンソールの詳細には出さない", async ({
  page,
  context,
}) => {
  // 練習用カレンダーの予定は端末の中だけにあり、.ics もリンク先も無い
  await page.goto("/tutorial");
  await expect(page.getByRole("table")).toBeVisible();
  await page
    .getByRole("region", { name: "チュートリアル", exact: true })
    .getByRole("button", { name: "次へ" })
    .click();
  await page.getByRole("button", { name: "新規作成" }).click();
  const create = page.getByRole("dialog", { name: "予定を作成" });
  await create.getByLabel("タイトル").fill("練習の予定");
  await create.getByRole("button", { name: "作成", exact: true }).click();
  await expect(create).toBeHidden();
  await expect(eventOn(page, "練習の予定")).toBeVisible();
  let popover = await openEventPopover(page, "練習の予定");
  await expect(popover.getByRole("button", { name: "編集" })).toBeVisible();
  await expect(popover.getByRole("button", { name: MENU })).toHaveCount(0);
  await expect(
    popover.getByRole("button", { name: "リンクをコピー" }),
  ).toHaveCount(0);

  // 管理コンソールはメンバーでないサーバーも開くので、メンバー向けの .ics とリンクは使えない
  const token = await createAdminSession(DATABASE_URL);
  await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
  await page.clock.setFixedTime(MONTH);
  await page.goto(`/admin/guilds/${admin}`);
  popover = await openEventPopover(page, timedName);
  await expect(popover.getByRole("button", { name: "編集" })).toBeVisible();
  await expect(popover.getByRole("button", { name: MENU })).toHaveCount(0);
  await expect(
    popover.getByRole("button", { name: "リンクをコピー" }),
  ).toHaveCount(0);
});

test("共有リンクを無効にすると、共有用の .ics も取れなくなる", async ({
  playwright,
}) => {
  const anonymous = await playwright.request.newContext({
    baseURL: WEB_URL,
    storageState: { cookies: [], origins: [] },
  });
  try {
    const path = `/local/api/share/${shareToken}/ics`;
    expect((await anonymous.get(path)).status()).toBe(200);
    expect(
      (
        await api.delete(`/local/api/events/${admin}/${sharedId}/share`)
      ).status(),
    ).toBe(204);
    expect((await anonymous.get(path)).status()).toBe(404);
  } finally {
    await anonymous.dispose();
  }
});
