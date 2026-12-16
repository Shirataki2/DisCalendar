// 利用者向けのお知らせ (#502) の表示条件と、管理コンソールの入力の変換。
//
// お知らせは api の `GET /announcements` (ログイン不要、60 秒のブラウザキャッシュ) から取り、
// ダッシュボードと LP の上部にバナーで出す。閉じた記録はログイン前の LP でも使えるよう端末の localStorage に持ち、
// サーバーには送らない (端末をまたいでは消えない)。記録は `id:revision` の組で、管理者が編集時に
// 「閉じた人にも出し直す」を選ぶと revision が増えるので、閉じた人にももう一度表示される。

import type { AnnouncementKind, PublicAnnouncement } from "@/lib/api/types";
import type { Language } from "@/lib/i18n";

const DISMISSED_KEY = "discalendar-dismissed-announcements";

/** 閉じた記録を残す件数。古いものから捨てる (お知らせは月に数件なので、捨てる頃には終わっている) */
export const DISMISSED_MAX = 50;

/** 閉じた記録のキー。本文を出し直す編集で revision が変わると別のキーになる */
export function dismissalKey(
  announcement: Pick<PublicAnnouncement, "id" | "revision">,
): string {
  return `${announcement.id}:${announcement.revision}`;
}

/** 閉じたお知らせのキー。保存が使えない・壊れているときは空 */
export function readDismissed(
  storage: Storage | undefined = safeStorage(),
): string[] {
  if (!storage) return [];
  try {
    const parsed: unknown = JSON.parse(storage.getItem(DISMISSED_KEY) ?? "[]");
    return Array.isArray(parsed)
      ? parsed.filter((key): key is string => typeof key === "string")
      : [];
  } catch {
    return [];
  }
}

/**
 * 閉じたことを記録し、記録後のキーの一覧を返す。`current` は画面が持っている閉じた記録で、保存した記録と合わせて積む
 * (保存できない環境ではストレージを読み直しても前に閉じたものが無いので、続けて閉じると先に閉じたものが戻ってしまうため)
 */
export function dismissAnnouncement(
  announcement: Pick<PublicAnnouncement, "id" | "revision">,
  current: readonly string[],
  storage: Storage | undefined = safeStorage(),
): string[] {
  const key = dismissalKey(announcement);
  const known = [...new Set([...readDismissed(storage), ...current])];
  const next = [...known.filter((k) => k !== key), key].slice(-DISMISSED_MAX);
  try {
    storage?.setItem(DISMISSED_KEY, JSON.stringify(next));
  } catch {
    // プライベートブラウズなどで保存できない。このページの表示だけ閉じる
  }
  return next;
}

/** 表示期間中か (`starts_at <= now < ends_at`)。api のキャッシュ中に終了日時を過ぎたものを出さないために使う */
export function isAnnouncementActive(
  announcement: Pick<PublicAnnouncement, "starts_at" | "ends_at">,
  now: number,
): boolean {
  const start = Date.parse(announcement.starts_at);
  if (!(start <= now)) return false;
  if (announcement.ends_at === null) return true;
  return now < Date.parse(announcement.ends_at);
}

/** `now` より後で最初に表示の有無が変わる時刻 (開始・終了日時のうち最も近いもの)。無ければ null */
export function nextAnnouncementChange(
  announcements: readonly Pick<PublicAnnouncement, "starts_at" | "ends_at">[],
  now: number,
): number | null {
  let next: number | null = null;
  for (const announcement of announcements) {
    for (const value of [announcement.starts_at, announcement.ends_at]) {
      if (value === null) continue;
      const at = Date.parse(value);
      if (at > now && (next === null || at < next)) next = at;
    }
  }
  return next;
}

/** バナーに出すお知らせ。閉じられないお知らせは閉じた記録があっても出す */
export function visibleAnnouncements(
  announcements: readonly PublicAnnouncement[],
  dismissed: readonly string[],
  now: number,
): PublicAnnouncement[] {
  const closed = new Set(dismissed);
  return announcements.filter(
    (announcement) =>
      isAnnouncementActive(announcement, now) &&
      !(announcement.dismissible && closed.has(dismissalKey(announcement))),
  );
}

/** 表示言語に合わせた本文。英語の本文が無ければ日本語のまま (`lang="ja"` で読み上げさせる) */
export function announcementBody(
  announcement: Pick<PublicAnnouncement, "body" | "body_en">,
  language: Language,
): { text: string; lang: Language } {
  if (language === "en" && announcement.body_en) {
    return { text: announcement.body_en, lang: "en" };
  }
  return { text: announcement.body, lang: "ja" };
}

/** 種類ごとのラベル (英訳は messages.ts) */
export const ANNOUNCEMENT_KIND_LABELS: Record<AnnouncementKind, string> = {
  info: "お知らせ",
  maintenance: "メンテナンス",
  incident: "障害",
};

export type AnnouncementStatus = "scheduled" | "active" | "ended";

/** 管理コンソールの一覧の区分 (予約中 / 公開中 / 終了済み) */
export function announcementStatus(
  announcement: Pick<PublicAnnouncement, "starts_at" | "ends_at">,
  now: number,
): AnnouncementStatus {
  if (
    announcement.ends_at !== null &&
    Date.parse(announcement.ends_at) <= now
  ) {
    return "ended";
  }
  return Date.parse(announcement.starts_at) <= now ? "active" : "scheduled";
}

/**
 * バナーのリンクに使えるか (api の `announcements::is_allowed_link` と同じ条件)。
 * http(s) の URL か、サイト内の絶対パスだけ。`//example.com` のようなスキーム相対 URL は外部に飛ぶので拒否する
 */
export function isAllowedAnnouncementLink(value: string): boolean {
  if (/\s/.test(value)) return false;
  if (value.startsWith("/")) {
    return !value.startsWith("//") && !value.startsWith("/\\");
  }
  try {
    const url = new URL(value);
    return (
      (url.protocol === "http:" || url.protocol === "https:") &&
      url.hostname !== ""
    );
  } catch {
    return false;
  }
}

/** サイト内のパスか (next/link で開く。外部 URL は新しいタブで開く) */
export function isInternalAnnouncementLink(value: string): boolean {
  return value.startsWith("/");
}

const JST_OFFSET_MS = 9 * 60 * 60 * 1000;

/**
 * UTC の ISO 8601 を `<input type="datetime-local">` 用の JST の値 (`2026-12-20T03:00`) にする。
 * ブラウザのタイムゾーンに関係なく JST で入力させるため、Date の地方時は使わない
 */
export function isoToJstInput(iso: string): string {
  const ms = Date.parse(iso);
  if (Number.isNaN(ms)) return "";
  return new Date(ms + JST_OFFSET_MS).toISOString().slice(0, 16);
}

/** `<input type="datetime-local">` の JST の値を api に送る RFC 3339 (`+09:00` 付き) にする。形式が違えば null */
export function jstInputToIso(value: string): string | null {
  const match = value.match(/^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2})(:\d{2})?$/);
  if (!match) return null;
  const iso = `${match[1]}${match[2] ?? ":00"}+09:00`;
  return Number.isNaN(Date.parse(iso)) ? null : iso;
}

function safeStorage(): Storage | undefined {
  try {
    return typeof window === "undefined" ? undefined : window.localStorage;
  } catch {
    // アクセス自体が例外になる環境 (Cookie をブロックしている Safari など)
    return undefined;
  }
}
