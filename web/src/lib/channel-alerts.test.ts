import { describe, expect, test } from "vitest";
import type { GuildChannel, NotificationPermission } from "@/lib/api/types";
import {
  channelAlertKey,
  describeChannelAlert,
  findChannelAlerts,
  hasHiddenDestination,
  parseDismissedChannelAlerts,
  pruneDismissedChannelAlerts,
} from "./channel-alerts";

function channel(
  id: string,
  missing: NotificationPermission[] = [],
): GuildChannel {
  return {
    id,
    name: `channel-${id}`,
    category: null,
    can_post: missing.length === 0,
    missing_permissions: missing,
  };
}

const config = (notification: string | null, poll: string | null = null) => ({
  notification_channel_id: notification,
  poll_channel_id: poll,
});

describe("投稿できない投稿先の判定", () => {
  test("投稿できるチャンネルと未設定のときは何も出さない", () => {
    const channels = [channel("1"), channel("2")];
    expect(findChannelAlerts(config("1", "2"), channels)).toEqual([]);
    expect(findChannelAlerts(config("1"), channels)).toEqual([]);
    // 未設定と、ID が返らない一般メンバー
    expect(findChannelAlerts(config(null), channels)).toEqual([]);
    expect(findChannelAlerts(config(null), [])).toEqual([]);
  });

  test("権限が足りないチャンネルと、一覧に無いチャンネルを分ける", () => {
    const channels = [channel("1", ["send_messages"]), channel("2")];
    expect(findChannelAlerts(config("1"), channels)).toEqual([
      {
        target: "notifications",
        channelId: "1",
        channel: { name: "channel-1", missingPermissions: ["send_messages"] },
      },
    ]);
    expect(findChannelAlerts(config("9"), channels)).toEqual([
      { target: "notifications", channelId: "9", channel: null },
    ]);
  });

  test("日程調整の投稿先も確かめ、通知先と同じなら 1 件にまとめる", () => {
    const channels = [channel("1", ["embed_links"]), channel("2")];
    const targets = (notification: string | null, poll: string | null) =>
      findChannelAlerts(config(notification, poll), channels).map(
        (alert) => alert.target,
      );
    expect(targets("2", "1")).toEqual(["polls"]);
    expect(targets(null, "1")).toEqual(["polls"]);
    expect(targets("1", "9")).toEqual(["notifications", "polls"]);
    expect(targets("1", "1")).toEqual(["notifications"]);
  });
});

describe("閉じた記録", () => {
  const key = (
    notification: string | null,
    poll: string | null,
    channels: GuildChannel[],
  ) =>
    findChannelAlerts(config(notification, poll), channels).map(
      channelAlertKey,
    );

  test("投稿先・チャンネル・足りない権限のどれかが変わると別のキーになる", () => {
    const keys = [
      ...key("1", null, [channel("1", ["send_messages"])]),
      ...key("1", null, [channel("1", ["send_messages", "embed_links"])]),
      ...key("1", null, []),
      ...key("2", null, []),
      ...key(null, "1", []),
    ];
    expect(new Set(keys).size).toBe(5);
  });

  test("権限の並び順だけの違いでは出し直さない", () => {
    expect(
      key("1", null, [channel("1", ["embed_links", "send_messages"])]),
    ).toEqual(key("1", null, [channel("1", ["send_messages", "embed_links"])]));
  });

  test("保存値が無い・壊れているときは空にする", () => {
    expect(parseDismissedChannelAlerts('{"a":1,"b":"2"}')).toEqual({ a: 1 });
    for (const raw of [null, "", "{", "{}", "null", '"a"', '["a"]'])
      expect(parseDismissedChannelAlerts(raw)).toEqual({});
  });

  test("直った投稿先の記録だけを除く", () => {
    const alerts = findChannelAlerts(config("1", "2"), [channel("2")]);
    const active = channelAlertKey(alerts[0]);
    const dismissed = { [active]: 100, "polls:2:unknown": 100 };
    const kept = pruneDismissedChannelAlerts(dismissed, alerts, 200);
    expect(kept).toEqual({ [active]: 100 });
    // 除くものが無ければ同じ値を返す (書き戻しを繰り返さない)
    expect(pruneDismissedChannelAlerts(kept, alerts, 200)).toBe(kept);
  });

  test("閉じた記録より古い値での判定では除かない", () => {
    const dismissed = { "notifications:1:unknown": 200 };
    expect(pruneDismissedChannelAlerts(dismissed, [], 200)).toBe(dismissed);
    expect(pruneDismissedChannelAlerts(dismissed, [], 201)).toEqual({});
  });
});

test("設定済みなのに ID が無ければ、伏せられた設定とみなす", () => {
  const hidden = (notification: [boolean, string?], poll: [boolean, string?]) =>
    hasHiddenDestination({
      notification_channel_configured: notification[0],
      notification_channel_id: notification[1] ?? null,
      poll_channel_configured: poll[0],
      poll_channel_id: poll[1] ?? null,
    });
  expect(hidden([true], [false])).toBe(true);
  expect(hidden([true, "1"], [true])).toBe(true);
  expect(hidden([false], [false])).toBe(false);
  expect(hidden([true, "1"], [true, "2"])).toBe(false);
});

describe("案内の文", () => {
  const alerts = [
    ...findChannelAlerts(config("1", "2"), [
      channel("1", ["view_channel", "embed_links"]),
      channel("2", ["send_messages"]),
    ]),
    ...findChannelAlerts(config("1", "2"), []),
  ];

  test("チャンネルと足りない権限を示す", () => {
    expect(describeChannelAlert(alerts[0], "ja")).toEqual({
      title: "予定の通知を投稿できません。",
      detail:
        "#channel-1 で Bot に「チャンネルを見る」「埋め込みリンク」の権限がありません。",
    });
    expect(describeChannelAlert(alerts[1], "en")).toEqual({
      title: "Scheduling polls cannot be posted.",
      detail: "The bot lacks Send Messages in #channel-2.",
    });
  });

  test("一覧に無いチャンネルは削除と言い切らず、ID も出さない", () => {
    for (const alert of alerts.slice(2)) {
      const { title, detail } = describeChannelAlert(alert, "ja");
      expect(title).toContain("確認できません");
      expect(detail).toContain("こともあります");
      expect(title + detail).not.toContain(alert.channelId);
    }
  });

  test("すべて英訳がある", () => {
    expect(alerts).toHaveLength(4);
    for (const alert of alerts) {
      const { title, detail } = describeChannelAlert(alert, "en");
      expect(title + detail).not.toMatch(/[ぁ-んァ-ン一-龯]|\{/);
    }
  });
});
