// 文字数の数え方を api (Rust の `chars().count()` = Unicode スカラー値の数) と揃えるためのヘルパー (#462)。
// JavaScript の `String.length` や zod の `.max()`、`<input maxLength>` は UTF-16 のコード単位で数えるので、
// 絵文字などサロゲートペアになる文字を 2 文字と数え、api の上限より手前で弾いてしまう。
// 国旗や肌の色つき・ZWJ で結合した絵文字は api と同じく複数文字と数える (見た目の 1 文字ではない)

/** api と同じ単位 (コードポイント) で数えた文字数 */
export function charLength(value: string | undefined): number {
  return value ? Array.from(value).length : 0;
}
