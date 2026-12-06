// 文字数の数え方を api (Rust の `chars().count()` = Unicode スカラー値の数) と揃えるためのヘルパー (#462)。
// JavaScript の `String.length` や `<input maxLength>` は UTF-16 のコード単位で数えるので、
// 絵文字などサロゲートペアになる文字を 2 文字と数え、api の上限より手前で弾いてしまう

/** api と同じ単位 (コードポイント) で数えた文字数 */
export function charLength(value: string | undefined): number {
  return value ? Array.from(value).length : 0;
}

/** コードポイント単位で `max` 文字までに切り詰める (サロゲートペアを途中で切らない) */
export function truncateChars(value: string, max: number): string {
  if (value.length <= max) return value;
  const chars = Array.from(value);
  return chars.length <= max ? value : chars.slice(0, max).join("");
}

/**
 * `<input>` の onChange 用。`maxLength` 属性は UTF-16 単位で数えるので使わず、
 * 入力値をコードポイント単位で切り詰める。IME の変換中は切らず、確定時 (compositionend) に切る
 */
export function clampInputChars(
  event: { target: { value: string }; nativeEvent: Event },
  max: number,
): string {
  const composing =
    "isComposing" in event.nativeEvent &&
    event.nativeEvent.isComposing === true;
  return composing
    ? event.target.value
    : truncateChars(event.target.value, max);
}
