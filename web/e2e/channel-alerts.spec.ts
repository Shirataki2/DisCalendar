import { expect, type Page, test } from "@playwright/test";
import { calendarToday, dayCell } from "./calendar";
import { DATABASE_URL } from "./env";
import { E2E_CHANNELS, E2E_GUILDS } from "./fixtures";
import { backToCalendar } from "./guild-settings";
import { setGuildChannels } from "./seed";

// 通知先・日程調整の投稿先に Bot が投稿できないことを、カレンダー画面で管理者に知らせる案内 (#541)。
// 設定画面では投稿できないチャンネルを保存できないので、あとから権限を外された状態を DB に直接作る

const guild = E2E_GUILDS.polls.id;
/** どのギルドの一覧にも無いチャンネル (削除済み・スレッドなど) */
const UNLISTED_CHANNEL = "499999999999999999";
const OTHER_UNLISTED_CHANNEL = "499999999999999998";
const channelsApi = (guildId: string) =>
  `**/local/api/guilds/${guildId}/channels`;

/** 一覧の取得の失敗。4xx なので再試行されない */
const FORBIDDEN = {
  status: 403,
  json: { error: { code: "forbidden", message: "forbidden" } },
};

const alertOf = (page: Page) =>
  page.getByRole("status", { name: "投稿先の確認" });

/** 閉じた記録が消えるまで待つ */
const expectNoRecord = (page: Page) =>
  expect
    .poll(() =>
      page.evaluate(
        (key) => localStorage.getItem(key),
        `discalendar-channel-alerts-dismissed:${guild}`,
      ),
    )
    .toBe("{}");

const setChannels = (
  notification: string | null,
  poll: string | null = null,
  guildId: string = guild,
) => setGuildChannels(DATABASE_URL, guildId, { notification, poll });

test.afterEach(async () => {
  await setChannels(null);
});

test("投稿できない理由を示し、設定を直してカレンダーに戻ると消える", async ({
  page,
}) => {
  await setChannels(E2E_CHANNELS.staffOnly.id);
  await page.goto(`/dashboard/${guild}`);

  const alert = alertOf(page);
  await expect(alert).toContainText("予定の通知を投稿できません");
  await expect(alert).toContainText(
    `#${E2E_CHANNELS.staffOnly.name} で Bot に「チャンネルを見る」`,
  );

  await alert.getByRole("link", { name: "サーバー設定を開く" }).click();
  await page
    .getByRole("combobox", { name: "通知先チャンネル", exact: true })
    .click();
  await page
    .getByRole("option", { name: `#${E2E_CHANNELS.general.name}` })
    .click();
  await page.getByRole("button", { name: "保存", exact: true }).click();
  await expect(
    page.getByRole("status").filter({ hasText: /^保存しました$/ }),
  ).toBeVisible();
  await backToCalendar(page);
  await expect(page.getByRole("table")).toBeVisible();
  await expect(alert).toHaveCount(0);
});

test("閉じると同じ内容は出さず、内容が変わるか直った後にまた起きると出す", async ({
  page,
}) => {
  await setChannels(UNLISTED_CHANNEL, E2E_CHANNELS.staffOnly.id);
  await page.goto(`/dashboard/${guild}`);

  const alert = alertOf(page);
  await expect(alert).toContainText("予定の通知先を確認できません");
  await expect(alert).toContainText("日程調整を投稿できません");
  await expect(alert).not.toContainText(UNLISTED_CHANNEL);
  await alert.getByRole("button", { name: "投稿先の案内を閉じる" }).click();
  await expect(alert).toHaveCount(0);

  const reload = async () => {
    const loaded = page.waitForResponse(channelsApi(guild));
    await page.reload();
    await loaded;
    await expect(page.getByRole("table")).toBeVisible();
  };
  await reload();
  await expect(alert).toHaveCount(0);

  // 通知先だけが変わると、そちらだけを出す (日程調整の投稿先は閉じたまま)
  await setChannels(OTHER_UNLISTED_CHANNEL, E2E_CHANNELS.staffOnly.id);
  await reload();
  await expect(alert).toContainText("予定の通知先を確認できません");
  await expect(alert).not.toContainText("日程調整");

  // 直ると閉じた記録も消え、同じ理由でまた起きたときに出す
  await alert.getByRole("button", { name: "投稿先の案内を閉じる" }).click();
  await expect(alert).toHaveCount(0);
  await setChannels(E2E_CHANNELS.general.id);
  await reload();
  await expect(alert).toHaveCount(0);
  await expectNoRecord(page);
  await setChannels(OTHER_UNLISTED_CHANNEL);
  await reload();
  await expect(alert).toBeVisible();
});

test("古い一覧を持つ別のタブがあっても、閉じた案内は出直さない", async ({
  context,
  page,
}) => {
  // 先に開いたタブは「問題なし」の一覧を持ったまま残る
  await setChannels(E2E_CHANNELS.general.id);
  const oldTab = await context.newPage();
  const loaded = oldTab.waitForResponse(channelsApi(guild));
  await oldTab.goto(`/dashboard/${guild}`);
  await loaded;
  await expect(oldTab.getByRole("table")).toBeVisible();

  await setChannels(UNLISTED_CHANNEL);
  await page.goto(`/dashboard/${guild}`);
  const alert = alertOf(page);
  await alert.getByRole("button", { name: "投稿先の案内を閉じる" }).click();
  await expect(alert).toHaveCount(0);
  // 閉じた記録が別のタブに届いて、書き戻されるだけの時間を置く
  await page.waitForTimeout(1_000);
  await expect(alert).toHaveCount(0);
  await oldTab.close();
});

test("投稿先を未設定に戻すと、閉じた記録も消える", async ({ page }) => {
  await setChannels(null, UNLISTED_CHANNEL);
  await page.goto(`/dashboard/${guild}`);
  const alert = alertOf(page);
  await alert.getByRole("button", { name: "投稿先の案内を閉じる" }).click();
  await expect(alert).toHaveCount(0);

  await setChannels(null);
  await page.reload();
  await expect(page.getByRole("table")).toBeVisible();
  await expectNoRecord(page);
  await setChannels(null, UNLISTED_CHANNEL);
  await page.reload();
  await expect(alert).toBeVisible();
});

test("別の場所で通知先を変えると、開いたままの画面からも消える", async ({
  page,
}) => {
  await setChannels(UNLISTED_CHANNEL);
  await page.clock.install();
  await page.goto(`/dashboard/${guild}`);
  const alert = alertOf(page);
  await expect(alert).toBeVisible();

  // `/init` や、ほかの管理者がサーバー設定で変えた場合
  await setChannels(E2E_CHANNELS.general.id);
  await page.clock.fastForward(61_000);
  await expect(alert).toHaveCount(0);
});

test("Discord 側で直すと、開いたままの画面からも消える", async ({ page }) => {
  await setChannels(E2E_CHANNELS.general.id);
  let fixed = false;
  let failing = false;
  await page.route(channelsApi(guild), async (route) => {
    if (failing) return route.fulfill(FORBIDDEN);
    const response = await route.fetch();
    const channels: { id: string }[] = await response.json();
    await route.fulfill({
      response,
      json: fixed
        ? channels
        : channels.map((channel) =>
            channel.id === E2E_CHANNELS.general.id
              ? {
                  ...channel,
                  can_post: false,
                  missing_permissions: ["send_messages"],
                }
              : channel,
          ),
    });
  });
  await page.clock.install();
  await page.goto(`/dashboard/${guild}`);
  const alert = alertOf(page);
  await expect(alert).toContainText("「メッセージを送信」");

  // 取り直しに失敗したら古い一覧で出し続けず、次に成功したら出し直す
  failing = true;
  await page.clock.fastForward(61_000);
  await expect(alert).toHaveCount(0);
  failing = false;
  await page.clock.fastForward(61_000);
  await expect(alert).toBeVisible();

  fixed = true;
  await page.clock.fastForward(61_000);
  await expect(alert).toHaveCount(0);
});

test("一覧を取得できない間と、取得に失敗したときは出さない", async ({
  page,
}) => {
  await setChannels(UNLISTED_CHANNEL);
  let respond = () => {};
  const held = new Promise<void>((resolve) => {
    respond = resolve;
  });
  await page.route(channelsApi(guild), async (route) => {
    await held;
    await route.fulfill(FORBIDDEN);
  });
  const requested = page.waitForRequest(channelsApi(guild));
  await page.goto(`/dashboard/${guild}`);
  await requested;
  await expect(page.getByRole("table")).toBeVisible();
  await expect(alertOf(page)).toHaveCount(0);

  const failed = page.waitForResponse(channelsApi(guild));
  respond();
  await failed;
  // 応答を保留していたので、ここで初めて通信が止まる。失敗が画面に反映されるまで待つ
  await page.waitForLoadState("networkidle");
  await expect(alertOf(page)).toHaveCount(0);
});

test("管理権限のない人には出さず、チャンネルの一覧も取りに行かない", async ({
  page,
}) => {
  const memberGuild = E2E_GUILDS.noEventsPerm.id;
  await setChannels(UNLISTED_CHANNEL, null, memberGuild);
  try {
    const requests: string[] = [];
    page.on("request", (request) => {
      if (request.url().endsWith(`/guilds/${memberGuild}/channels`))
        requests.push(request.url());
    });
    await page.goto(`/dashboard/${memberGuild}`);
    await expect(page.getByRole("table")).toBeVisible();
    await page.waitForLoadState("networkidle");
    await expect(alertOf(page)).toHaveCount(0);
    expect(requests).toEqual([]);
  } finally {
    await setChannels(null, null, memberGuild);
  }
});

test.describe("スマートフォン", () => {
  test.use({
    viewport: { width: 375, height: 667 },
    hasTouch: true,
    isMobile: true,
  });

  test("横向きではカレンダーの高さを優先して隠し、縦向きに戻すと出す", async ({
    page,
  }) => {
    await setChannels(UNLISTED_CHANNEL);
    await page.setViewportSize({ width: 667, height: 375 });
    await page.goto(`/dashboard/${guild}`);
    // 描画されたうえで、表示だけが消えていることを確かめる
    const alert = page.getByRole("status", {
      name: "投稿先の確認",
      includeHidden: true,
    });
    await expect(alert).toBeAttached();
    await expect(alert).toBeHidden();

    await page.setViewportSize({ width: 375, height: 667 });
    await expect(alertOf(page)).toBeVisible();
  });

  test("カレンダーに重ならず、理由は押すと開く", async ({ page }) => {
    await setChannels(UNLISTED_CHANNEL, E2E_CHANNELS.staffOnly.id);
    await page.goto(`/dashboard/${guild}`);
    const alert = alertOf(page);
    await expect(alert).toBeVisible();

    const table = page.getByRole("table");
    const [alertBox, tableBox] = [
      await alert.boundingBox(),
      await table.boundingBox(),
    ];
    if (!alertBox || !tableBox) throw new Error("案内かカレンダーが見えません");
    expect(alertBox.y + alertBox.height).toBeLessThanOrEqual(tableBox.y);
    expect(alertBox.x + alertBox.width).toBeLessThanOrEqual(375);
    // 2 件出ても、1 か月分の週をタップできる高さを残す
    expect(tableBox.height).toBeGreaterThan(180);

    await expect(alert).toContainText("予定の通知先を確認できません");
    await expect(alert).not.toContainText("届いていることもあります");
    await alert.getByRole("button", { name: "理由を見る" }).tap();
    await expect(alert).toContainText("届いていることもあります");
    await expect(alert).toContainText("「チャンネルを見る」");
    await alert.getByRole("button", { name: "理由を隠す" }).tap();

    await dayCell(page, await calendarToday(page)).tap();
    await expect(
      page.getByRole("dialog", { name: "予定をクイック追加" }),
    ).toBeVisible();
  });
});

test("英語でも表示する", async ({ page }) => {
  await setChannels(E2E_CHANNELS.staffOnly.id, UNLISTED_CHANNEL);
  await page.addInitScript(() =>
    localStorage.setItem("discalendar-language", "en"),
  );
  await page.goto(`/dashboard/${guild}`);
  const alert = page.getByRole("status", { name: "Posting channel check" });
  await expect(alert).toContainText(
    `The bot lacks View Channel, Send Messages, Embed Links in #${E2E_CHANNELS.staffOnly.name}.`,
  );
  await expect(alert).toContainText(
    "The scheduling poll channel could not be checked",
  );
  await expect(
    alert.getByRole("link", { name: "Open server settings" }),
  ).toBeVisible();
});
