// 通知先・日程調整の投稿先のチャンネルに Bot が投稿できないことを、カレンダー画面で管理者に知らせる案内 (#541) の判定。
//
// 通知先は後から使えなくなることがある (チャンネルの削除、Bot の権限の変更)。Bot は送信を諦めてログに残すだけなので、
// 管理者がカレンダーを開いたときに、サーバー設定のチャンネル ID と、投稿できるかを含むチャンネル一覧を突き合わせる。

import type {
  GuildChannel,
  GuildConfig,
  NotificationPermission,
} from "@/lib/api/types";
import {
  channelLabel,
  describeMissingPermissions,
} from "@/lib/channel-permissions";
import { type Language, translate } from "@/lib/i18n";

/** 予定の通知先 / 日程調整の投稿先 */
export type ChannelAlertTarget = "notifications" | "polls";

export interface ChannelAlert {
  target: ChannelAlertTarget;
  channelId: string;
  /**
   * 投稿できないと分かっているチャンネル。null なら一覧に無く、投稿できるか確かめられない。
   * 一覧に無い理由は、削除のほかに、本人に見えないチャンネルと、スレッドやボイスチャンネル (`/init` を実行した
   * 場所が通知先になる) があり、後の 2 つには届いていることがある。区別できないので削除とは言い切らない
   */
  channel: {
    name: string;
    missingPermissions: readonly NotificationPermission[];
  } | null;
}

/**
 * 投稿できない、または確かめられない投稿先。`channels` は取得に成功した一覧を渡す
 * (取得中や失敗したときに空の一覧を渡すと、すべて「確かめられない」になる)。
 * チャンネルの ID は管理権限のある人にだけ返るので、それ以外の人では常に空になる
 */
export function findChannelAlerts(
  config: Pick<GuildConfig, "notification_channel_id" | "poll_channel_id">,
  channels: readonly GuildChannel[],
): ChannelAlert[] {
  const destinations: [ChannelAlertTarget, string | null][] = [
    ["notifications", config.notification_channel_id],
    // 通知先と同じチャンネルなら、通知先の案内だけで足りる
    [
      "polls",
      config.poll_channel_id === config.notification_channel_id
        ? null
        : config.poll_channel_id,
    ],
  ];
  return destinations.flatMap(([target, channelId]): ChannelAlert[] => {
    if (channelId === null) return [];
    const channel = channels.find(({ id }) => id === channelId);
    if (!channel) return [{ target, channelId, channel: null }];
    if (channel.can_post) return [];
    return [
      {
        target,
        channelId,
        channel: {
          name: channel.name,
          missingPermissions: channel.missing_permissions,
        },
      },
    ];
  });
}

/**
 * 設定済みの投稿先の ID が伏せられているか。api は管理権限のない人に、設定済みでも ID を null で返す。
 * 権限が戻った直後は、伏せられた設定がキャッシュに残っていることがあり、未設定と取り違えると
 * 「問題なし」と判定してしまう
 */
export function hasHiddenDestination(
  config: Pick<
    GuildConfig,
    | "notification_channel_id"
    | "notification_channel_configured"
    | "poll_channel_id"
    | "poll_channel_configured"
  >,
): boolean {
  return (
    (config.notification_channel_configured &&
      config.notification_channel_id === null) ||
    (config.poll_channel_configured && config.poll_channel_id === null)
  );
}

/** 閉じた記録のキー。投稿先・チャンネル・足りない権限のどれかが変わると別のキーになり、もう一度表示される */
export function channelAlertKey(alert: ChannelAlert): string {
  const reason = alert.channel
    ? [...alert.channel.missingPermissions].sort().join(",")
    : "unknown";
  return `${alert.target}:${alert.channelId}:${reason}`;
}

/**
 * 案内の文。`title` だけで何が起きているか分かるようにし、狭い画面では `detail` (理由) を折りたためるようにする。
 * 権限の名前はサーバー設定の警告と同じ表記にする
 */
export function describeChannelAlert(
  alert: ChannelAlert,
  language: Language,
): { title: string; detail: string } {
  const polls = alert.target === "polls";
  if (!alert.channel) {
    return {
      title: translate(
        language,
        polls
          ? "日程調整の投稿先を確認できません。"
          : "予定の通知先を確認できません。",
      ),
      detail: translate(
        language,
        polls
          ? "チャンネルが削除されていると、日程調整は投稿されません。自分に見えないチャンネルなら、投稿されていることもあります。"
          : "チャンネルが削除されていると、通知は届きません。スレッドやボイスチャンネル、自分に見えないチャンネルなら、届いていることもあります。",
      ),
    };
  }
  return {
    title: translate(
      language,
      polls ? "日程調整を投稿できません。" : "予定の通知を投稿できません。",
    ),
    detail: translate(
      language,
      "{channel} で Bot に{permissions}の権限がありません。",
      {
        permissions: describeMissingPermissions(
          alert.channel.missingPermissions,
          language,
        ),
        channel: channelLabel(alert.channel),
      },
    ),
  };
}

/** 閉じた記録。キーは {@link channelAlertKey}、値は閉じた日時 (UNIX ミリ秒) */
export type DismissedChannelAlerts = Readonly<Record<string, number>>;

/** 閉じた記録を保存する localStorage のキー。サーバーごと・端末ごとに持つ */
export function dismissedChannelAlertsKey(guildId: string): string {
  return `discalendar-channel-alerts-dismissed:${guildId}`;
}

/** 保存された閉じた記録を読む。無い・壊れているときは空 */
export function parseDismissedChannelAlerts(
  raw: string | null,
): DismissedChannelAlerts {
  try {
    const parsed: unknown = JSON.parse(raw ?? "{}");
    if (typeof parsed !== "object" || parsed === null) return {};
    return Object.fromEntries(
      Object.entries(parsed).filter(([, at]) => typeof at === "number"),
    );
  } catch {
    return {};
  }
}

/**
 * 直った投稿先の記録を除く (また投稿できなくなったときに、閉じた扱いのまま気づけなくなるのを防ぐ)。
 * `checkedAt` は `alerts` の判定に使った値を取得した日時。それより後に閉じた記録は残す。裏に回したタブは古い値を
 * 持ち続けるので、区別しないと、別のタブで閉じたばかりの記録をそのタブが消してしまう。
 * 除くものが無ければ `dismissed` をそのまま返す
 */
export function pruneDismissedChannelAlerts(
  dismissed: DismissedChannelAlerts,
  alerts: readonly ChannelAlert[],
  checkedAt: number,
): DismissedChannelAlerts {
  const active = new Set(alerts.map(channelAlertKey));
  const entries = Object.entries(dismissed);
  const kept = entries.filter(
    ([key, at]) => active.has(key) || at >= checkedAt,
  );
  return kept.length === entries.length ? dismissed : Object.fromEntries(kept);
}
