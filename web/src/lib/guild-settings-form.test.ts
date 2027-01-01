import { describe, expect, it } from "vitest";
import type { GuildConfig } from "@/lib/api/types";
import {
  configToFormValues,
  formValuesToConfigInput,
  guildSettingsSchema,
} from "./guild-settings-form";

const config: GuildConfig = {
  guild_id: "200000000000000001",
  restricted: true,
  editor_role_ids: [],
  notify_at_start: false,
  all_day_notification_time: "09:00",
  default_notifications: [{ num: 30, unit: "minutes" }],
  notification_channel_id: "400000000000000001",
  locale: "ja",
  notification_channel_configured: true,
  poll_channel_id: null,
  poll_channel_configured: false,
};

describe("configToFormValues / formValuesToConfigInput", () => {
  it("API の設定とフォームの値を往復できる", () => {
    const values = configToFormValues(config);
    expect(values).toEqual({
      locale: "ja",
      restricted: true,
      editorRoleIds: [],
      notifyAtStart: false,
      allDayNotificationTime: "09:00",
      notifications: [{ num: 30, unit: "minutes" }],
      notificationChannelId: "400000000000000001",
      pollChannelId: "",
    });
    expect(
      formValuesToConfigInput(values, { restricted: true, editorRoles: true }),
    ).toEqual({
      locale: "ja",
      restricted: true,
      editor_role_ids: [],
      notify_at_start: false,
      default_notifications: [{ num: 30, unit: "minutes" }],
      notification_channel_id: "400000000000000001",
    });
  });

  it("編集制限と編集ロールは変えていなければ送らない (別の管理者の変更を巻き戻さない、#456)", () => {
    const values = { ...configToFormValues(config), restricted: false };
    const input = formValuesToConfigInput(values);
    expect("restricted" in input).toBe(false);
    expect("editor_role_ids" in input).toBe(false);
  });

  it("終日予定の通知時刻は変えたときだけ送る (#548)", () => {
    const values = {
      ...configToFormValues(config),
      allDayNotificationTime: "21:30",
    };
    expect(formValuesToConfigInput(values)).not.toHaveProperty(
      "all_day_notification_time",
    );
    expect(
      formValuesToConfigInput(values, { allDayNotificationTime: true })
        .all_day_notification_time,
    ).toBe("21:30");
  });

  it("終日予定の通知時刻は HH:mm だけを受け付ける", () => {
    const accepts = (allDayNotificationTime: string) =>
      guildSettingsSchema.safeParse({
        ...configToFormValues(config),
        allDayNotificationTime,
      }).success;
    for (const time of ["00:00", "09:00", "23:59"]) {
      expect(accepts(time), time).toBe(true);
    }
    for (const time of ["", "9:00", "24:00", "09:60", "09:00:00"]) {
      expect(accepts(time), time).toBe(false);
    }
  });

  it("通知先が未設定なら空文字で持ち、送信では省略する (api が「変更しない」と解釈する)", () => {
    const values = configToFormValues({
      ...config,
      notification_channel_id: null,
      locale: "ja",
      notification_channel_configured: false,
    });
    expect(values.notificationChannelId).toBe("");
    const input = formValuesToConfigInput(values);
    expect("notification_channel_id" in input).toBe(false);
  });

  it("日程調整の投稿先は変えたときだけ送り、「通知先と同じ」は null で送る (#478)", () => {
    const values = configToFormValues({
      ...config,
      poll_channel_id: "400000000000000002",
      poll_channel_configured: true,
    });
    expect(values.pollChannelId).toBe("400000000000000002");
    expect("poll_channel_id" in formValuesToConfigInput(values)).toBe(false);
    expect(
      formValuesToConfigInput(values, { pollChannel: true }).poll_channel_id,
    ).toBe("400000000000000002");
    expect(
      formValuesToConfigInput(
        { ...values, pollChannelId: "" },
        { pollChannel: true },
      ).poll_channel_id,
    ).toBeNull();
  });

  it("既定の事前通知は予定ダイアログと同じ検証 (件数と値域)", () => {
    const base = configToFormValues(config);
    expect(guildSettingsSchema.safeParse(base).success).toBe(true);
    expect(
      guildSettingsSchema.safeParse({
        ...base,
        notifications: [{ num: 0, unit: "minutes" }],
      }).success,
    ).toBe(false);
    expect(
      guildSettingsSchema.safeParse({
        ...base,
        notifications: Array.from({ length: 11 }, () => ({
          num: 1,
          unit: "hours",
        })),
      }).success,
    ).toBe(false);
  });

  it("既定の事前通知も同じタイミングの重複を止め、保存済みの重複は 1 件にまとめて読み込む (#256)", () => {
    const base = configToFormValues({
      ...config,
      default_notifications: [
        { num: 1, unit: "hours" },
        { num: 60, unit: "minutes" },
        { num: 1, unit: "days" },
      ],
    });
    expect(base.notifications).toEqual([
      { num: 1, unit: "hours" },
      { num: 1, unit: "days" },
    ]);
    expect(guildSettingsSchema.safeParse(base).success).toBe(true);
    expect(
      guildSettingsSchema.safeParse({
        ...base,
        notifications: [...base.notifications, { num: 24, unit: "hours" }],
      }).success,
    ).toBe(false);
  });
});
