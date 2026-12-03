/**
 * 「すべての予定」(#98) で凡例から隠したサーバーの記憶 (#163)。
 * 表示設定 (#96) と同じく端末ごとに localStorage に保存する (DB には持たない)。
 * 読み書きと購読はクライアント専用の @/hooks/use-hidden-guild-ids に置き、ここには定数と純粋な関数だけを置く
 */

/**
 * 保存先 (localStorage) のキー。値は隠したサーバー ID (Discord の Snowflake。number にせず文字列のまま) の JSON 配列。
 * 表示設定 (discalendar-calendar-settings) とは分け、壊れても互いに巻き込まないようにする
 */
export const HIDDEN_GUILDS_STORAGE_KEY = "discalendar-all-events-hidden-guilds";

/**
 * 保存値を ID の一覧に起こす。手で書き換えられたり壊れていても落ちないよう、
 * 配列以外は空、配列なら空でない文字列の要素だけを (重複を除いて) 拾う
 */
export function parseHiddenGuildIds(raw: string | null): string[] {
  if (raw === null) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];
  const ids = parsed.filter(
    (value): value is string => typeof value === "string" && value !== "",
  );
  return [...new Set(ids)];
}

/** 保存する形 (JSON 配列) にする */
export function serializeHiddenGuildIds(ids: readonly string[]): string {
  return JSON.stringify(ids);
}

/**
 * 保存されている ID のうち、現在の一覧 (Bot 参加済みのサーバー) にあるものだけを残す。
 * Bot が退出した・自分が抜けたサーバーの ID は捨て、保存値が増え続けないようにする
 */
export function pruneHiddenGuildIds(
  hidden: readonly string[],
  available: readonly string[],
): string[] {
  const availableSet = new Set(available);
  return hidden.filter((id) => availableSet.has(id));
}
