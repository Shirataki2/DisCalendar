import { expect, type Page, test } from "@playwright/test";
import { E2E_CHANNELS, E2E_GUILDS } from "./fixtures";
import { backToCalendar, openGuildSettings } from "./guild-settings";

// サーバー設定 (restricted モード・通知の設定 #181) の切替と、管理権限のないユーザーの表示。
// admin ギルドではテストユーザーがオーナー、member ギルドでは権限のない一般メンバー (Discord モックの定義)

const RESTRICTED_NOTICE =
  "このサーバーでは管理権限または指定ロールを持つメンバーが予定を編集できます";
const RESTRICTED_LABEL =
  "予定の編集を管理権限または指定ロールのあるメンバーに限定する";
const NOTIFY_AT_START_LABEL = "開始時刻に通知する";
const ALL_DAY_TIME_LABEL = "終日予定の通知時刻";
const CHANNEL_LABEL = "通知先チャンネル";
const POLL_CHANNEL_LABEL = "日程調整の投稿先";
const configApi = `/local/api/guilds/${E2E_GUILDS.admin.id}/config`;

const openSettings = (page: Page) => openGuildSettings(page);

/**
 * 各テストの開始時に API で restricted を決め打ちにする (ブラウザと同じ cookie で叩く)。
 * 前のテストの結果や retry で再実行されたときの状態に依存しないようにするため
 */
async function setRestricted(page: Page, restricted: boolean) {
  const res = await page.request.put(configApi, { data: { restricted } });
  expect(res.status()).toBe(200);
}

/** 通知の設定 (#181) を既定 (開始時刻に通知する、終日予定は 0:00、1 日前と 1 時間前) に戻す。restricted は変えない */
async function resetNotificationSettings(page: Page) {
  const res = await page.request.put(configApi, {
    data: {
      restricted: false,
      notify_at_start: true,
      all_day_notification_time: "00:00",
      default_notifications: [
        { num: 1, unit: "days" },
        { num: 1, unit: "hours" },
      ],
    },
  });
  expect(res.status()).toBe(200);
}

/** 「保存」を押して PUT の完了と「保存しました」の表示を待つ (ページに留まる) */
async function saveSettings(page: Page, dialog: ReturnType<Page["getByRole"]>) {
  const saved = page.waitForResponse(
    (res) => res.url().includes(configApi) && res.request().method() === "PUT",
  );
  await dialog.getByRole("button", { name: "保存", exact: true }).click();
  expect((await saved).status()).toBe(200);
  await expect(
    dialog.getByRole("status").filter({ hasText: /^保存しました$/ }),
  ).toBeVisible();
}

test.describe("管理権限のあるギルド", () => {
  test("restricted を有効にして保存すると、再読込後も有効で自分は編集できる", async ({
    page,
  }) => {
    await setRestricted(page, false);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    await expect(page.getByText(RESTRICTED_NOTICE)).toHaveCount(0);

    const dialog = await openSettings(page);
    const checkbox = dialog.getByRole("checkbox", { name: RESTRICTED_LABEL });
    await expect(checkbox).toBeEnabled();
    await expect(checkbox).not.toBeChecked();
    await checkbox.check();
    await saveSettings(page, dialog);

    await page.reload();
    const reopened = page.getByRole("main");
    await expect(
      reopened.getByRole("checkbox", { name: RESTRICTED_LABEL }),
    ).toBeChecked();
    await backToCalendar(page);
    // 管理権限があるので restricted でも編集できる (注意書きも出ない)
    await expect(page.getByRole("button", { name: "新規作成" })).toBeEnabled();
    await expect(page.getByText(RESTRICTED_NOTICE)).toHaveCount(0);
  });

  test("restricted を無効に戻せる", async ({ page }) => {
    await setRestricted(page, true);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const dialog = await openSettings(page);
    const checkbox = dialog.getByRole("checkbox", { name: RESTRICTED_LABEL });
    await expect(checkbox).toBeChecked();
    await checkbox.uncheck();
    await saveSettings(page, dialog);

    await page.reload();
    const reopened = page.getByRole("main");
    await expect(
      reopened.getByRole("checkbox", { name: RESTRICTED_LABEL }),
    ).not.toBeChecked();
  });
});

test("カレンダーで表示していた日付は、設定の節を切り替えても保たれ、「カレンダーに戻る」で開き直せる (#440)", async ({
  page,
}) => {
  await page.clock.setFixedTime(new Date("2026-10-15T12:00:00+09:00"));
  await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
  await expect(
    page.locator('[role="cell"][data-date="2026-10-20"]'),
  ).toBeVisible();
  // 翌月へ移ってから設定を開く
  await page.getByRole("button", { name: "次", exact: true }).click();
  await expect(
    page.locator('[role="cell"][data-date="2026-11-20"]'),
  ).toBeVisible();
  await openSettings(page);
  await expect(page).toHaveURL(/\/settings\?date=2026-11-/);
  await page
    .getByRole("navigation", { name: "サーバー設定の項目" })
    .getByRole("link", { name: "削除した予定", exact: true })
    .click();
  await expect(page).toHaveURL(/\/settings\/trash\?date=2026-11-/);

  await backToCalendar(page);
  await expect(page).toHaveURL(/\?date=2026-11-/);
  await expect(
    page.locator('[role="cell"][data-date="2026-11-20"]'),
  ).toBeVisible();
});

test.describe("サーバー ID のコピー (#440)", () => {
  test.use({ permissions: ["clipboard-read", "clipboard-write"] });

  test("タイトルの横のボタンでサーバー ID を文字列のままコピーできる", async ({
    page,
  }) => {
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const settings = await openSettings(page);
    const button = settings.getByRole("button", {
      name: "サーバー ID をコピー",
    });
    await button.click();
    await expect(
      settings.getByRole("button", { name: "コピーしました" }),
    ).toBeVisible();
    // Snowflake は Number の精度を超えるので、桁が崩れずにそのまま入っていること
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      E2E_GUILDS.admin.id,
    );
    // しばらくすると元の表示に戻る
    await expect(button).toBeVisible();
  });

  test("管理権限がなくてもコピーできる", async ({ page }) => {
    await page.goto(`/dashboard/${E2E_GUILDS.member.id}`);
    const settings = await openSettings(page);
    await settings
      .getByRole("button", { name: "サーバー ID をコピー" })
      .click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      E2E_GUILDS.member.id,
    );
  });
});

test.describe("未保存の変更 (#440)", () => {
  test("保存せずに別の節やカレンダーへ移ろうとすると確認し、破棄すると保存されない", async ({
    page,
  }) => {
    await setRestricted(page, false);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const settings = await openSettings(page);
    const checkbox = settings.getByRole("checkbox", { name: RESTRICTED_LABEL });
    const nav = page.getByRole("navigation", { name: "サーバー設定の項目" });
    const confirm = page.getByRole("alertdialog", {
      name: "未保存の変更を破棄しますか？",
    });

    // 変更が無ければ確認せずに移れる
    await nav
      .getByRole("link", { name: "外部カレンダー", exact: true })
      .click();
    await expect(page).toHaveURL(/\/settings\/calendars(?:\?|$)/);
    await nav.getByRole("link", { name: "全般", exact: true }).click();
    await expect(page).toHaveURL(/\/settings(?:\?|$)/);

    await checkbox.check();
    // 「編集を続ける」でとどまり、入力も残る
    await nav
      .getByRole("link", { name: "外部カレンダー", exact: true })
      .click();
    await expect(confirm).toBeVisible();
    await confirm.getByRole("button", { name: "編集を続ける" }).click();
    await expect(confirm).toBeHidden();
    await expect(page).toHaveURL(/\/settings(?:\?|$)/);
    await expect(checkbox).toBeChecked();

    // 再読み込みはブラウザ標準の確認 (beforeunload) で止まる
    // (取り消すと遷移が起きないので、reload の完了は待たない)
    const beforeUnload = page.waitForEvent("dialog");
    void page.reload({ timeout: 5_000 }).catch(() => {});
    const dialog = await beforeUnload;
    expect(dialog.type()).toBe("beforeunload");
    await dialog.dismiss();
    await expect(page).toHaveURL(/\/settings(?:\?|$)/);
    await expect(checkbox).toBeChecked();

    // 「破棄して移動」でカレンダーへ移り、変更は保存されない
    await page.getByRole("link", { name: "カレンダーに戻る" }).click();
    await confirm.getByRole("button", { name: "破棄して移動" }).click();
    await expect(
      page.getByRole("link", { name: "サーバー設定", exact: true }),
    ).toBeVisible();
    await expect(page.getByText(RESTRICTED_NOTICE)).toHaveCount(0);
    const config = await page.request.get(configApi);
    expect(await config.json()).toMatchObject({ restricted: false });
  });

  test("保存した後や変更を取り消した後は確認しない", async ({ page }) => {
    await setRestricted(page, false);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const settings = await openSettings(page);
    const checkbox = settings.getByRole("checkbox", { name: RESTRICTED_LABEL });
    const nav = page.getByRole("navigation", { name: "サーバー設定の項目" });

    await checkbox.check();
    await settings.getByRole("button", { name: "変更を取り消す" }).click();
    await expect(checkbox).not.toBeChecked();
    await nav
      .getByRole("link", { name: "外部カレンダー", exact: true })
      .click();
    await expect(page).toHaveURL(/\/settings\/calendars(?:\?|$)/);

    await nav.getByRole("link", { name: "全般", exact: true }).click();
    await checkbox.check();
    await saveSettings(page, settings);
    await page.getByRole("link", { name: "カレンダーに戻る" }).click();
    await expect(page.getByRole("alertdialog")).toHaveCount(0);
    await expect(
      page.getByRole("link", { name: "サーバー設定", exact: true }),
    ).toBeVisible();
    await setRestricted(page, false);
  });
});

test.describe("通知の設定 (#181)", () => {
  test("通知先チャンネルを選んで保存すると、再読込後も選ばれている", async ({
    page,
  }) => {
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const dialog = await openSettings(page);
    const select = dialog.getByRole("combobox", { name: CHANNEL_LABEL });
    await expect(select).toBeEnabled();
    await select.click();
    const listbox = page.getByRole("listbox");
    // カテゴリ名と Bot が投稿できるチャンネルが出て、投稿できないチャンネルは理由つきで選べない
    await expect(listbox).toContainText(E2E_CHANNELS.category.name);
    const staffOnly = listbox.getByRole("option", {
      name: `#${E2E_CHANNELS.staffOnly.name}`,
    });
    await expect(staffOnly).toHaveAttribute("aria-disabled", "true");
    // 足りない権限は ⓘ のツールチップで出す (選択肢の中に文章で出すと見切れるため)
    await expect(staffOnly).toContainText("「チャンネルを見る」");
    await staffOnly.locator("[data-slot=tooltip-trigger]").hover();
    await expect(page.locator("[data-slot=tooltip-content]")).toContainText(
      "Bot に「チャンネルを見る」「メッセージを送信」「埋め込みリンク」の権限がありません",
    );
    // ボイスチャンネルは出ない
    await expect(
      listbox.getByRole("option", { name: `#${E2E_CHANNELS.voice.name}` }),
    ).toHaveCount(0);
    await listbox
      .getByRole("option", { name: `#${E2E_CHANNELS.notices.name}` })
      .click();
    await expect(select).toContainText(`#${E2E_CHANNELS.notices.name}`);
    await saveSettings(page, dialog);

    // 保存した通知先は API (GET /config) と再読込後の設定ページの両方に反映される
    const config = await page.request.get(configApi);
    expect(await config.json()).toMatchObject({
      notification_channel_id: E2E_CHANNELS.notices.id,
    });
    await page.reload();
    const reopened = page.getByRole("main");
    await expect(
      reopened.getByRole("combobox", { name: CHANNEL_LABEL }),
    ).toContainText(`#${E2E_CHANNELS.notices.name}`);
    await backToCalendar(page);

    // カレンダーを開いたまま別の経路 (`/init` 相当。ここでは API) で通知先が変わっても、
    // 次に設定を開いたときは取り直した設定で始まる (古い値を保存で送り返さない)。
    // 次の実行では最初の状態が違っても同じ手順で通る
    const changed = await page.request.put(configApi, {
      data: {
        restricted: false,
        notification_channel_id: E2E_CHANNELS.general.id,
      },
    });
    expect(changed.status()).toBe(200);
    const synced = await openSettings(page);
    await expect(
      synced.getByRole("combobox", { name: CHANNEL_LABEL }),
    ).toContainText(`#${E2E_CHANNELS.general.name}`);
    // そのまま保存しても通知先は general のまま (古い notices に戻らない)
    await saveSettings(page, synced);
    const after = await page.request.get(configApi);
    expect(await after.json()).toMatchObject({
      notification_channel_id: E2E_CHANNELS.general.id,
    });
  });

  test("日程調整の投稿先を別のチャンネルにでき、通知先と同じに戻せる (#478)", async ({
    page,
  }) => {
    const reset = await page.request.put(configApi, {
      data: {
        notification_channel_id: E2E_CHANNELS.general.id,
        poll_channel_id: null,
      },
    });
    expect(reset.status()).toBe(200);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const settings = await openSettings(page);
    const select = settings.getByRole("combobox", { name: POLL_CHANNEL_LABEL });
    await expect(select).toContainText("予定の通知先と同じ");
    await expect(select).toBeEnabled();
    await select.click();
    await page
      .getByRole("listbox")
      .getByRole("option", { name: `#${E2E_CHANNELS.notices.name}` })
      .click();
    await saveSettings(page, settings);
    const config = await page.request.get(configApi);
    expect(await config.json()).toMatchObject({
      notification_channel_id: E2E_CHANNELS.general.id,
      poll_channel_id: E2E_CHANNELS.notices.id,
    });

    // 開いている間に別の管理者が変えても、触っていない投稿先は送らないので巻き戻さない
    await page.reload();
    const reopened = page.getByRole("main");
    const again = reopened.getByRole("combobox", { name: POLL_CHANNEL_LABEL });
    await expect(again).toContainText(`#${E2E_CHANNELS.notices.name}`);
    const save = reopened.getByRole("button", { name: "保存", exact: true });
    await expect(save).toBeEnabled();
    await page.request.put(configApi, {
      data: { poll_channel_id: E2E_CHANNELS.general.id },
    });
    await saveSettings(page, reopened);
    expect(await (await page.request.get(configApi)).json()).toMatchObject({
      poll_channel_id: E2E_CHANNELS.general.id,
    });
    await expect(again).toContainText(`#${E2E_CHANNELS.general.name}`);

    await again.click();
    await page.getByRole("option", { name: "予定の通知先と同じ" }).click();
    await saveSettings(page, reopened);
    expect(await (await page.request.get(configApi)).json()).toMatchObject({
      notification_channel_id: E2E_CHANNELS.general.id,
      poll_channel_id: null,
      poll_channel_configured: false,
    });

    const staffOnly = await page.request.put(configApi, {
      data: { poll_channel_id: E2E_CHANNELS.staffOnly.id },
    });
    expect(staffOnly.status()).toBe(400);
  });

  test("終日予定の通知時刻を変えられ、触っていなければ別の管理者の変更を巻き戻さない (#548)", async ({
    page,
  }) => {
    await resetNotificationSettings(page);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const dialog = await openSettings(page);
    const time = dialog.getByLabel(ALL_DAY_TIME_LABEL, { exact: true });
    await expect(time).toHaveValue("00:00");

    // 空のままでは保存できず、入力欄に理由が出る
    await time.fill("");
    await dialog.getByRole("button", { name: "保存", exact: true }).click();
    await expect(
      dialog.getByText("終日予定の通知時刻を入力してください"),
    ).toBeVisible();

    await time.fill("09:00");
    await expect(
      dialog.getByText("終日予定の通知時刻を入力してください"),
    ).toBeHidden();
    // 開始時刻の通知の補足も、入力中の時刻に合わせる
    await dialog.getByRole("button", { name: "開始時刻の通知の補足" }).click();
    await expect(
      page.getByText("終日予定の当日 9:00 の通知も届きません"),
    ).toBeVisible();
    await page.keyboard.press("Escape");
    await saveSettings(page, dialog);
    const saved = await page.request.get(configApi);
    expect(await saved.json()).toMatchObject({
      all_day_notification_time: "09:00",
    });

    await page.reload();
    const reopened = page.getByRole("main");
    const again = reopened.getByLabel(ALL_DAY_TIME_LABEL, { exact: true });
    await expect(again).toHaveValue("09:00");
    const save = reopened.getByRole("button", { name: "保存", exact: true });
    await expect(save).toBeEnabled();
    await page.request.put(configApi, {
      data: { all_day_notification_time: "21:30" },
    });
    await saveSettings(page, reopened);
    await expect(again).toHaveValue("21:30");

    for (const invalid of ["24:00", "9:00", "09:00:00", ""]) {
      const res = await page.request.put(configApi, {
        data: { all_day_notification_time: invalid },
      });
      expect(res.status(), invalid).toBe(400);
    }
    await resetNotificationSettings(page);
  });

  test("API は Bot が投稿できないチャンネルや不正な通知設定を拒否する (表示だけの制御ではない)", async ({
    page,
  }) => {
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const staffOnly = await page.request.put(configApi, {
      data: {
        restricted: false,
        notification_channel_id: E2E_CHANNELS.staffOnly.id,
      },
    });
    expect(staffOnly.status()).toBe(400);
    expect(await staffOnly.json()).toMatchObject({ error: "bad_request" });

    const voice = await page.request.put(configApi, {
      data: {
        restricted: false,
        notification_channel_id: E2E_CHANNELS.voice.id,
      },
    });
    expect(voice.status()).toBe(400);

    const tooMany = await page.request.put(configApi, {
      data: {
        restricted: false,
        default_notifications: Array.from({ length: 11 }, () => ({
          num: 1,
          unit: "hours",
        })),
      },
    });
    expect(tooMany.status()).toBe(400);

    const outOfRange = await page.request.put(configApi, {
      data: {
        restricted: false,
        default_notifications: [{ num: 0, unit: "minutes" }],
      },
    });
    expect(outOfRange.status()).toBe(400);
  });

  test("開始時刻の通知を止め、既定の事前通知を変えると新規作成の初期値に反映される", async ({
    page,
  }) => {
    await resetNotificationSettings(page);
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const dialog = await openSettings(page);
    const notifyAtStart = dialog.getByRole("checkbox", {
      name: NOTIFY_AT_START_LABEL,
    });
    await expect(notifyAtStart).toBeChecked();
    await notifyAtStart.uncheck();
    // 既定の事前通知は 1 日前と 1 時間前から始まり、30 分前を足す
    const nums = dialog.getByLabel("通知のタイミング (数値)");
    await expect(nums).toHaveCount(2);
    await dialog.getByRole("button", { name: "通知を追加" }).click();
    await expect(nums).toHaveCount(3);
    await nums.nth(2).fill("30");
    await dialog.getByLabel("通知のタイミング (単位)").nth(2).click();
    await page.getByRole("option", { name: "分前" }).click();
    await saveSettings(page, dialog);

    const config = await page.request.get(configApi);
    expect(await config.json()).toMatchObject({
      notify_at_start: false,
      default_notifications: [
        { num: 1, unit: "days" },
        { num: 1, unit: "hours" },
        { num: 30, unit: "minutes" },
      ],
    });

    // 新規作成ダイアログの通知欄がサーバー既定になっている
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    await page.getByRole("button", { name: "新規作成" }).click();
    const create = page.getByRole("dialog", { name: "予定を作成" });
    await expect(create).toBeVisible();
    const createNums = create.getByLabel("通知のタイミング (数値)");
    await expect(createNums).toHaveCount(3);
    await expect(createNums.nth(2)).toHaveValue("30");
    await expect(
      create.getByLabel("通知のタイミング (単位)").nth(2),
    ).toContainText("分前");
    await create.getByRole("button", { name: "キャンセル" }).click();

    // 開き直した設定ページにも残っている
    const reopened = await openSettings(page);
    await expect(
      reopened.getByRole("checkbox", { name: NOTIFY_AT_START_LABEL }),
    ).not.toBeChecked();
    await expect(reopened.getByLabel("通知のタイミング (数値)")).toHaveCount(3);

    // 他のテスト (予定の作成の既定の通知) のために元に戻す
    await resetNotificationSettings(page);
  });
});

test.describe("管理権限のないギルド (restricted)", () => {
  test("閲覧のみになり、設定も変更できない", async ({ page }) => {
    await page.goto(`/dashboard/${E2E_GUILDS.member.id}`);
    await expect(page.getByText(E2E_GUILDS.member.name)).toBeVisible();
    await expect(page.getByText(RESTRICTED_NOTICE)).toBeVisible();
    await expect(page.getByRole("button", { name: "新規作成" })).toBeDisabled();

    const dialog = await openSettings(page);
    await expect(
      dialog.getByText("サーバーの設定の変更には", { exact: false }),
    ).toBeVisible();
    const restricted = dialog.getByRole("checkbox", { name: RESTRICTED_LABEL });
    await expect(restricted).toBeDisabled();
    await expect(restricted).toBeChecked();
    // 通知の設定 (#181) も見えるが変更できない。このギルドは通知先が未設定
    await expect(
      dialog.getByRole("checkbox", { name: NOTIFY_AT_START_LABEL }),
    ).toBeDisabled();
    await expect(
      dialog.getByLabel(ALL_DAY_TIME_LABEL, { exact: true }),
    ).toBeDisabled();
    await expect(
      dialog.getByRole("combobox", { name: CHANNEL_LABEL }),
    ).toBeDisabled();
    await expect(dialog.getByText("未設定 (通知は届きません)")).toBeVisible();
    // 管理権限が無いと通知先の ID は返らない (設定済みかどうかだけ分かる)
    const config = await page.request.get(
      `/local/api/guilds/${E2E_GUILDS.member.id}/config`,
    );
    expect(await config.json()).toMatchObject({
      notification_channel_id: null,
      locale: "ja",
      notification_channel_configured: false,
    });
    // チャンネル一覧は本人に見えるものだけ (Bot には見える staff-only を一般メンバーには返さない)
    const channels = await page.request.get(
      `/local/api/guilds/${E2E_GUILDS.member.id}/channels`,
    );
    expect(channels.status()).toBe(200);
    const names = (await channels.json()).map((c: { name: string }) => c.name);
    expect(names).toContain(E2E_CHANNELS.general.name);
    expect(names).not.toContain(E2E_CHANNELS.staffOnly.name);
    await expect(
      dialog.getByRole("button", { name: "通知を追加" }),
    ).toBeDisabled();
    await expect(
      dialog.getByRole("button", { name: "保存", exact: true }),
    ).toBeDisabled();
  });

  test("API 側でも予定の作成と設定変更が拒否される (表示だけの制御ではない)", async ({
    page,
  }) => {
    // ブラウザと同じ cookie で直接 API を叩く
    const create = await page.request.post(
      `/local/api/events/${E2E_GUILDS.member.id}`,
      {
        data: {
          name: "restricted なのに作れてはいけない",
          description: null,
          notifications: [],
          color: "#F44336",
          is_all_day: false,
          start_at: "2026-09-01T10:00:00",
          end_at: "2026-09-01T11:00:00",
        },
      },
    );
    expect(create.status()).toBe(403);
    expect(await create.json()).toMatchObject({ error: "forbidden" });

    const config = await page.request.put(
      `/local/api/guilds/${E2E_GUILDS.member.id}/config`,
      { data: { restricted: false } },
    );
    expect(config.status()).toBe(403);
  });
});

test.describe("設定の補足", () => {
  test("キーボードで補足を読み、Escape で設定を閉じずに戻れる", async ({
    page,
  }) => {
    await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
    const dialog = await openSettings(page);
    const hint = dialog.getByRole("button", { name: "予定の編集権限の補足" });
    const checkbox = dialog.getByRole("checkbox", { name: RESTRICTED_LABEL });
    const checked = await checkbox.isChecked();
    await checkbox.focus();
    await page.keyboard.press("Tab");
    await expect(hint).toBeFocused();
    await expect(page.getByRole("tooltip")).toContainText("ロールの管理");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("tooltip")).toBeHidden();
    await expect(dialog).toBeVisible();
    await expect(checkbox).toBeChecked({ checked });
    await expect(
      dialog.getByRole("button", { name: "保存", exact: true }),
    ).toBeInViewport();
  });

  test.describe("タッチ端末", () => {
    test.use({ viewport: { width: 390, height: 844 }, hasTouch: true });
    test("タップで補足が開き、別の項目に移ると閉じる", async ({
      page,
    }, testInfo) => {
      await page.goto(`/dashboard/${E2E_GUILDS.member.id}`);
      const dialog = await openSettings(page);
      await dialog
        .getByRole("button", { name: "通知先チャンネルの補足" })
        .tap();
      await expect(page.getByRole("tooltip")).toContainText("反映まで 1 分");
      await dialog.getByRole("heading", { name: "Discord への通知" }).tap();
      await expect(page.getByRole("tooltip")).toBeHidden();
      await expect(dialog.getByText("未設定 (通知は届きません)")).toBeVisible();
      const fits = await dialog.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      );
      expect(fits).toBe(true);
      await page.screenshot({
        path: testInfo.outputPath("mobile-settings.png"),
        fullPage: true,
      });
    });
  });
});

test.describe("予定のまとめ投稿 (#172)", () => {
  const digestApi = `/local/api/guilds/${E2E_GUILDS.admin.id}/digest`;
  const defaults = {
    daily_enabled: false,
    daily_time: "08:00",
    weekly_enabled: false,
    weekly_day: 0,
    weekly_time: "08:00",
    skip_empty: true,
  };

  for (const width of [1280, 390]) {
    test(`${width}px で投稿設定を保存し、再表示できる`, async ({
      page,
    }, testInfo) => {
      await page.setViewportSize({ width, height: 844 });
      expect(
        (await page.request.put(digestApi, { data: defaults })).status(),
      ).toBe(200);
      await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
      const dialog = await openSettings(page);
      const section = dialog.getByRole("region", {
        name: "予定のまとめを投稿する",
      });
      const daily = section.getByRole("checkbox", {
        name: "毎日、今日の予定を投稿する",
      });
      await expect(daily).toBeEnabled();
      await daily.focus();
      await page.keyboard.press("Space");
      await expect(daily).toBeChecked();
      await section.getByLabel("毎日の投稿時刻 (JST)").fill("09:15");
      await section
        .getByRole("checkbox", { name: "毎週、今週の予定を投稿する" })
        .check();
      await section.getByLabel("毎週の投稿曜日").selectOption("6");
      await section.getByLabel("毎週の投稿時刻 (JST)").fill("18:30");
      await section
        .getByRole("checkbox", { name: "予定が無い日は投稿しない" })
        .uncheck();
      if (width === 1280) {
        // 時刻欄の Enter で親フォーム (全般の「保存」) を送信せず、この節だけを保存する。
        await section.getByLabel("毎週の投稿時刻 (JST)").press("Enter");
      } else {
        await section
          .getByRole("button", { name: "まとめ投稿を保存", exact: true })
          .click();
      }
      await expect(dialog).toBeVisible();
      await expect(section.getByRole("status")).toHaveText(
        "まとめ投稿の設定を保存しました",
      );
      expect(await (await page.request.get(digestApi)).json()).toEqual({
        daily_enabled: true,
        daily_time: "09:15",
        weekly_enabled: true,
        weekly_day: 6,
        weekly_time: "18:30",
        skip_empty: false,
      });
      expect(
        await dialog.evaluate(
          (element) => element.scrollWidth <= element.clientWidth,
        ),
      ).toBe(true);
      await section.scrollIntoViewIfNeeded();
      await page.screenshot({
        path: testInfo.outputPath(`digest-${width}.png`),
      });
      await page.reload();
      const reopened = page.getByRole("main");
      await expect(reopened.getByLabel("毎日の投稿時刻 (JST)")).toHaveValue(
        "09:15",
      );
      await expect(reopened.getByLabel("毎週の投稿曜日")).toHaveValue("6");
      await expect(reopened.getByLabel("毎週の投稿時刻 (JST)")).toHaveValue(
        "18:30",
      );
      await expect(
        reopened.getByRole("checkbox", { name: "予定が無い日は投稿しない" }),
      ).not.toBeChecked();
      expect(
        (await page.request.put(digestApi, { data: defaults })).status(),
      ).toBe(200);
    });
  }

  test("API で時刻・曜日・管理権限を検証し、未設定の案内を表示する", async ({
    page,
  }) => {
    for (const patch of [
      { daily_time: "24:00" },
      { weekly_time: "8:00" },
      { weekly_day: 7 },
      { weekly_day: -1 },
    ]) {
      expect(
        (
          await page.request.put(digestApi, { data: { ...defaults, ...patch } })
        ).status(),
      ).toBe(400);
    }
    const memberApi = `/local/api/guilds/${E2E_GUILDS.member.id}/digest`;
    expect((await page.request.get(memberApi)).status()).toBe(200);
    expect(
      (await page.request.put(memberApi, { data: defaults })).status(),
    ).toBe(403);
    await page.goto(`/dashboard/${E2E_GUILDS.member.id}`);
    const dialog = await openSettings(page);
    const section = dialog.getByRole("region", {
      name: "予定のまとめを投稿する",
    });
    await expect(
      section.getByText("先に通知先を設定してください。", { exact: false }),
    ).toBeVisible();
    await expect(
      section.getByRole("checkbox", { name: "毎日、今日の予定を投稿する" }),
    ).toBeDisabled();
    await expect(
      section.getByRole("button", { name: "まとめ投稿を保存" }),
    ).toBeDisabled();
  });
});
