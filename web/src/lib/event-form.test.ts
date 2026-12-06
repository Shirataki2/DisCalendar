import { describe, expect, it } from "vitest";
import type { ApiEvent } from "@/lib/api/types";
import {
  DEFAULT_COLOR,
  DESCRIPTION_MAX_CHARS,
  defaultEventFormValues,
  type EventFormValues,
  eventFormSchema,
  eventFormToApiInput,
  eventToFormValues,
  formStartAt,
  LOCATION_MAX_CHARS,
  NAME_MAX_CHARS,
  NOTIFICATION_DUPLICATE_MESSAGE,
  NOTIFICATION_NUM_MAX,
  NOTIFICATIONS_MAX,
  newEventFormValues,
  nextNotification,
  toDateRange,
  withCheckedDiscordEvent,
} from "@/lib/event-form";

// 日付はローカル時刻で組み立てる (API の JST 文字列はブラウザのローカル時刻をそのまま JST とみなすので、
// テストの実行環境のタイムゾーンに依存しない)
const day = (d: number, h = 0, m = 0) => new Date(2026, 7, d, h, m);
const utc = (d: number, h: number, m = 0) =>
  new Date(Date.UTC(2026, 7, d, h, m));

const valid: EventFormValues = {
  name: "定例会",
  isAllDay: false,
  startDate: day(23),
  startTime: "10:00",
  endDate: day(23),
  endTime: "11:30",
  color: "#f44336",
  notifications: [{ num: 1, unit: "days" }],
  description: "",
  location: "",
  discordEvent: false,
  discordEventLocationType: "external",
  discordEventChannelId: "",
};

/** 検証エラーを path ("a.b") → message の一覧にする */
function issuesOf(values: unknown): Record<string, string> {
  const result = eventFormSchema.safeParse(values);
  if (result.success) return {};
  return Object.fromEntries(
    result.error.issues.map((issue) => [issue.path.join("."), issue.message]),
  );
}

describe("eventFormSchema", () => {
  it("正しい入力を受け付ける", () => {
    expect(eventFormSchema.safeParse(valid).success).toBe(true);
  });

  it("タイトルは必須で、前後の空白を除いて上限 (api の validate と同じ) まで", () => {
    expect(issuesOf({ ...valid, name: "   " })).toHaveProperty("name");
    expect(issuesOf({ ...valid, name: "あ".repeat(NAME_MAX_CHARS) })).toEqual(
      {},
    );
    expect(
      issuesOf({ ...valid, name: "あ".repeat(NAME_MAX_CHARS + 1) }),
    ).toHaveProperty("name");
    // trim されるので空白込みで上限を超えていてもよい
    const parsed = eventFormSchema.parse({
      ...valid,
      name: `  ${"あ".repeat(NAME_MAX_CHARS)}  `,
    });
    expect(parsed.name).toBe("あ".repeat(NAME_MAX_CHARS));
  });

  it("絵文字は api (chars().count()) と同じく 1 文字と数える (#462)", () => {
    const emoji = "😀";
    expect(issuesOf({ ...valid, name: emoji.repeat(17) })).toEqual({});
    expect(issuesOf({ ...valid, name: emoji.repeat(NAME_MAX_CHARS) })).toEqual(
      {},
    );
    expect(
      issuesOf({ ...valid, name: emoji.repeat(NAME_MAX_CHARS + 1) }),
    ).toHaveProperty("name");
    expect(
      issuesOf({ ...valid, description: emoji.repeat(DESCRIPTION_MAX_CHARS) }),
    ).toEqual({});
    expect(
      issuesOf({
        ...valid,
        description: emoji.repeat(DESCRIPTION_MAX_CHARS + 1),
      }),
    ).toHaveProperty("description");
    expect(
      issuesOf({ ...valid, location: emoji.repeat(LOCATION_MAX_CHARS) }),
    ).toEqual({});
    expect(
      issuesOf({ ...valid, location: emoji.repeat(LOCATION_MAX_CHARS + 1) }),
    ).toHaveProperty("location");
  });

  it("説明の上限", () => {
    expect(
      issuesOf({ ...valid, description: "a".repeat(DESCRIPTION_MAX_CHARS) }),
    ).toEqual({});
    expect(
      issuesOf({
        ...valid,
        description: "a".repeat(DESCRIPTION_MAX_CHARS + 1),
      }),
    ).toHaveProperty("description");
  });

  it("説明は Markdown 記号を含む1000文字を上限にし、元の文字列を送る", () => {
    const description = `**${"あ".repeat(996)}**`;
    expect(issuesOf({ ...valid, description })).toEqual({});
    expect(eventFormToApiInput({ ...valid, description }).description).toBe(
      description,
    );
    expect(
      issuesOf({ ...valid, description: `${description}あ` }),
    ).toHaveProperty("description");
  });

  it("場所の文字数と URL スキームを検証する", () => {
    expect(
      issuesOf({ ...valid, location: "😀".repeat(LOCATION_MAX_CHARS) }),
    ).toEqual({});
    expect(
      issuesOf({ ...valid, location: "😀".repeat(LOCATION_MAX_CHARS + 1) }),
    ).toHaveProperty("location");
    expect(issuesOf({ ...valid, location: "会議室 A" })).toEqual({});
    expect(issuesOf({ ...valid, location: "Room: A" })).toEqual({});
    expect(issuesOf({ ...valid, location: "Zoom: 定例会" })).toEqual({});
    expect(
      issuesOf({ ...valid, location: "https://meet.example.com/room" }),
    ).toEqual({});
    expect(
      issuesOf({ ...valid, location: "javascript:alert(1)" }),
    ).toHaveProperty("location");
    expect(issuesOf({ ...valid, location: "https://" })).toHaveProperty(
      "location",
    );
  });

  it("色は #RRGGBB のみ", () => {
    expect(issuesOf({ ...valid, color: "#ABCDEF" })).toEqual({});
    expect(issuesOf({ ...valid, color: "#fff" })).toHaveProperty("color");
    expect(issuesOf({ ...valid, color: "red" })).toHaveProperty("color");
  });

  it("通知は件数と num の範囲を検証する", () => {
    // 同じタイミングは重複として別に弾くので、件数の検証は異なる値で行う (#256)
    const many = Array.from({ length: NOTIFICATIONS_MAX }, (_, index) => ({
      num: index + 1,
      unit: "minutes" as const,
    }));
    expect(issuesOf({ ...valid, notifications: many })).toEqual({});
    expect(
      issuesOf({
        ...valid,
        notifications: [...many, { num: 1, unit: "weeks" as const }],
      }),
    ).toHaveProperty("notifications");
    expect(
      issuesOf({ ...valid, notifications: [{ num: 0, unit: "hours" }] }),
    ).toHaveProperty("notifications.0.num");
    expect(
      issuesOf({
        ...valid,
        notifications: [{ num: NOTIFICATION_NUM_MAX + 1, unit: "hours" }],
      }),
    ).toHaveProperty("notifications.0.num");
    expect(
      issuesOf({ ...valid, notifications: [{ num: 1.5, unit: "hours" }] }),
    ).toHaveProperty("notifications.0.num");
    expect(
      issuesOf({ ...valid, notifications: [{ num: 1, unit: "months" }] }),
    ).toHaveProperty("notifications.0.unit");
  });

  it("時間指定のときは HH:mm の時刻が必須", () => {
    expect(issuesOf({ ...valid, startTime: "" })).toHaveProperty("startTime");
    expect(issuesOf({ ...valid, endTime: "25:00" })).toHaveProperty("endTime");
    expect(issuesOf({ ...valid, endTime: "9:00" })).toHaveProperty("endTime");
    // 終日なら時刻欄は見ない
    expect(
      issuesOf({ ...valid, isAllDay: true, startTime: "", endTime: "" }),
    ).toEqual({});
  });

  it("終了が開始より前ならエラー (時間指定は endTime、終日は endDate に付く)", () => {
    expect(issuesOf({ ...valid, endTime: "09:59" })).toEqual({
      endTime: "終了日時を開始日時より前にすることはできません",
    });
    // 同時刻は許可 (isBefore は厳密)
    expect(issuesOf({ ...valid, endTime: "10:00" })).toEqual({});
    // ただし Discord 連携 (#94) を有効にした時刻指定の予定は、終了が開始より後でないと
    // Discord 側が受け付けない (api の validate_discord_flag と同じ条件)
    expect(
      issuesOf({ ...valid, endTime: "10:00", discordEvent: true }),
    ).toHaveProperty("endTime");
    // 終日は終了に +1 日されるので同日でよい
    expect(issuesOf({ ...valid, isAllDay: true, discordEvent: true })).toEqual(
      {},
    );
    expect(
      issuesOf({ ...valid, isAllDay: true, endDate: day(22) }),
    ).toHaveProperty("endDate");
    // 終日は日付だけ見る (時刻欄の値が逆でもよい)
    expect(
      issuesOf({
        ...valid,
        isAllDay: true,
        endDate: day(23),
        startTime: "12:00",
        endTime: "08:00",
      }),
    ).toEqual({});
  });
});

describe("通知の重複 (#256)", () => {
  it("同じタイミングの通知は後から足した行をエラーにする", () => {
    expect(
      issuesOf({
        ...valid,
        notifications: [
          { num: 1, unit: "hours" },
          { num: 30, unit: "minutes" },
          { num: 60, unit: "minutes" },
          { num: 1, unit: "hours" },
        ],
      }),
    ).toEqual({
      "notifications.2.num": NOTIFICATION_DUPLICATE_MESSAGE,
      "notifications.3.num": NOTIFICATION_DUPLICATE_MESSAGE,
    });
  });

  it("単位が違っても分換算が違えば受け付ける", () => {
    expect(
      issuesOf({
        ...valid,
        notifications: [
          { num: 1, unit: "days" },
          { num: 23, unit: "hours" },
          { num: 1, unit: "weeks" },
        ],
      }),
    ).toEqual({});
  });

  it("重複が保存されている古い予定は 1 件にまとめて読み込み、そのまま保存できる", () => {
    const values = eventToFormValues({
      ...apiEvent,
      notifications: [
        { num: 2, unit: "hours" },
        { num: 1, unit: "days" },
        { num: 2, unit: "hours" },
        { num: 120, unit: "minutes" },
      ],
    });
    expect(values.notifications).toEqual([
      { num: 2, unit: "hours" },
      { num: 1, unit: "days" },
    ]);
    expect(eventFormSchema.safeParse(values).success).toBe(true);
  });
});

describe("新規作成の初期値 (#256)", () => {
  const duplicated = [
    { num: 1, unit: "hours" as const },
    { num: 60, unit: "minutes" as const },
    { num: 1, unit: "days" as const },
  ];

  it("保存済みの既定値 (サーバー / 個人設定) の重複はまとめて読み込み、そのまま保存できる", () => {
    for (const values of [
      // サーバーの既定の事前通知
      newEventFormValues(day(23), null, false, duplicated),
      // 個人設定の既定の事前通知
      newEventFormValues(day(23), null, false, undefined, {
        defaultColor: "#2196F3",
        defaultDurationMinutes: 60,
        defaultNotifications: duplicated,
      }),
    ]) {
      expect(values.notifications).toEqual([
        { num: 1, unit: "hours" },
        { num: 1, unit: "days" },
      ]);
      expect(
        eventFormSchema.safeParse({ ...values, name: "予定" }).success,
      ).toBe(true);
    }
  });
});

describe("nextNotification (#256)", () => {
  it("「通知を追加」はまだ無いタイミングを選ぶ", () => {
    expect(nextNotification([])).toEqual({ num: 1, unit: "hours" });
    // 既定の「1日前・1時間前」があるときに足しても重複エラーにならない
    expect(
      nextNotification([
        { num: 1, unit: "days" },
        { num: 60, unit: "minutes" },
      ]),
    ).toEqual({ num: 30, unit: "minutes" });
  });

  it("上限まで足しても毎回ちがうタイミングになる", () => {
    const list: ReturnType<typeof nextNotification>[] = [];
    for (let i = 0; i < NOTIFICATIONS_MAX; i++)
      list.push(nextNotification(list));
    expect(
      eventFormSchema.safeParse({ ...valid, notifications: list }).success,
    ).toBe(true);
  });
});

describe("withCheckedDiscordEvent", () => {
  // 予定の開始は 2026-08-23 10:00 (ローカル = JST とみなす)。
  // 判定に渡す「今」は UTC で作る (nowInJst が JST の壁時計に読み替える)
  const linked: EventFormValues = { ...valid, discordEvent: true };

  it("開始が未来ならそのまま (同じ参照を返す)", () => {
    // UTC 00:59 = JST 09:59
    expect(withCheckedDiscordEvent(linked, utc(23, 0, 59))).toBe(linked);
  });

  it("開始時刻をまたいでいたらチェックを落とす", () => {
    // UTC 01:00 = JST 10:00 (開始と同時刻。api も「現在以前」は拒否する)
    expect(withCheckedDiscordEvent(linked, utc(23, 1)).discordEvent).toBe(
      false,
    );
    expect(withCheckedDiscordEvent(linked, utc(23, 2)).discordEvent).toBe(
      false,
    );
  });

  it("元から連携なしなら触らない", () => {
    expect(withCheckedDiscordEvent(valid, utc(23, 2))).toBe(valid);
  });

  it("時刻が不正で開始が決まらないときは触らない (フォームの検証に任せる)", () => {
    const broken = { ...linked, startTime: "" };
    expect(withCheckedDiscordEvent(broken, utc(23, 2))).toBe(broken);
  });
});

describe("toDateRange", () => {
  it("時間指定は日付と時刻を合わせる", () => {
    expect(toDateRange(valid)).toEqual({
      start: day(23, 10, 0),
      end: day(23, 11, 30),
    });
  });

  it("終日は両端とも 0:00 (終了日は含む)", () => {
    expect(
      toDateRange({
        isAllDay: true,
        startDate: day(23, 15),
        startTime: "10:00",
        endDate: day(24, 3),
        endTime: "11:00",
      }),
    ).toEqual({ start: day(23), end: day(24) });
  });
});

describe("eventFormToApiInput", () => {
  it("API の形式 (JST 文字列・大文字の色・空の説明は null) に変換する", () => {
    expect(eventFormToApiInput(valid)).toEqual({
      name: "定例会",
      description: null,
      location: null,
      notification_mentions: undefined,
      notifications: [{ num: 1, unit: "days" }],
      color: "#F44336",
      is_all_day: false,
      start_at: "2026-08-23T10:00:00",
      end_at: "2026-08-23T11:30:00",
      discord_scheduled_event: false,
      discord_scheduled_event_channel_id: null,
    });
  });

  it("Discord 連携のチェックはフラグとして送る", () => {
    expect(
      eventFormToApiInput({ ...valid, discordEvent: true })
        .discord_scheduled_event,
    ).toBe(true);
  });

  it("説明は前後の空白を除く", () => {
    expect(
      eventFormToApiInput({ ...valid, description: "  メモ\n " }).description,
    ).toBe("メモ");
  });

  it("終日予定は 0:00 固定で終了日を含む形 (DB と同じ表現) にする", () => {
    const input = eventFormToApiInput({
      ...valid,
      isAllDay: true,
      endDate: day(25),
    });
    expect(input.is_all_day).toBe(true);
    expect(input.start_at).toBe("2026-08-23T00:00:00");
    expect(input.end_at).toBe("2026-08-25T00:00:00");
  });
});

const apiEvent: ApiEvent = {
  id: 1,
  guild_id: "200000000000000001",
  name: "定例会",
  description: null,
  location: null,
  notifications: [{ num: 30, unit: "minutes" }],
  color: "#2196F3",
  is_all_day: false,
  start_at: "2026-08-23T10:00:00",
  end_at: "2026-08-24T11:30:00",
  created_at: "2026-08-01T00:00:00",
  created_by: null,
  updated_by: null,
  updated_at: null,
  discord_scheduled_event_id: null,
};

describe("eventToFormValues", () => {
  it("API の予定を編集フォームの値にする", () => {
    expect(eventToFormValues(apiEvent)).toEqual({
      name: "定例会",
      description: "",
      location: "",
      color: "#2196F3",
      isAllDay: false,
      startDate: day(23),
      startTime: "10:00",
      endDate: day(24),
      endTime: "11:30",
      notifications: [{ num: 30, unit: "minutes" }],
      notificationMentions: undefined,
      discordEvent: false,
      discordEventLocationType: "external",
      discordEventChannelId: "",
    });
  });

  it("Discord 連携済みの予定はチェックが入った状態で読み込む", () => {
    expect(
      eventToFormValues({
        ...apiEvent,
        discord_scheduled_event_id: "9001",
      }).discordEvent,
    ).toBe(true);
  });

  it("フォーム → API → フォームで値が保たれる", () => {
    const values: EventFormValues = {
      ...valid,
      description: "メモ",
      color: "#2196F3",
    };
    const input = eventFormToApiInput(values);
    expect(
      eventToFormValues({ ...apiEvent, ...input, description: "メモ" }),
    ).toEqual(values);
  });
});

describe("newEventFormValues", () => {
  it("時間指定の範囲選択は開始・終了をそのまま使う", () => {
    const values = newEventFormValues(day(23, 9, 30), day(23, 12, 0), false);
    expect(values).toMatchObject({
      isAllDay: false,
      startDate: day(23),
      startTime: "09:30",
      endDate: day(23),
      endTime: "12:00",
      name: "",
      color: DEFAULT_COLOR,
    });
    // 旧フォームの既定の通知 (1 日前と 1 時間前)
    expect(values.notifications).toEqual([
      { num: 1, unit: "days" },
      { num: 1, unit: "hours" },
    ]);
  });

  it("終了がなければ 30 分後", () => {
    expect(newEventFormValues(day(23, 23, 30), null, false)).toMatchObject({
      startDate: day(23),
      startTime: "23:30",
      endDate: day(24),
      endTime: "00:00",
    });
  });

  it("終日の範囲選択は FullCalendar の「翌日 0:00 (含まない)」を 1 日戻す", () => {
    expect(newEventFormValues(day(23), day(26), true)).toMatchObject({
      isAllDay: true,
      startDate: day(23),
      endDate: day(25),
    });
    // 単日 (end が翌日) と end なし
    expect(newEventFormValues(day(23), day(24), true)).toMatchObject({
      startDate: day(23),
      endDate: day(23),
    });
    expect(newEventFormValues(day(23), null, true)).toMatchObject({
      startDate: day(23),
      endDate: day(23),
    });
  });

  it("終日でも「終日」を外したときのために HH:mm の時刻が入っている", () => {
    const values = newEventFormValues(day(23), day(24), true);
    expect(values.startTime).toMatch(/^\d{2}:00$/);
    expect(values.endTime).toMatch(/^\d{2}:30$/);
  });
});

describe("defaultEventFormValues", () => {
  it.each([
    ["区切り直前", utc(23, 4, 59), day(23), "14:00", day(23), "14:30"],
    ["区切り時刻", utc(23, 5), day(23), "15:00", day(23), "15:30"],
    ["23時台", utc(23, 14, 47), day(24), "00:00", day(24), "00:30"],
  ])(
    "%sでも現在より後の正時から30分にする",
    (_case, now, startDate, startTime, endDate, endTime) => {
      expect(defaultEventFormValues(now)).toMatchObject({
        isAllDay: false,
        startDate,
        startTime,
        endDate,
        endTime,
      });
    },
  );

  it("DST終了日の重複時刻でも壁時計の次の正時にする", () => {
    // JST 2026-11-01 01:30。America/New_York では 01:00 台が2回ある日
    expect(
      defaultEventFormValues(new Date(Date.UTC(2026, 9, 31, 16, 30))),
    ).toMatchObject({
      startDate: new Date(2026, 10, 1),
      startTime: "02:00",
      endDate: new Date(2026, 10, 1),
      endTime: "02:30",
    });
  });

  it("サーバー設定の既定の事前通知 (#181) を初期値にする (空なら通知なし)", () => {
    const thirty = [{ num: 30, unit: "minutes" as const }];
    expect(defaultEventFormValues(day(23), thirty).notifications).toEqual(
      thirty,
    );
    expect(defaultEventFormValues(day(23), []).notifications).toEqual([]);
    expect(
      newEventFormValues(day(23), null, true, thirty).notifications,
    ).toEqual(thirty);
    // 初期値はフォームの値として複製する (設定のキャッシュをフォームが書き換えない)
    const values = defaultEventFormValues(day(23), thirty);
    expect(values.notifications[0]).not.toBe(thirty[0]);
  });
});

describe("個人設定を使った新規作成", () => {
  const defaults = {
    defaultColor: "#2196F3",
    defaultDurationMinutes: 60 as const,
    defaultNotifications: [],
  };
  it("個人通知はサーバーより優先し、日付をまたいで1時間後にする", () => {
    expect(
      defaultEventFormValues(
        utc(23, 14, 45),
        [{ num: 1, unit: "days" }],
        defaults,
      ),
    ).toMatchObject({
      color: "#2196F3",
      notifications: [],
      startTime: "00:00",
      endDate: day(24),
      endTime: "01:00",
    });
  });
  it("範囲選択は終了を優先する", () => {
    expect(
      newEventFormValues(day(23, 9), day(23, 12), false, undefined, defaults)
        .endTime,
    ).toBe("12:00");
    expect(
      newEventFormValues(day(23, 9), null, false, undefined, defaults).endTime,
    ).toBe("10:00");
  });
  it("個人未指定ならサーバー通知、サーバー未取得なら従来値を使う", () => {
    const inherited = { ...defaults, defaultNotifications: null };
    expect(
      defaultEventFormValues(day(23), [], inherited).notifications,
    ).toEqual([]);
    expect(
      defaultEventFormValues(day(23), undefined, inherited).notifications,
    ).toHaveLength(2);
  });
  it("個人通知もコピーする", () => {
    const notifications = [{ num: 30, unit: "minutes" as const }];
    const values = defaultEventFormValues(day(23), undefined, {
      ...defaults,
      defaultNotifications: notifications,
    });
    expect(values.notifications).toEqual(notifications);
    expect(values.notifications[0]).not.toBe(notifications[0]);
  });
});

it("通知メンションを編集・複製・送信で保持し、不正なIDと重複・上限超過を拒否する", () => {
  const notificationMentions = [
    { type: "everyone" as const },
    { type: "role" as const, id: "123456789012345678" },
    { type: "user" as const, id: "234567890123456789" },
  ];
  const values = { ...valid, notificationMentions, notifications: [] };
  expect(eventFormSchema.safeParse(values).success).toBe(true);
  const input = eventFormToApiInput(values);
  expect(input.notification_mentions).toEqual(notificationMentions);
  const event: ApiEvent = {
    ...input,
    id: 1,
    guild_id: "123",
    description: null,
    location: null,
    created_at: input.start_at,
    created_by: null,
    updated_by: null,
    updated_at: null,
    discord_scheduled_event_id: null,
  };
  expect(eventToFormValues(event).notificationMentions).toEqual(
    notificationMentions,
  );
  for (const id of ["0", "01", "-1", "18446744073709551616", "1><@everyone"]) {
    expect(
      eventFormSchema.safeParse({
        ...values,
        notificationMentions: [{ type: "user", id }],
      }).success,
    ).toBe(false);
  }
  for (const count of [2, 11]) {
    expect(
      eventFormSchema.safeParse({
        ...values,
        notificationMentions: Array.from({ length: count }, () => ({
          type: "everyone",
        })),
      }).success,
    ).toBe(false);
  }
});

it("DSTで欠落する時刻もJSTとして過去判定する", () => {
  const values = {
    ...valid,
    startDate: new Date(2026, 2, 8),
    startTime: "02:30",
    discordEvent: true,
  };
  expect(formStartAt(values)).toBe("2026-03-08T02:30:00");
  expect(
    withCheckedDiscordEvent(values, new Date("2026-03-07T18:00:00Z"))
      .discordEvent,
  ).toBe(false);
});

it("繰り返しの開始にはタイムゾーン変換せずJSTの曜日を保つ", () => {
  expect(
    formStartAt({
      ...valid,
      startDate: new Date(2026, 0, 2),
      startTime: "01:00",
    }),
  ).toBe("2026-01-02T01:00:00");
});

describe("Discord イベントの開催場所 (#325)", () => {
  it("ボイス・ステージ選択時はチャンネル未選択を弾く", () => {
    const voiceEmpty = eventFormSchema.safeParse({
      ...valid,
      discordEvent: true,
      discordEventLocationType: "voice",
      discordEventChannelId: "",
    });
    expect(voiceEmpty.success).toBe(false);

    const voiceSelected = eventFormSchema.safeParse({
      ...valid,
      discordEvent: true,
      discordEventLocationType: "voice",
      discordEventChannelId: "400000000000000004",
    });
    expect(voiceSelected.success).toBe(true);
    expect(
      eventFormToApiInput({
        ...valid,
        discordEvent: true,
        discordEventLocationType: "voice",
        discordEventChannelId: "400000000000000004",
      }).discord_scheduled_event_channel_id,
    ).toBe("400000000000000004");
  });

  it("ApiEvent の種別とチャンネル ID をフォーム初期値へ復元する", () => {
    const baseEvent: ApiEvent = {
      id: 1,
      guild_id: "111",
      name: "定例",
      description: null,
      location: "メモ",
      notifications: [],
      color: "#5865F2",
      is_all_day: false,
      start_at: "2026-08-23T10:00:00",
      end_at: "2026-08-23T11:00:00",
      created_at: "2026-08-01T00:00:00",
      created_by: null,
      updated_by: null,
      updated_at: null,
      discord_scheduled_event_id: "999",
      discord_scheduled_event_entity_type: "stage",
      discord_scheduled_event_channel_id: "400000000000000005",
    };
    const loaded = eventToFormValues(baseEvent);
    expect(loaded.discordEvent).toBe(true);
    expect(loaded.discordEventLocationType).toBe("stage");
    expect(loaded.discordEventChannelId).toBe("400000000000000005");
  });
});
