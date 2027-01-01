import {
  addMinutes,
  format,
  max,
  set,
  setHours,
  startOfDay,
  startOfHour,
  subDays,
} from "date-fns";
import { z } from "zod";
import type {
  ApiEvent,
  ApiEventInput,
  Notification,
  NotificationUnit,
} from "@/lib/api/types";
import {
  notificationMinutes,
  nowInJst,
  parseApiDateTime,
  uniqueNotifications,
} from "@/lib/calendar-events";
import { charLength } from "@/lib/char-count";
import { isValidLocation } from "@/lib/event-location";

// 予定の作成・編集フォーム (旧 NewEvent.vue) のスキーマと API との相互変換。
// 上限値は api/src/models/events.rs の validate() と揃えている。
// 文字数は api と同じくコードポイント単位で数える (zod の .max() は UTF-16 単位なので使わない。#462)

export const NAME_MAX_CHARS = 32;
export const DESCRIPTION_MAX_CHARS = 1000;
export const LOCATION_MAX_CHARS = 200;
export const NOTIFICATIONS_MAX = 10;
// api/src/models/notifications.rs の NOTIFICATION_NUM_MIN / NOTIFICATION_NUM_MAX と同じ値 (#46)
export const NOTIFICATION_NUM_MIN = 1;
export const NOTIFICATION_NUM_MAX = 100;
/** 旧フォームの既定色 */
export const DEFAULT_COLOR = "#F44336";

/** 旧フォームの v-color-picker の swatches (4 列 × 5 行) */
export const COLOR_SWATCHES = [
  "#F44336",
  "#E91E63",
  "#9C27B0",
  "#673AB7",
  "#3F51B5",
  "#2196F3",
  "#03A9F4",
  "#00BCD4",
  "#009688",
  "#4CAF50",
  "#8BC34A",
  "#CDDC39",
  "#FFEB3B",
  "#FFC107",
  "#FF9800",
  "#FF5722",
  "#9E9E9E",
  "#212121",
  "#FF0000",
  "#0000FF",
] as const;

export const NOTIFICATION_UNITS: { value: NotificationUnit; label: string }[] =
  [
    { value: "weeks", label: "週間前" },
    { value: "days", label: "日前" },
    { value: "hours", label: "時間前" },
    { value: "minutes", label: "分前" },
  ];

/**
 * サーバー設定 (#181) を取れていないときの既定の事前通知 (旧フォームの既定 = 1 日前と 1 時間前)。
 * 通常はサーバー設定の `default_notifications` (api 側の既定値も同じ) を使う
 */
export const DEFAULT_NOTIFICATIONS: Notification[] = [
  { num: 1, unit: "days" },
  { num: 1, unit: "hours" },
];

/** "HH:mm" (00:00〜23:59) */
export const TIME_PATTERN = /^([01]\d|2[0-3]):[0-5]\d$/;
const HEX_COLOR_PATTERN = /^#[0-9A-Fa-f]{6}$/;
const NOTIFICATION_NUM_MESSAGE = `${NOTIFICATION_NUM_MIN}〜${NOTIFICATION_NUM_MAX}の範囲で入力してください`;

/** 「num unit 前」1 件。予定ダイアログとサーバー設定の「既定の事前通知」(#181) で共通 */
export const notificationSchema = z.object({
  num: z
    .number({ error: "数値を入力してください" })
    .int("整数で入力してください")
    .min(NOTIFICATION_NUM_MIN, NOTIFICATION_NUM_MESSAGE)
    .max(NOTIFICATION_NUM_MAX, NOTIFICATION_NUM_MESSAGE),
  unit: z.enum([
    "minutes",
    "hours",
    "days",
    "weeks",
  ] as const satisfies readonly NotificationUnit[]),
});

/** 色・通知の検証は予定と個人設定で共用する。 */
export const colorSchema = z
  .string()
  .regex(HEX_COLOR_PATTERN, "色は #RRGGBB 形式で指定してください");
/** 保存済みの通知の形 (個人設定の読み込みなど)。重複は検証しない */
export const notificationsSchema = z
  .array(notificationSchema)
  .max(NOTIFICATIONS_MAX, `通知は${NOTIFICATIONS_MAX}件まで設定できます`);
export const NOTIFICATION_DUPLICATE_MESSAGE =
  "同じタイミングの通知がすでにあります";
/**
 * 通知の入力欄 (予定・個人設定・サーバー設定のフォーム) の検証。
 * 「60分前」と「1時間前」のような同じタイミングの通知は Bot が 1 回しか送らないので、
 * 何回届くか誤解しないよう、後から足した行で止める (#256)。
 * 保存済みの重複は、フォームに読み込むときに `uniqueNotifications` でまとめておく
 */
export const notificationsInputSchema = notificationsSchema.superRefine(
  (notifications, ctx) => {
    const seen = new Set<number>();
    notifications.forEach((notification, index) => {
      const minutes = notificationMinutes(notification);
      if (seen.has(minutes)) {
        ctx.addIssue({
          code: "custom",
          message: NOTIFICATION_DUPLICATE_MESSAGE,
          path: [index, "num"],
        });
      }
      seen.add(minutes);
    });
  },
);
/** 「通知を追加」で足す行の候補。先頭から、まだ無いタイミングのものを使う */
const ADD_CANDIDATES: readonly Notification[] = [
  { num: 1, unit: "hours" },
  { num: 30, unit: "minutes" },
  { num: 1, unit: "days" },
  { num: 2, unit: "hours" },
  { num: 10, unit: "minutes" },
  { num: 3, unit: "hours" },
  { num: 2, unit: "days" },
  { num: 1, unit: "weeks" },
  { num: 6, unit: "hours" },
  { num: 12, unit: "hours" },
  { num: 3, unit: "days" },
];

/**
 * 足す行の初期値。同じタイミングの通知は重複としてエラーになる (#256) ので、
 * 既存の行と重ならないものを選ぶ (件数の上限より候補が多いので必ず見つかる)
 */
export function nextNotification(
  current: readonly Partial<Notification>[] | undefined,
): Notification {
  const used = new Set(
    (current ?? []).flatMap((notification) =>
      notification.num !== undefined && notification.unit !== undefined
        ? [
            notificationMinutes({
              num: notification.num,
              unit: notification.unit,
            }),
          ]
        : [],
    ),
  );
  const next =
    ADD_CANDIDATES.find(
      (candidate) => !used.has(notificationMinutes(candidate)),
    ) ?? ADD_CANDIDATES[0];
  return { ...next };
}

export const EVENT_DURATION_MINUTES = [30, 60, 90, 120, 180] as const;
export const eventCreationDefaultsSchema = z.object({
  defaultColor: colorSchema,
  defaultNotifications: notificationsSchema.nullable(),
  defaultDurationMinutes: z.union(
    EVENT_DURATION_MINUTES.map((minutes) => z.literal(minutes)),
  ),
});
export type EventCreationDefaults = z.infer<typeof eventCreationDefaultsSchema>;
export const DEFAULT_EVENT_CREATION_SETTINGS: EventCreationDefaults = {
  defaultColor: DEFAULT_COLOR,
  defaultNotifications: null,
  defaultDurationMinutes: 30,
};

export const MENTIONS_MAX = 10;
export const mentionIdSchema = z
  .string()
  .refine(
    (id) =>
      /^[1-9][0-9]{0,19}$/.test(id) &&
      BigInt(id) <= BigInt("18446744073709551615"),
    "正しいユーザーIDを入力してください",
  );
const notificationMentionsSchema = z
  .array(
    z.discriminatedUnion("type", [
      z.object({ type: z.literal("everyone") }),
      z.object({ type: z.literal("role"), id: mentionIdSchema }),
      z.object({ type: z.literal("user"), id: mentionIdSchema }),
    ]),
  )
  .max(MENTIONS_MAX, "メンション先は10件以内で指定してください")
  .refine(
    (mentions) =>
      new Set(
        mentions.map((m) =>
          m.type === "everyone" ? m.type : `${m.type}:${m.id}`,
        ),
      ).size === mentions.length,
    "メンション先が重複しています",
  );

export const eventFormSchema = z
  .object({
    name: z
      .string()
      .trim()
      .min(1, "タイトルを入力してください")
      .refine(
        (value) => charLength(value) <= NAME_MAX_CHARS,
        `タイトルは${NAME_MAX_CHARS}文字以内で入力してください`,
      ),
    isAllDay: z.boolean(),
    startDate: z.date({ error: "開始日を選択してください" }),
    /** "HH:mm"。終日のときは使わない */
    startTime: z.string(),
    endDate: z.date({ error: "終了日を選択してください" }),
    /** "HH:mm"。終日のときは使わない */
    endTime: z.string(),
    color: colorSchema,
    notifications: notificationsInputSchema,
    notificationMentions: notificationMentionsSchema.optional(),
    description: z
      .string()
      .refine(
        (value) => charLength(value) <= DESCRIPTION_MAX_CHARS,
        `説明は${DESCRIPTION_MAX_CHARS}文字以内で入力してください`,
      ),
    location: z
      .string()
      .refine(
        (value) => charLength(value) <= LOCATION_MAX_CHARS,
        `場所 / URL は${LOCATION_MAX_CHARS}文字以内で入力してください`,
      )
      .refine(isValidLocation, "URL は http または https で入力してください"),
    /** Discord のスケジュールイベントとしても作成・同期する (#94) */
    discordEvent: z.boolean(),
    /** Discord イベントの開催場所種別 (#325) */
    discordEventLocationType: z.enum(["external", "voice", "stage"]),
    /** ボイス / ステージ選択時のチャンネル ID (未選択なら "") */
    discordEventChannelId: z.string(),
  })
  .superRefine((values, ctx) => {
    if (
      values.discordEvent &&
      values.discordEventLocationType !== "external" &&
      !values.discordEventChannelId
    ) {
      ctx.addIssue({
        code: "custom",
        path: ["discordEventChannelId"],
        message: "開催場所のチャンネルを選択してください",
      });
    }
    if (!values.isAllDay) {
      let valid = true;
      if (!TIME_PATTERN.test(values.startTime)) {
        valid = false;
        ctx.addIssue({
          code: "custom",
          path: ["startTime"],
          message: "開始時刻を入力してください",
        });
      }
      if (!TIME_PATTERN.test(values.endTime)) {
        valid = false;
        ctx.addIssue({
          code: "custom",
          path: ["endTime"],
          message: "終了時刻を入力してください",
        });
      }
      if (!valid) return;
    }
    const { start, end } = formDateTimes(values);
    if (end < start) {
      ctx.addIssue({
        code: "custom",
        path: [values.isAllDay ? "endDate" : "endTime"],
        message: "終了日時を開始日時より前にすることはできません",
      });
    } else if (values.discordEvent && !values.isAllDay && end === start) {
      // Discord の外部イベントは終了が開始より後である必要がある (api の validate_discord_flag と同じ条件)
      ctx.addIssue({
        code: "custom",
        path: ["endTime"],
        message: "Discord のイベントにするには終了を開始より後にしてください",
      });
    }
  });

export type EventFormValues = z.infer<typeof eventFormSchema>;

type FormRange = Pick<
  EventFormValues,
  "isAllDay" | "startDate" | "startTime" | "endDate" | "endTime"
>;

function combine(date: Date, time: string): Date {
  const [hours, minutes] = time.split(":").map(Number);
  return set(startOfDay(date), { hours, minutes });
}

/**
 * フォームの開始日時をJST文字列で返す。時刻が未入力・不正なら null。
 * Discord 連携 (#94) の「開始が過去なら連携できない」の判定に使う (api 側の検証と同じ条件)
 */
export function formStartAt(
  values: Pick<EventFormValues, "isAllDay" | "startDate" | "startTime">,
): string | null {
  if (!values.isAllDay && !TIME_PATTERN.test(values.startTime)) return null;
  return `${format(values.startDate, "yyyy-MM-dd")}T${values.isAllDay ? "00:00" : values.startTime}:00`;
}

/**
 * 送信直前に Discord 連携 (#94) の可否をもう一度確かめ、連携できない開始日時なら
 * チェックを落とした値を返す。
 *
 * チェックボックスの無効化は開いた時点の時刻で決まるので、ダイアログを開いたまま
 * 開始時刻をまたぐと、有効なまま送信されて api の検証 (`validate_discord_flag`) で
 * 400 になってしまう。案内どおり「過去開始なら連携しない (連携済みなら解除)」に倒す
 */
export function withCheckedDiscordEvent(
  values: EventFormValues,
  now = new Date(),
): EventFormValues {
  if (!values.discordEvent) return values;
  const startAt = formStartAt(values);
  if (startAt === null || Date.parse(`${startAt}+09:00`) > now.getTime()) {
    return values;
  }
  return {
    ...values,
    discordEvent: false,
    discordEventLocationType: "external",
    discordEventChannelId: "",
  };
}

/**
 * フォームの値 → 実際の開始/終了日時。
 * 終日予定は両端とも 0:00 で、終了日は「含む」(DB の表現と同じ)
 */
export function toDateRange(values: FormRange): { start: Date; end: Date } {
  if (values.isAllDay) {
    return {
      start: startOfDay(values.startDate),
      end: startOfDay(values.endDate),
    };
  }
  return {
    start: combine(values.startDate, values.startTime),
    end: combine(values.endDate, values.endTime),
  };
}

// JSTの壁時計をローカルDateに結合するとDSTの欠落時刻が補正されるため、検証と送信は文字列で揃える。
function formDateTimes(values: FormRange): { start: string; end: string } {
  return {
    start: `${format(values.startDate, "yyyy-MM-dd")}T${values.isAllDay ? "00:00" : values.startTime}:00`,
    end: `${format(values.endDate, "yyyy-MM-dd")}T${values.isAllDay ? "00:00" : values.endTime}:00`,
  };
}

export function eventFormToApiInput(values: EventFormValues): ApiEventInput {
  const { start, end } = formDateTimes(values);
  const description = values.description.trim();
  const location = values.location.trim();
  return {
    name: values.name,
    description: description ? description : null,
    location: location ? location : null,
    notifications: values.notifications,
    notification_mentions: values.notificationMentions,
    color: values.color.toUpperCase(),
    is_all_day: values.isAllDay,
    start_at: start,
    end_at: end,
    discord_scheduled_event: values.discordEvent,
    discord_scheduled_event_channel_id:
      values.discordEvent &&
      values.discordEventLocationType !== "external" &&
      values.discordEventChannelId
        ? values.discordEventChannelId
        : null,
  };
}

/**
 * 既存の予定を編集フォームに読み込む。
 * 複製 (#91) もここを通るので、連携済み予定を複製するとチェックが入った状態で始まり、
 * 作成時に新しい Discord イベントも作られる
 */
export function eventToFormValues(event: ApiEvent): EventFormValues {
  const start = parseApiDateTime(`${event.start_at.slice(0, 10)}T00:00:00`);
  const end = parseApiDateTime(`${event.end_at.slice(0, 10)}T00:00:00`);
  return {
    name: event.name,
    description: event.description ?? "",
    location: event.location ?? "",
    color: event.color,
    isAllDay: event.is_all_day,
    startDate: startOfDay(start),
    startTime: event.start_at.slice(11, 16),
    endDate: startOfDay(end),
    endTime: event.end_at.slice(11, 16),
    notificationMentions: event.notification_mentions?.map((mention) => ({
      ...mention,
    })),
    // 重複した通知が保存されている古い予定も、届く通知は変えずに編集・保存できるよう 1 件にまとめて読み込む (#256)
    notifications: uniqueNotifications(event.notifications).map(
      ({ num, unit }) => ({ num, unit }),
    ),
    discordEvent: event.discord_scheduled_event_id !== null,
    discordEventLocationType:
      event.discord_scheduled_event_id !== null &&
      (event.discord_scheduled_event_entity_type === "voice" ||
        event.discord_scheduled_event_entity_type === "stage")
        ? event.discord_scheduled_event_entity_type
        : event.discord_scheduled_event_id !== null &&
            event.discord_scheduled_event_channel_id
          ? "voice"
          : "external",
    discordEventChannelId:
      event.discord_scheduled_event_id !== null
        ? (event.discord_scheduled_event_channel_id ?? "")
        : "",
  };
}

/**
 * カレンダー上で範囲選択したときの初期値。
 * end は FullCalendar 流儀の「含まない」(終日なら翌日 0:00) なので、終日は 1 日戻す。
 * `defaultNotifications` はサーバー設定の「新しい予定の既定の事前通知」(#181)。
 * 個人設定に通知の指定があれば優先し、両方未指定なら従来の既定を使う
 */
export function newEventFormValues(
  start: Date,
  end: Date | null,
  allDay: boolean,
  defaultNotifications: readonly Notification[] = DEFAULT_NOTIFICATIONS,
  defaults: EventCreationDefaults = DEFAULT_EVENT_CREATION_SETTINGS,
): EventFormValues {
  const base = {
    name: "",
    description: "",
    location: "",
    color: defaults.defaultColor,
    // サーバーの既定値・個人設定に重複が保存されていても、開いた時点で重複エラーにならないよう
    // 1 件にまとめて読み込む (届く通知は変わらない、#256)
    notifications: uniqueNotifications(
      defaults.defaultNotifications ?? defaultNotifications,
    ).map(({ num, unit }) => ({ num, unit })),
    isAllDay: allDay,
    discordEvent: false,
    discordEventLocationType: "external" as const,
    discordEventChannelId: "",
  };
  if (allDay) {
    const first = startOfDay(start);
    const last = end ? subDays(startOfDay(end), 1) : first;
    // 終日の日付範囲は維持し、解除時に使う時刻だけ個人設定の長さにする
    const now = startOfHour(new Date());
    return {
      ...base,
      startDate: first,
      endDate: max([first, last]),
      startTime: format(now, "HH:mm"),
      endTime: format(
        addMinutes(now, defaults.defaultDurationMinutes),
        "HH:mm",
      ),
    };
  }
  const endAt = end ?? addMinutes(start, defaults.defaultDurationMinutes);
  return {
    ...base,
    startDate: startOfDay(start),
    startTime: format(start, "HH:mm"),
    endDate: startOfDay(endAt),
    endTime: format(endAt, "HH:mm"),
  };
}

/** 「新規作成」ボタンの初期値。次の正時から個人設定の長さ (未指定なら30分)。 */
export function defaultEventFormValues(
  now = new Date(),
  defaultNotifications?: readonly Notification[],
  defaults: EventCreationDefaults = DEFAULT_EVENT_CREATION_SETTINGS,
): EventFormValues {
  const currentHour = startOfHour(nowInJst(now));
  const start = setHours(currentHour, currentHour.getHours() + 1);
  return newEventFormValues(start, null, false, defaultNotifications, defaults);
}
