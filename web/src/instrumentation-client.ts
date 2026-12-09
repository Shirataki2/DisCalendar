// ブラウザ側のエラー収集 (#17)。React の hydration より前に一度だけ実行される。
// DSN は next build 時に焼き込まれる (web/Dockerfile の ARG NEXT_PUBLIC_SENTRY_DSN)。
// 未設定なら Sentry は無効で何も送らない (ローカル開発・CI・E2E)
import * as Sentry from "@sentry/nextjs";
import { SENTRY_DATA_COLLECTION } from "@/lib/sentry-data-collection";
import { SITE_URL } from "@/lib/site";

// Sentry 上の environment タグ。web はビルドが staging / 本番でドメインごとに分かれている (#87) ので、
// 焼き込まれた SITE_URL から導出する (サーバー側の SENTRY_ENVIRONMENT に相当する値をブラウザは持てない)
function sentryEnvironment(): string {
  const host = new URL(SITE_URL).hostname;
  if (host === "discalendar.app") return "production";
  if (host.startsWith("staging.")) return "staging";
  return "development";
}

Sentry.init({
  // DSN を渡さずにビルドすると空文字が焼き込まれるので、未設定として扱えるよう undefined に寄せる
  dsn: process.env.NEXT_PUBLIC_SENTRY_DSN || undefined,
  environment: sentryEnvironment(),
  // 使うのはエラー収集だけ。パフォーマンス計測・Session Replay は無効にして無料枠を errors 以外で
  // 消費しない (Logs は SDK v11 から Sentry.logger やログ用 integration を使ったときだけ送られる)
  tracesSampleRate: 0,
  // IP アドレスや cookie などの個人を識別しうる情報は送らない (SDK v11 の既定では送るので、
  // プライバシーポリシー「不具合 (エラー) の記録」の説明と揃えるために止める。詳細は sentry-data-collection.ts)
  dataCollection: SENTRY_DATA_COLLECTION,
});

// App Router のページ遷移をパンくずとして記録する (エラー時に直前の遷移が分かる)
export const onRouterTransitionStart = Sentry.captureRouterTransitionStart;
