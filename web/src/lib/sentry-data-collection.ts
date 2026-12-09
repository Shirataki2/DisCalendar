// Sentry に送る付随データの範囲 (#17)。サーバー・Edge・ブラウザの 3 つの Sentry.init で共有する。
// SDK v11 で `sendDefaultPii` が廃止されて `dataCollection` に置き換わり、既定値が「ユーザー情報 (IP アドレスを含む)・
// cookie・ヘッダー・リクエスト / レスポンスの本文・クエリ文字列・ローカル変数をすべて集める」に変わった。
// プライバシーポリシー「不具合 (エラー) の記録」では個人を識別しうる情報を送らないと説明しているので、
// v10 の `sendDefaultPii: false` 相当になるよう明示的に止める
import type * as Sentry from "@sentry/nextjs";

type DataCollection = NonNullable<
  NonNullable<Parameters<typeof Sentry.init>[0]>["dataCollection"]
>;

export const SENTRY_DATA_COLLECTION = {
  userInfo: false,
  cookies: false,
  httpHeaders: false,
  httpBodies: [],
  urlQueryParams: false,
  // スタックフレームのローカル変数 (フォームの入力値や予定の内容を含みうる)。v10 では既定で送っていなかった
  stackFrameVariables: false,
  // DB クエリのパラメータや結果 (トレースは無効だが、将来有効にしても予定の内容が載らないように)
  databaseQueryData: false,
} satisfies DataCollection;
