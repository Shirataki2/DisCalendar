import { z } from "zod";
import type { GuildConfig, GuildConfigInput } from "@/lib/api/types";
import { uniqueNotifications } from "@/lib/calendar-events";
import { notificationsInputSchema, TIME_PATTERN } from "@/lib/event-form";
import { resolveLanguage } from "@/lib/i18n";

// サーバー設定の「全般」(components/guild-settings/general-settings.tsx) のフォームと API との相互変換 (#181)。
// 通知の上限値は予定ダイアログ (event-form.ts) と同じ

export const guildSettingsSchema = z.object({
  locale: z.enum(["ja", "en"]),
  restricted: z.boolean(),
  editorRoleIds: z
    .array(z.string())
    .max(25, "編集ロールは25件まで設定できます"),
  /** 予定の開始時刻に通知する */
  notifyAtStart: z.boolean(),
  /** 終日予定の通知時刻 (JST の "HH:mm"、#548) */
  allDayNotificationTime: z
    .string()
    .regex(TIME_PATTERN, "終日予定の通知時刻を入力してください"),
  /** 新しい予定の既定の事前通知。フィールド名は NotificationsField (共通部品) に合わせる */
  notifications: notificationsInputSchema,
  /** 通知先チャンネルの ID。"" は未設定 */
  notificationChannelId: z.string(),
  /** 日程調整の投稿先チャンネルの ID (#478)。"" は予定の通知先と同じ */
  pollChannelId: z.string(),
});

export type GuildSettingsFormValues = z.infer<typeof guildSettingsSchema>;

export function configToFormValues(
  config: GuildConfig,
): GuildSettingsFormValues {
  return {
    locale: resolveLanguage(config.locale),
    restricted: config.restricted,
    editorRoleIds: [...config.editor_role_ids],
    notifyAtStart: config.notify_at_start,
    allDayNotificationTime: config.all_day_notification_time,
    // 重複が保存されていても届く通知は変わらないので、1 件にまとめて読み込む (#256)
    notifications: uniqueNotifications(config.default_notifications).map(
      ({ num, unit }) => ({ num, unit }),
    ),
    notificationChannelId: config.notification_channel_id ?? "",
    pollChannelId: config.poll_channel_id ?? "",
  };
}

/** フォームで変えた項目 (react-hook-form の dirtyFields から作る) */
export interface ChangedGuildSettings {
  editorRoles?: boolean;
  restricted?: boolean;
  pollChannel?: boolean;
  allDayNotificationTime?: boolean;
}

/**
 * 未設定 ("") のままなら通知先は送らない (api 側で「変更しない」扱い)。
 * 編集制限・編集ロール・日程調整の投稿先・終日予定の通知時刻は変えたときだけ送る。古いフォームから通知の設定などを保存したときに、
 * 別の管理者がその間に変えた値を巻き戻さないため (#456)
 */
export function formValuesToConfigInput(
  values: GuildSettingsFormValues,
  changed: ChangedGuildSettings = {},
): GuildConfigInput {
  return {
    locale: values.locale,
    ...(changed.restricted ? { restricted: values.restricted } : {}),
    ...(changed.editorRoles ? { editor_role_ids: values.editorRoleIds } : {}),
    notify_at_start: values.notifyAtStart,
    ...(changed.allDayNotificationTime
      ? { all_day_notification_time: values.allDayNotificationTime }
      : {}),
    default_notifications: values.notifications,
    ...(values.notificationChannelId
      ? { notification_channel_id: values.notificationChannelId }
      : {}),
    ...(changed.pollChannel
      ? { poll_channel_id: values.pollChannelId || null }
      : {}),
  };
}
