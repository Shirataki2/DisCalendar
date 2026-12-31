// 予定を自分のカレンダーに 1 件だけ追加する (#348)。
// Google カレンダーと Outlook.com は、各サービスの予定作成画面を開く URL をここで組み立てる。
// .ics は api が返す (認可と公開範囲を api に寄せる。`api/src/routes/event_ics.rs`)。
//
// 日時は「タイムゾーンなしの JST」なので、+09:00 として UTC に直して渡す。カレンダーの表示
// (lib/calendar-events.ts) のように端末のローカル時刻として読むと、日本以外の端末で予定の時刻がずれる。
//
// どちらのサービスも URL の形式を公式には文書化していない。形式は 2026-12 時点の公開情報
// (add-event-to-calendar-docs と、add-to-calendar-button v3.8.0 の実装) に合わせてある

import { API_PREFIX } from "@/lib/api/client";

/** 外部カレンダーへ渡す項目。API の予定 (ApiEvent) と公開共有の予定 (SharedEvent) の共通部分 */
export interface ExportableEvent {
  name: string;
  description: string | null;
  /** 場所。URL の項目 (#167) もここに入る */
  location: string | null;
  is_all_day: boolean;
  /** タイムゾーンなしの JST (`YYYY-MM-DDTHH:MM:SS`) */
  start_at: string;
  end_at: string;
}

/**
 * 組み立てる URL の最大文字数。超える分は説明から切り詰め、予定へのリンクは必ず残す。
 *
 * 説明は 1000 文字まで入り、日本語は URL エンコードで 1 文字が 9 文字になるので、そのままだと 1 万文字近くになる。
 * 先に効くのは Google の未ログイン時の上限: ログイン画面へ転送されるときに元の URL が戻り先として 2 回、
 * エンコードし直されて入り (約 3.3 倍)、転送後が約 16,400 文字を超えると 400 になる。2026-12 の実測では、
 * 日本語だけの説明で元の URL が 4,620 文字なら通り、4,980 文字で失敗した。その手前に余裕を持って収める
 * (Outlook.com は約 31,000 文字まで通るという報告があり、こちらの上限には掛からない)
 */
export const MAX_CALENDAR_URL_LENGTH = 4000;

/** 切り詰めたことを示す末尾の記号 */
const ELLIPSIS = "…";

const JST_OFFSET_MS = 9 * 60 * 60 * 1000;
const DAY_MS = 24 * 60 * 60 * 1000;

const pad = (value: number, length = 2) => String(value).padStart(length, "0");

/**
 * API の日時 (タイムゾーンなしの JST) が指す瞬間。端末のタイムゾーンは使わない
 * (`new Date("2026-08-22T10:00:00")` は端末のローカル時刻として読まれてしまう)
 */
export function jstToInstant(value: string): Date {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})(?::(\d{2}))?/.exec(
    value,
  );
  if (!match) throw new Error(`invalid datetime: ${value}`);
  const [year, month, day, hour, minute, second] = match
    .slice(1)
    .map((part) => Number(part ?? 0));
  return new Date(
    Date.UTC(year, month - 1, day, hour, minute, second) - JST_OFFSET_MS,
  );
}

/** 期間を UTC の瞬間にする。終了が開始より前の予定は長さ 0 として扱う (api の ICS が DTEND を省くのと同じ) */
function timedRange(event: ExportableEvent): { start: Date; end: Date } {
  const start = jstToInstant(event.start_at);
  const end = jstToInstant(event.end_at);
  return { start, end: end.getTime() > start.getTime() ? end : start };
}

/**
 * 終日予定の期間を日付だけで返す (`Date` は UTC の 0:00 に置いた入れ物で、タイムゾーンは関わらない)。
 * API の `end_at` は終了日そのもの (含む)。外部カレンダーに渡す終了日は排他的なので、`endExclusive` は
 * その翌日になる (iCal フィードの DTEND と同じ。1 日だけの予定は開始日の翌日)
 */
function allDayRange(event: ExportableEvent): {
  start: Date;
  endInclusive: Date;
  endExclusive: Date;
} {
  const dateOf = (value: string) => {
    const match = /^(\d{4})-(\d{2})-(\d{2})/.exec(value);
    if (!match) throw new Error(`invalid date: ${value}`);
    return Date.UTC(Number(match[1]), Number(match[2]) - 1, Number(match[3]));
  };
  const start = dateOf(event.start_at);
  const endInclusive = Math.max(start, dateOf(event.end_at));
  return {
    start: new Date(start),
    endInclusive: new Date(endInclusive),
    endExclusive: new Date(endInclusive + DAY_MS),
  };
}

/** `YYYYMMDD` (Google の終日) */
const compactDate = (date: Date) =>
  `${pad(date.getUTCFullYear(), 4)}${pad(date.getUTCMonth() + 1)}${pad(date.getUTCDate())}`;

/** `YYYYMMDDTHHMMSSZ` (Google の時刻指定) */
const compactUtc = (date: Date) =>
  `${compactDate(date)}T${pad(date.getUTCHours())}${pad(date.getUTCMinutes())}${pad(date.getUTCSeconds())}Z`;

/** `YYYY-MM-DD` (Outlook の終日) */
const isoDate = (date: Date) =>
  `${pad(date.getUTCFullYear(), 4)}-${pad(date.getUTCMonth() + 1)}-${pad(date.getUTCDate())}`;

/** `YYYY-MM-DDTHH:MM:SSZ` (Outlook の時刻指定) */
const isoUtc = (date: Date) =>
  `${isoDate(date)}T${pad(date.getUTCHours())}:${pad(date.getUTCMinutes())}:${pad(date.getUTCSeconds())}Z`;

/**
 * 予定作成画面の説明欄に入れる本文。Google の `details` も Outlook の `body` も HTML として解釈されるので、
 * 記号をエスケープし (しないと Discord の `<https://…>` のような山括弧の中身がタグとして消える)、改行は `<br>` にする。
 * 末尾は DisCalendar 上の予定へのリンクの行 (api の ICS と同じ `DisCalendar: <URL>`)。説明が無ければリンクだけ
 */
function composeBody(description: string, link: string): string {
  const linkLine = `DisCalendar: ${link}`;
  const text = description ? `${description}\n\n${linkLine}` : linkLine;
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/\r\n?|\n/g, "<br>");
}

/** 先頭から `count` 文字 (サロゲートペアを割らない) を残し、切ったら末尾に「…」を付ける */
function truncate(chars: string[], count: number): string {
  if (count >= chars.length) return chars.join("");
  if (count <= 0) return "";
  return `${chars.slice(0, count).join("").trimEnd()}${ELLIPSIS}`;
}

/** `build(n)` が上限に収まる最大の n (0〜max)。n が増えるほど長くなる前提の二分探索 */
function longestFitting(max: number, build: (count: number) => string): number {
  let low = 0;
  let high = max;
  while (low < high) {
    const middle = Math.ceil((low + high) / 2);
    if (build(middle).length <= MAX_CALENDAR_URL_LENGTH) low = middle;
    else high = middle - 1;
  }
  return low;
}

/**
 * URL が上限に収まるように説明 (それでも収まらなければ場所) を切り詰めて組み立てる。
 * タイトル (32 文字まで)・日時・予定へのリンクは切らない
 */
function buildWithinLimit(
  event: ExportableEvent,
  build: (fields: { description: string; location: string }) => string,
): string {
  const description = Array.from(event.description?.trim() ?? "");
  const location = Array.from(event.location?.trim() ?? "");
  const withDescription = (count: number) =>
    build({
      description: truncate(description, count),
      location: location.join(""),
    });
  const full = withDescription(description.length);
  if (full.length <= MAX_CALENDAR_URL_LENGTH) return full;
  const kept = longestFitting(description.length, withDescription);
  const shortened = withDescription(kept);
  if (shortened.length <= MAX_CALENDAR_URL_LENGTH) return shortened;
  // 場所は 200 文字までなので、説明を全部落とせば収まる (最長でも約 3,100 文字)。
  // ここから先は、上限を超える場所が保存されていても URL を壊さないための保険
  const withLocation = (count: number) =>
    build({ description: "", location: truncate(location, count) });
  return withLocation(longestFitting(location.length, withLocation));
}

/** `key=value` を & で繋ぐ。空白は %20 にする (+ を空白として読まないサービスがある) */
function query(params: Array<[string, string]>): string {
  return params
    .filter(([, value]) => value !== "")
    .map(([key, value]) => `${key}=${encodeURIComponent(value)}`)
    .join("&");
}

/**
 * Google カレンダーの予定作成画面を開く URL。`link` は説明の末尾に入れる DisCalendar 上の予定の URL。
 * 時刻指定は UTC (開始・終了の両方に `Z` を付けたときだけ UTC として読まれる)、終日は日付だけで渡す (終了日は排他的)。
 * 入口は端末を選ばない `render` にする (`/calendar/r/eventedit` は Android で作成画面に入らない報告がある)
 */
export function googleCalendarUrl(
  event: ExportableEvent,
  link: string,
): string {
  let dates: string;
  if (event.is_all_day) {
    const { start, endExclusive } = allDayRange(event);
    dates = `${compactDate(start)}/${compactDate(endExclusive)}`;
  } else {
    const { start, end } = timedRange(event);
    dates = `${compactUtc(start)}/${compactUtc(end)}`;
  }
  return buildWithinLimit(
    event,
    ({ description, location }) =>
      `https://calendar.google.com/calendar/render?${query([
        ["action", "TEMPLATE"],
        ["text", event.name],
        ["dates", dates],
        ["details", composeBody(description, link)],
        ["location", location],
      ])}`,
  );
}

/**
 * Outlook.com (個人用の Microsoft アカウント) の予定作成画面を開く URL。
 * 職場・学校のアカウント (Microsoft 365) はドメインが別で、移行中のドメインもあり動作を確かめられていないので
 * 対象にしない (.ics を使ってもらう)。
 *
 * - パスは PC・スマートフォンの両方で動く `deeplink/compose` (`action/compose` はスマートフォンで動かない報告がある)。
 *   `path` と `rru=addevent` は必須
 * - 時刻指定は UTC (`Z` が無いと閲覧者のタイムゾーンで読まれる)。終日は `allday=true` と日付だけ
 * - 終日の終了日は排他的 (最終日の翌日)。ただしスマートフォンでは包括的に読まれる不具合があるとして、
 *   add-to-calendar-button は最終日そのものを渡している。同じ扱いにするので、`mobile` には閲覧中の端末を渡す
 */
export function outlookCalendarUrl(
  event: ExportableEvent,
  link: string,
  { mobile = false }: { mobile?: boolean } = {},
): string {
  let startdt: string;
  let enddt: string;
  if (event.is_all_day) {
    const { start, endInclusive, endExclusive } = allDayRange(event);
    startdt = isoDate(start);
    enddt = isoDate(mobile ? endInclusive : endExclusive);
  } else {
    const { start, end } = timedRange(event);
    startdt = isoUtc(start);
    enddt = isoUtc(end);
  }
  return buildWithinLimit(
    event,
    ({ description, location }) =>
      `https://outlook.live.com/calendar/0/deeplink/compose?${query([
        ["path", "/calendar/action/compose"],
        ["rru", "addevent"],
        ["startdt", startdt],
        ["enddt", enddt],
        ["allday", event.is_all_day ? "true" : ""],
        ["subject", event.name],
        ["body", composeBody(description, link)],
        ["location", location],
      ])}`,
  );
}

/**
 * スマートフォン・タブレットのブラウザか (`outlookCalendarUrl` の終日の扱いを決める)。
 * 判定は、終日の扱いの根拠にした add-to-calendar-button と同じにしてある (Android と iOS / iPadOS)
 */
export function isMobileUserAgent(
  userAgent: string,
  maxTouchPoints = 0,
): boolean {
  return (
    /Android|iPhone|iPad|iPod/i.test(userAgent) ||
    // iPadOS の Safari は Mac の UA を名乗るので、タッチ対応の Mac として見分ける
    (/Macintosh/i.test(userAgent) && maxTouchPoints > 1)
  );
}

/** メンバー向けの 1 件分の ICS (api の `GET /events/{guild_id}/{event_id}/ics`)。セッション cookie で認可される */
export function eventIcsPath(guildId: string, eventId: number): string {
  return `${API_PREFIX}/events/${guildId}/${eventId}/ics`;
}

/** 共有リンクの 1 件分の ICS (api の `GET /share/{token}/ics`)。認証なし */
export function sharedEventIcsPath(token: string): string {
  return `${API_PREFIX}/share/${token}/ics`;
}

/** カレンダー画面でその予定を開くパス (横断カレンダーの「このサーバーのカレンダーを開く」と同じ形) */
export function eventPagePath(event: {
  guild_id: string;
  id: number;
  start_at: string;
}): string {
  return `/dashboard/${event.guild_id}?${new URLSearchParams({
    date: event.start_at.slice(0, 10),
    event: String(event.id),
  })}`;
}

/** 公開共有ページのパス */
export function sharePagePath(token: string): string {
  return `/share/${token}`;
}
