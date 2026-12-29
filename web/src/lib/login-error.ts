/**
 * Better Auth がログインの失敗時に `/login?error=<コード>` で渡すコードを、利用者向けの案内 (日本語の原文) にする。
 * コードの一覧は better-auth の oauth2/errors.mjs と state.mjs にある。
 */
export function loginErrorMessage(code: string): string {
  switch (code) {
    case "access_denied":
      return "Discordの認可画面でキャンセルされました。ログインするには、もう一度ボタンを押して許可してください。";
    case "state_mismatch":
    case "state_not_found":
    case "state_invalid":
      return "ログインの途中で時間が経ちすぎたか、別のブラウザに切り替わった可能性があります。もう一度お試しください。続く場合は、アプリ内の画面ではなくSafariやChromeなどのブラウザで開き直してください。";
    case "account_not_linked":
      return "同じメールアドレスで、別のDiscordアカウントがすでに登録されています。以前使っていたDiscordアカウントでログインするか、サポートサーバーで知らせてください。";
    default:
      return "時間をおいてもう一度お試しください。続く場合は、下のエラーコードを添えてサポートサーバーで知らせてください。";
  }
}

/** URL の error を画面に出せる形にする。想定外の文字列 (任意の文章など) はそのまま表示しない */
export function loginErrorCode(
  value: string | string[] | undefined,
): string | undefined {
  if (value === undefined) return undefined;
  return typeof value === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(value)
    ? value
    : "unknown";
}
