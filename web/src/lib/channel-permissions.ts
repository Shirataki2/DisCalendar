import type {
  EventChannelPermission,
  GuildChannel,
  NotificationPermission,
} from "@/lib/api/types";
import { type Language, translate } from "@/lib/i18n";

// 通知先チャンネル (#181) と Discord イベント開催チャンネル (#325) の表示用ヘルパ。
// 権限の表示名は Discord の日本語 UI / Bot の `/init` (`bot/src/checks.rs`) と揃える

const PERMISSION_LABELS: Record<
  NotificationPermission | EventChannelPermission,
  string
> = {
  view_channel: "チャンネルを見る",
  send_messages: "メッセージを送信",
  embed_links: "埋め込みリンク",
  connect: "接続",
  create_events: "イベントの作成",
  manage_channels: "チャンネルの管理",
  mute_members: "メンバーをミュート",
  move_members: "メンバーを移動",
};

const KNOWN_EVENT_PERMISSIONS = new Set<string>([
  "view_channel",
  "connect",
  "create_events",
  "manage_channels",
  "mute_members",
  "move_members",
]);

/** 足りない権限を「チャンネルを見る」「埋め込みリンク」のように並べる */
export function describeMissingPermissions(
  permissions: readonly (NotificationPermission | EventChannelPermission)[],
  language: Language = "ja",
): string {
  return permissions
    .map((p) =>
      language === "en"
        ? translate(language, PERMISSION_LABELS[p])
        : `「${PERMISSION_LABELS[p]}」`,
    )
    .join(language === "en" ? ", " : "");
}

/** API エラー文言のカンマ区切り権限リストを人間向け表記に変換する */
export function describePermissionCodes(
  codesCsv: string,
  language: Language = "ja",
): string {
  const perms = codesCsv
    .split(",")
    .map((s) => s.trim())
    .filter((s): s is EventChannelPermission => KNOWN_EVENT_PERMISSIONS.has(s));
  return describeMissingPermissions(perms, language);
}

/** Discord 風の表示名 (`#general`) */
export function channelLabel(channel: Pick<GuildChannel, "name">): string {
  return `#${channel.name}`;
}
