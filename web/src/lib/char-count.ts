// 文字数の数え方を api (Rust の `chars().count()` = Unicode スカラー値の数) と揃えるためのヘルパー (#462)。
// JavaScript の `String.length` や zod の `.max()`、`<input maxLength>` は UTF-16 のコード単位で数えるので、
// 絵文字などサロゲートペアになる文字を 2 文字と数え、api の上限より手前で弾いてしまう。
// 国旗や肌の色つき・ZWJ で結合した絵文字は api と同じく複数文字と数える (見た目の 1 文字ではない)

/** api と同じ単位 (コードポイント) で数えた文字数 */
export function charLength(value: string | undefined): number {
  return value ? Array.from(value).length : 0;
}

// アバターの頭文字は表示だけに使うので、数え方 (コードポイント) ではなく見た目の 1 文字
// (書記素クラスタ) で取る (#476)。`slice(0, 1)` は UTF-16 の 1 コード単位しか取らず、
// 絵文字で始まる名前ではサロゲートペアの片割れだけが残って文字化け (U+FFFD) する。
// 国旗や ZWJ で結合した絵文字も 1 文字として取り出す
const graphemeSegmenter =
  typeof Intl !== "undefined" && "Segmenter" in Intl
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : undefined;

/** 名前の頭文字 (見た目の 1 文字)。空文字なら空文字を返す */
export function firstChar(value: string): string {
  if (!value) return "";
  if (graphemeSegmenter) {
    const [first] = graphemeSegmenter.segment(value);
    return first?.segment ?? "";
  }
  return Array.from(value)[0] ?? "";
}
