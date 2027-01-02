import { expect, test } from "@playwright/test";
import { Pool } from "pg";
import { ATTACHMENT_MOCK_URL } from "./attachment-storage";
import { eventOn, openEventTab } from "./calendar";
import {
  postedMessages,
  scheduledEventState,
  setGuildEventPermissions,
} from "./discord-mock";
import { DATABASE_URL } from "./env";
import { E2E_CHANNELS, E2E_GUILDS, E2E_MEMBER } from "./fixtures";

const guild = E2E_GUILDS.polls.id;
test("日程調整を作成・投票・確定するとカレンダーに予定が出る", async ({
  page,
}) => {
  let releaseConfig!: () => void;
  const configReady = new Promise<void>((resolve) => {
    releaseConfig = resolve;
  });
  await page.route(`**/guilds/${guild}/config`, async (route) => {
    await configReady;
    await route.continue();
  });
  await page.goto(`/dashboard/${guild}/polls`);
  await page
    .getByRole("button", { name: "日程調整を作成", exact: true })
    .click();
  const title = `E2E 調整 ${Date.now().toString(36)}`;
  const form = page.getByRole("dialog", { name: "日程調整を作成" });
  await form.getByLabel("タイトル", { exact: true }).fill(title);
  await form.getByRole("button", { name: "候補を追加" }).click();
  await form
    .getByRole("button", { name: "日程調整を作成", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: title, exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "この候補で確定", exact: true }).first(),
  ).toBeDisabled();
  releaseConfig();
  await expect(
    page.getByRole("button", { name: "この候補で確定", exact: true }).first(),
  ).toBeEnabled();
  await page
    .getByRole("button", { name: "○ 参加できる", exact: true })
    .first()
    .click();
  await expect(
    page.getByRole("button", { name: "○ 参加できる", exact: true }).first(),
  ).toHaveAttribute("aria-pressed", "true");
  await page
    .getByRole("button", { name: "△ 未定", exact: true })
    .first()
    .click();
  await expect(
    page.getByRole("button", { name: "△ 未定", exact: true }).first(),
  ).toHaveAttribute("aria-pressed", "true");
  expect(new URL(page.url()).search).toBe("");
  await page.reload();
  await expect(
    page.getByRole("button", { name: "△ 未定", exact: true }).first(),
  ).toHaveAttribute("aria-pressed", "true");
  await page.screenshot({ path: "/tmp/169-poll-desktop.png" });
  await page.setViewportSize({ width: 390, height: 844 });
  await page.screenshot({ path: "/tmp/169-poll-mobile.png" });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  await page
    .getByRole("button", { name: "この候補で確定", exact: true })
    .first()
    .click();
  const event = page.getByRole("dialog", { name: "予定を作成" });
  await expect(
    event.getByText(`保存先: ${E2E_GUILDS.polls.name}`, { exact: true }),
  ).toBeVisible();
  await expect(event.getByLabel("タイトル", { exact: false })).toHaveValue(
    title,
  );
  await expect(event.getByLabel("開始日", { exact: true })).toBeDisabled();
  const confirmed = page.waitForResponse(
    (r) => r.url().endsWith("/confirm") && r.request().method() === "POST",
  );
  await event.getByRole("button", { name: "作成", exact: true }).click();
  const response = await confirmed;
  expect(response.status()).toBe(201);
  const result = await response.json();
  expect(result.event.notifications.length).toBeGreaterThan(0);
  await expect(
    page.getByText("日程が確定しました。", { exact: false }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "この候補で確定" }),
  ).toHaveCount(0);
  const pollId = Number(new URL(page.url()).pathname.split("/").at(-1));
  const duplicate = await page.request.post(
    `/local/api/polls/${guild}/${pollId}/confirm`,
    {
      data: {
        option_id: 1,
        expected_version: 1,
        event: { ...result.event, discord_scheduled_event: false },
      },
    },
  );
  expect(duplicate.status()).toBe(409);
  await page.goto(
    `/dashboard/${guild}?date=${result.event.start_at.slice(0, 10)}`,
  );
  await expect(page.getByText(title, { exact: true }).first()).toBeVisible();
  await page.request.delete(`/local/api/polls/${guild}/${pollId}`);
  await page.request.delete(`/local/api/events/${guild}/${result.event.id}`);
});

test("権限のないメンバーは作成不可、非メンバーは閲覧不可", async ({ page }) => {
  const input = {
    title: "権限確認",
    options: [
      {
        start_at: "2099-10-01T20:00:00",
        end_at: "2099-10-01T21:00:00",
        is_all_day: false,
      },
    ],
  };
  expect(
    (
      await page.request.post(`/local/api/polls/${E2E_GUILDS.member.id}`, {
        data: input,
      })
    ).status(),
  ).toBe(403);
  expect(
    (await page.request.get("/local/api/polls/999999999999999999")).status(),
  ).toBe(403);
});

test("一般メンバーの投票・締切とDiscord連携付き確定を検証する", async ({
  page,
}) => {
  const db = new Pool({ connectionString: DATABASE_URL });
  let pollId: number | undefined;
  let eventId: number | undefined;
  const isolatedGuild = E2E_GUILDS.noUserEventsPerm.id;
  try {
    const option = {
      start_at: "2099-10-01T20:00:00",
      end_at: "2099-10-01T21:00:00",
      is_all_day: false,
    };
    // restrictedでも投票は許可する。テスト用の日程調整だけ直接準備する。
    const inserted = await db.query(
      "INSERT INTO schedule_polls(guild_id,title,created_by,created_at) VALUES ($1,'一般メンバーの投票','123',now()) RETURNING id",
      [E2E_GUILDS.member.id],
    );
    const memberPoll = inserted.rows[0].id;
    const insertedOption = await db.query(
      "INSERT INTO schedule_poll_options(poll_id,start_at,end_at,is_all_day,position) VALUES ($1,$2,$3,false,0) RETURNING id",
      [memberPoll, option.start_at, option.end_at],
    );
    const voteUrl = `/local/api/polls/${E2E_GUILDS.member.id}/${memberPoll}/vote`;
    const vote = { option_id: insertedOption.rows[0].id, answer: "yes" };
    expect((await page.request.put(voteUrl, { data: vote })).status()).toBe(
      204,
    );
    await db.query(
      "UPDATE schedule_polls SET deadline='2000-01-01' WHERE id=$1",
      [memberPoll],
    );
    expect((await page.request.put(voteUrl, { data: vote })).status()).toBe(
      409,
    );
    await db.query("DELETE FROM schedule_polls WHERE id=$1", [memberPoll]);
    // 利用者がDiscordイベント作成権限を持たない場合、予定と確定状態を残さない。
    const created = await page.request.post(
      `/local/api/polls/${isolatedGuild}`,
      { data: { title: "Discord権限", options: [option] } },
    );
    expect(created.status()).toBe(201);
    const { poll } = await created.json();
    pollId = poll.id;
    const event = {
      name: poll.title,
      ...option,
      color: "#123456",
      notifications: [{ num: 30, unit: "minutes" }],
      discord_scheduled_event: true,
    };
    const forbidden = await page.request.post(
      `/local/api/polls/${isolatedGuild}/${poll.id}/confirm`,
      {
        data: {
          option_id: poll.options[0].id,
          expected_version: poll.version,
          event,
        },
      },
    );
    expect(forbidden.status()).toBe(403);
    expect(
      (
        await (
          await page.request.get(`/local/api/polls/${isolatedGuild}/${poll.id}`)
        ).json()
      ).status,
    ).toBe("open");
    await page.request.delete(`/local/api/polls/${isolatedGuild}/${poll.id}`);
    pollId = undefined;
    // 管理者の確認は予定とDiscordの対応付けをまとめて保存する。
    const linked = await page.request.post(`/local/api/polls/${guild}`, {
      data: { title: "Discord連携付き確定", options: [option] },
    });
    const linkedPoll = (await linked.json()).poll;
    pollId = linkedPoll.id;
    await db.query(
      "INSERT INTO event_settings (guild_id,channel_id) VALUES ($1,$2)",
      [guild, E2E_CHANNELS.general.id],
    );
    const result = await page.request.post(
      `/local/api/polls/${guild}/${pollId}/confirm`,
      {
        data: {
          option_id: linkedPoll.options[0].id,
          expected_version: linkedPoll.version,
          event,
        },
      },
    );
    expect(result.status()).toBe(201);
    const body = await result.json();
    eventId = body.event.id;
    expect(body.event.discord_scheduled_event_id).toBeTruthy();
    expect(body.event.notifications).toEqual(event.notifications);
    expect(body.announcement).toBe("sent");
  } finally {
    if (pollId)
      await page.request.delete(`/local/api/polls/${guild}/${pollId}`);
    if (eventId)
      await page.request.delete(`/local/api/events/${guild}/${eventId}`);
    await db.query("DELETE FROM event_settings WHERE guild_id=$1", [guild]);
    await db.end();
  }
});

test("編集を開いた後の再取得でも他の編集者の変更を上書きしない", async ({
  page,
}) => {
  const input = {
    title: "競合確認",
    description: null,
    deadline: null,
    options: [
      {
        start_at: "2099-01-01T10:00:00",
        end_at: "2099-01-01T11:00:00",
        is_all_day: false,
      },
    ],
  };
  const created = await page.request.post(`/local/api/polls/${guild}`, {
    data: input,
  });
  const { poll } = await created.json();
  try {
    await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
    await page.getByRole("button", { name: "候補を編集" }).click();
    const dialog = page.getByRole("dialog", { name: "日程調整を編集" });
    await dialog.getByLabel("タイトル", { exact: true }).fill("古い画面の変更");
    expect(
      (
        await page.request.put(`/local/api/polls/${guild}/${poll.id}`, {
          data: {
            ...input,
            title: "別の編集者の変更",
            options: poll.options,
            expected_version: poll.version,
          },
        })
      ).status(),
    ).toBe(200);
    // 詳細の15秒ポーリングがフォームへ新しいpropsを渡した後に保存する。
    await expect(
      page.getByRole("heading", {
        name: "別の編集者の変更",
        includeHidden: true,
      }),
    ).toBeVisible({ timeout: 25_000 });
    const response = page.waitForResponse(
      (r) =>
        r.url().endsWith(`/polls/${guild}/${poll.id}`) &&
        r.request().method() === "PUT",
    );
    await dialog.getByRole("button", { name: "変更を保存" }).click();
    expect((await response).status()).toBe(409);
    await expect(dialog.getByRole("alert")).toBeVisible();
    const current = await page.request.get(
      `/local/api/polls/${guild}/${poll.id}`,
    );
    expect((await current.json()).title).toBe("別の編集者の変更");
  } finally {
    await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
  }
});

test("確定中にBotの権限が失われたら再確認の導線を表示する", async ({
  page,
}) => {
  await setGuildEventPermissions(guild, {
    botCreateEvents: true,
    userCreateEvents: true,
  });
  await page.request.post(`/local/api/guilds/${guild}/@me/permissions/refresh`);
  const response = await page.request.post(`/local/api/polls/${guild}`, {
    data: {
      title: "Bot権限の再確認",
      options: [
        {
          start_at: "2099-01-01T10:00:00",
          end_at: "2099-01-01T11:00:00",
          is_all_day: false,
        },
      ],
    },
  });
  const { poll } = await response.json();
  try {
    await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
    await page.getByRole("button", { name: "この候補で確定" }).click();
    const dialog = page.getByRole("dialog", { name: "予定を作成" });
    const checkbox = dialog.getByRole("checkbox", {
      name: "Discord のイベントとしても作成する",
    });
    await checkbox.check();
    await setGuildEventPermissions(guild, {
      botCreateEvents: false,
      userCreateEvents: true,
    });
    await dialog.getByRole("button", { name: "作成", exact: true }).click();
    await expect(checkbox).toBeDisabled();
    await expect(
      dialog.getByRole("button", { name: "権限を再確認" }),
    ).toBeVisible();
    expect(
      (
        await (
          await page.request.get(`/local/api/polls/${guild}/${poll.id}`)
        ).json()
      ).status,
    ).toBe("open");
  } finally {
    await setGuildEventPermissions(guild, null);
    await page.request.post(
      `/local/api/guilds/${guild}/@me/permissions/refresh`,
    );
    await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
  }
});

test("回答してほしい人を名前で選び、未回答の人だけに呼びかける (#545)", async ({
  page,
}) => {
  const db = new Pool({ connectionString: DATABASE_URL });
  const title = `呼びかけ ${Date.now().toString(36)}`;
  page.on("dialog", (dialog) => dialog.accept());
  let pollId: string | undefined;
  try {
    await page.goto(`/dashboard/${guild}/polls`);
    await page
      .getByRole("button", { name: "日程調整を作成", exact: true })
      .click();
    const form = page.getByRole("dialog", { name: "日程調整を作成" });
    await form.getByLabel("タイトル", { exact: true }).fill(title);
    const search = form.getByLabel("メンバーの名前かユーザーID");
    await search.fill("回答");
    const matches = form.getByRole("list", { name: "メンバーの候補" });
    // Bot は回答できないので候補に出ない
    await expect(matches.getByRole("button")).toHaveCount(1);
    // 名前を探している途中の Enter や、選び忘れたままの保存では作成しない
    await search.press("Enter");
    await form
      .getByRole("button", { name: "日程調整を作成", exact: true })
      .click();
    await expect(form.getByRole("alert")).toContainText(
      "検索欄に入力が残っています",
    );
    await matches.getByRole("button", { name: E2E_MEMBER.name }).click();
    await expect(
      form.getByRole("button", { name: `${E2E_MEMBER.name}を外す` }),
    ).toBeVisible();
    await form
      .getByRole("button", { name: "日程調整を作成", exact: true })
      .click();
    await expect(
      page.getByRole("heading", { name: title, exact: true }),
    ).toBeVisible();
    pollId = new URL(page.url()).pathname.split("/").at(-1);

    const card = page.getByRole("region", { name: "回答してほしい人" });
    await expect(card.getByText("1人中1人が未回答です。")).toBeVisible();
    await expect(card.getByText(E2E_MEMBER.name)).toBeVisible();
    await expect(card.getByText("未回答", { exact: true })).toBeVisible();
    const remind = card.getByRole("button", { name: "未回答の人に呼びかける" });
    // 投稿先が未設定なら理由を出し、設定した後ですぐにやり直せる
    await remind.click();
    await expect(card.getByRole("alert")).toContainText("投稿先が未設定");
    await db.query(
      "INSERT INTO event_settings (guild_id,channel_id) VALUES ($1,$2)",
      [guild, E2E_CHANNELS.general.id],
    );
    await remind.click();
    await expect(card.getByRole("status")).toContainText(
      "未回答の1人に Discord で呼びかけました。",
    );
    await expect(remind).toBeDisabled();
    await expect(card.getByText("次に呼びかけられる時刻")).toBeVisible();
    const posted = (await postedMessages()).filter((message) =>
      message.embeds?.[0]?.title?.includes(title),
    );
    expect(posted).toHaveLength(1);
    expect(posted[0].content).toContain(`<@${E2E_MEMBER.discordId}>`);
    expect(posted[0].allowed_mentions).toEqual({
      parse: [],
      users: [E2E_MEMBER.discordId],
    });

    // Discord のボタンと同じ表に回答が入ると、回答済みになる
    await db.query(
      "INSERT INTO schedule_poll_votes(option_id,user_id,answer,updated_at) SELECT id,$2,'yes',now() FROM schedule_poll_options WHERE poll_id=$1",
      [pollId, E2E_MEMBER.discordId],
    );
    await page.reload();
    await expect(card.getByText("全員が回答しました。")).toBeVisible();
    await expect(remind).toHaveCount(0);

    // 編集で指定を外すと、一覧ごと消える
    await page.getByRole("button", { name: "候補を編集" }).click();
    const edit = page.getByRole("dialog", { name: "日程調整を編集" });
    await edit
      .getByRole("button", { name: `${E2E_MEMBER.name}を外す` })
      .click();
    await edit.getByRole("button", { name: "変更を保存" }).click();
    await expect(edit).toBeHidden();
    await expect(card).toHaveCount(0);
  } finally {
    await db.query("DELETE FROM event_settings WHERE guild_id=$1", [guild]);
    if (pollId)
      await page.request.delete(`/local/api/polls/${guild}/${pollId}`);
    await db.end();
  }
});

test.describe("確定後の添付の送り直し (#464)", () => {
  // 直前のテストが権限を変えるギルドは、戻した後も api のキャッシュに古い権限が残ることがある
  // (取り直しは 10 秒に 1 回まで) ので、権限を差し替えないギルドを使う
  const guild = E2E_GUILDS.admin.id;
  const option = {
    start_at: "2099-01-01T10:00:00",
    end_at: "2099-01-01T11:00:00",
    is_all_day: false,
  };
  const pdf = {
    name: "資料.pdf",
    mimeType: "application/pdf",
    buffer: Buffer.from("%PDF-1.7\n日程調整の添付\n%%EOF"),
  };

  test("添付だけ失敗した後の「保存」は、確定し直さず作成済みの予定を更新する", async ({
    page,
  }) => {
    const title = `確定後の保存 ${Date.now().toString(36)}`;
    const created = await page.request.post(`/local/api/polls/${guild}`, {
      data: { title, options: [option] },
    });
    const { poll } = await created.json();
    let eventId: number | undefined;
    let confirms = 0;
    page.on("request", (request) => {
      if (request.url().endsWith("/confirm") && request.method() === "POST")
        confirms++;
    });
    let fail = true;
    await page.route(`${ATTACHMENT_MOCK_URL}/**`, (route) =>
      fail && route.request().method() === "PUT"
        ? route.abort()
        : route.continue(),
    );
    try {
      await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
      await page.getByRole("button", { name: "この候補で確定" }).click();
      const create = page.getByRole("dialog", { name: "予定を作成" });
      const guidance = page.getByText("選んだ候補で予定を作成します。", {
        exact: false,
      });
      await expect(guidance).toBeVisible();
      // Discord イベント連携も、更新で作り直したり外したりしない
      await create
        .getByRole("checkbox", { name: "Discord のイベントとしても作成する" })
        .check();
      await openEventTab(create, "添付・共有");
      await create
        .getByLabel("ファイルを添付", { exact: true })
        .setInputFiles(pdf);
      const confirmed = page.waitForResponse((r) =>
        r.url().endsWith("/confirm"),
      );
      await create.getByRole("button", { name: "作成", exact: true }).click();
      const response = await confirmed;
      expect(response.status()).toBe(201);
      const { event } = await response.json();
      eventId = event.id;
      expect(event.discord_scheduled_event_id).toBeTruthy();

      const edit = page.getByRole("dialog", { name: "予定を編集" });
      await expect(
        edit.getByText("予定は保存済みです。", { exact: false }),
      ).toBeVisible();
      await expect(guidance).toHaveCount(0);
      // 日程調整の画面では予定を削除できないので、ボタンも出さない
      await expect(
        edit.getByRole("button", { name: "削除", exact: true }),
      ).toHaveCount(0);

      // 送信がまた失敗しても、同じ予定を更新するだけで何度でもやり直せる
      const update = () =>
        page.waitForResponse(
          (r) =>
            r.url().endsWith(`/local/api/events/${guild}/${eventId}`) &&
            r.request().method() === "PUT",
        );
      const save = edit.getByRole("button", { name: "保存", exact: true });
      let updated = update();
      await save.click();
      expect((await updated).status()).toBe(200);
      await expect(
        edit.getByRole("button", { name: "添付を再試行" }),
      ).toBeEnabled();

      // 保存後も候補の日時は変えられず、ほかの入力は変えられる
      await openEventTab(edit, "基本");
      await expect(edit.getByLabel("開始日", { exact: true })).toBeDisabled();
      await expect(edit.getByLabel("開始時刻", { exact: true })).toBeDisabled();
      const renamed = `${title} 変更後`;
      await edit.getByRole("textbox", { name: "タイトル" }).fill(renamed);
      fail = false;
      updated = update();
      await save.click();
      const result = await (await updated).json();
      expect(result).toMatchObject({
        ...option,
        name: renamed,
        discord_scheduled_event_id: event.discord_scheduled_event_id,
      });
      await expect(edit).toBeHidden();
      expect(confirms).toBe(1);
      expect(
        await scheduledEventState(event.discord_scheduled_event_id),
      ).toBeDefined();
      expect(
        await (
          await page.request.get(
            `/local/api/events/${guild}/${eventId}/attachments`,
          )
        ).json(),
      ).toHaveLength(1);

      // 予定は二重に作られず、更新後の内容で 1 件だけ残る
      const listed = await page.request.get(
        `/local/api/events/${guild}?start=2099-01-01T00:00:00&end=2099-01-02T00:00:00`,
      );
      expect(listed.status()).toBe(200);
      const names = (await listed.json())
        .map((row: { name: string }) => row.name)
        .filter((name: string) => name.startsWith(title));
      expect(names).toEqual([renamed]);
      await page.goto(`/dashboard/${guild}?date=2099-01-01`);
      await expect(eventOn(page, renamed)).toBeVisible();
    } finally {
      await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
      if (eventId)
        await page.request.delete(`/local/api/events/${guild}/${eventId}`);
    }
  });

  test("「添付を再試行」で送り直した後も「保存」で閉じられる", async ({
    page,
  }) => {
    const created = await page.request.post(`/local/api/polls/${guild}`, {
      data: { title: "確定後の再試行", options: [option] },
    });
    const { poll } = await created.json();
    let eventId: number | undefined;
    let confirms = 0;
    page.on("request", (request) => {
      if (request.url().endsWith("/confirm") && request.method() === "POST")
        confirms++;
    });
    let fail = true;
    await page.route(`${ATTACHMENT_MOCK_URL}/**`, (route) =>
      fail && route.request().method() === "PUT"
        ? route.abort()
        : route.continue(),
    );
    try {
      await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
      await page.getByRole("button", { name: "この候補で確定" }).click();
      const create = page.getByRole("dialog", { name: "予定を作成" });
      await openEventTab(create, "添付・共有");
      await create
        .getByLabel("ファイルを添付", { exact: true })
        .setInputFiles(pdf);
      const confirmed = page.waitForResponse((r) =>
        r.url().endsWith("/confirm"),
      );
      await create.getByRole("button", { name: "作成", exact: true }).click();
      eventId = (await (await confirmed).json()).event.id;
      const edit = page.getByRole("dialog", { name: "予定を編集" });
      const retry = edit.getByRole("button", { name: "添付を再試行" });
      await expect(retry).toBeEnabled();
      fail = false;
      await retry.click();
      await expect(
        edit.getByRole("button", { name: "ダウンロード" }),
      ).toHaveCount(1);
      await edit.getByRole("button", { name: "保存", exact: true }).click();
      await expect(edit).toBeHidden();
      expect(confirms).toBe(1);
    } finally {
      await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
      if (eventId)
        await page.request.delete(`/local/api/events/${guild}/${eventId}`);
    }
  });

  test("確定を待つ間に別の候補を開いたら、遅れて届いた応答で上書きしない", async ({
    page,
  }) => {
    const created = await page.request.post(`/local/api/polls/${guild}`, {
      data: {
        title: "遅れて届く確定",
        options: [
          option,
          {
            ...option,
            start_at: "2099-01-02T15:00:00",
            end_at: "2099-01-02T16:00:00",
          },
        ],
      },
    });
    const { poll } = await created.json();
    let eventId: number | undefined;
    let release!: () => void;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route("**/confirm", async (route) => {
      const response = await route.fetch();
      eventId = (await response.json()).event.id;
      await held;
      await route.fulfill({ response });
    });
    try {
      await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
      const pick = page.getByRole("button", { name: "この候補で確定" });
      await pick.first().click();
      const dialog = page.getByRole("dialog", { name: "予定を作成" });
      await dialog.getByRole("button", { name: "作成", exact: true }).click();
      await expect.poll(() => eventId).toBeTruthy();
      await page.keyboard.press("Escape");
      await expect(dialog).toBeHidden();
      await pick.last().click();
      const start = dialog.getByLabel("開始時刻", { exact: true });
      await expect(start).toHaveValue("15:00");
      release();
      await expect(
        page.getByText("日程が確定しました。", { exact: false }),
      ).toBeVisible();
      await expect(dialog).toBeVisible();
      await expect(start).toHaveValue("15:00");
      await expect(
        page.getByRole("dialog", { name: "予定を編集" }),
      ).toHaveCount(0);
    } finally {
      release();
      await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
      if (eventId)
        await page.request.delete(`/local/api/events/${guild}/${eventId}`);
    }
  });
});

test.describe("JST候補と個人設定の引継ぎ", () => {
  test.use({ timezoneId: "America/New_York" });
  test("DST欠落時刻の現在時刻でも未来の締切を作成できる", async ({ page }) => {
    await page.clock.setFixedTime(new Date("2099-03-07T17:30:00Z"));
    await page.goto(`/dashboard/${guild}/polls`);
    await page
      .getByRole("button", { name: "日程調整を作成", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "日程調整を作成" });
    await dialog.getByLabel("タイトル", { exact: true }).fill("DST締切");
    await dialog.getByLabel("締切（任意・日本時間）").fill("2099-03-08T03:00");
    const saved = page.waitForResponse(
      (r) =>
        r.url().endsWith(`/polls/${guild}`) && r.request().method() === "POST",
    );
    await dialog
      .getByRole("button", { name: "日程調整を作成", exact: true })
      .click();
    const response = await saved;
    expect(response.status()).toBe(201);
    const { poll } = await response.json();
    expect(poll.deadline).toBe("2099-03-08T03:00:00");
    await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
  });
  test("DSTで欠落する時刻もそのまま確定し、個人の色と通知なしを使う", async ({
    page,
  }) => {
    await page.clock.setFixedTime(new Date("2026-03-07T18:00:00Z"));
    const option = {
      start_at: "2026-03-08T02:30:00",
      end_at: "2026-03-08T03:00:00",
      is_all_day: false,
    };
    const created = await page.request.post(`/local/api/polls/${guild}`, {
      data: { title: "DST候補", options: [option] },
    });
    expect(created.status()).toBe(201);
    const { poll } = await created.json();
    let eventId: number | undefined;
    try {
      await page.addInitScript(() =>
        localStorage.setItem(
          "discalendar-calendar-settings",
          JSON.stringify({ defaultColor: "#2196F3", defaultNotifications: [] }),
        ),
      );
      await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
      await page
        .getByRole("button", { name: "この候補で確定", exact: true })
        .click();
      const dialog = page.getByRole("dialog", { name: "予定を作成" });
      await expect(dialog.getByLabel("開始時刻", { exact: true })).toHaveValue(
        "02:30",
      );
      await expect(
        dialog.getByRole("checkbox", {
          name: "Discord のイベントとしても作成する",
        }),
      ).toBeDisabled();
      const confirmed = page.waitForResponse(
        (r) => r.url().endsWith("/confirm") && r.request().method() === "POST",
      );
      await dialog.getByRole("button", { name: "作成", exact: true }).click();
      const response = await confirmed;
      expect(response.status()).toBe(201);
      const { event } = await response.json();
      eventId = event.id;
      expect(event).toMatchObject({
        ...option,
        color: "#2196F3",
        notifications: [],
      });
    } finally {
      await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
      if (eventId)
        await page.request.delete(`/local/api/events/${guild}/${eventId}`);
    }
  });
});

test("多数の参加者名を逐次取得し、一部失敗でも他の名前を表示する", async ({
  page,
}) => {
  const db = new Pool({ connectionString: DATABASE_URL });
  const result = await page.request.post(`/local/api/polls/${guild}`, {
    data: {
      title: "多数の回答",
      options: [
        {
          start_at: "2099-01-01T20:00:00",
          end_at: "2099-01-01T21:00:00",
          is_all_day: false,
        },
      ],
    },
  });
  const { poll } = await result.json();
  // next dev では React の StrictMode でマウントが 2 回走り、最初の取得が中断されて同じ組を取り直す。
  // 呼び出し順ではなく ID の組で失敗させ、同時実行の判定は組ごとに最後の取得で行う。
  const served = new Map<string, { start: number; end: number }>();
  try {
    await db.query(
      "INSERT INTO schedule_poll_votes(option_id,user_id,answer,updated_at) SELECT $1,(500000000000000000+i)::text,'yes',now() FROM generate_series(1,41) AS i",
      [poll.options[0].id],
    );
    await page.route(`**/guilds/${guild}/members?*`, async (route) => {
      const start = Date.now();
      const ids =
        new URL(route.request().url()).searchParams.get("ids")?.split(",") ??
        [];
      await new Promise((resolve) => setTimeout(resolve, 100));
      // 2 組目 (21〜40 人目) だけ失敗させる
      const fail = ids.includes("500000000000000021");
      await route.fulfill({
        status: fail ? 503 : 200,
        json: fail
          ? {}
          : ids.map((user_id) => ({
              user_id,
              display_name: `参加者${user_id.slice(-2)}`,
              avatar_url: null,
            })),
      });
      // 中断された取得は同じ組の取り直しで上書きする
      served.set(ids.join(","), { start, end: Date.now() });
    });
    await page.goto(`/dashboard/${guild}/polls/${poll.id}`);
    await expect(page.getByText("参加者41", { exact: true })).toBeVisible();
    await expect(page.getByText("参加者01", { exact: true })).toBeVisible();
    await expect(
      page.getByText("500000000000000021", { exact: true }),
    ).toBeVisible();
    // 3 組を 1 回ずつ、前の応答を待ってから次を取得する
    const timings = [...served.values()].sort((a, b) => a.start - b.start);
    expect(timings).toHaveLength(3);
    for (let i = 1; i < timings.length; i++)
      expect(timings[i].start).toBeGreaterThanOrEqual(timings[i - 1].end);
  } finally {
    await page.request.delete(`/local/api/polls/${guild}/${poll.id}`);
    await db.end();
  }
});
