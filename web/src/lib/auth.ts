import { betterAuth } from "better-auth";
import { nextCookies } from "better-auth/next-js";
import {
  activityTrustedOrigins,
  discordActivity,
} from "./activity/auth-plugin";
import { accountIssuerCompatibility } from "./auth-schema.mjs";
import { mcpEnabled } from "./mcp/config";
import { mcpPlugins } from "./mcp/plugins";
import { authPool } from "./mcp/store";
import { placeholderEmail } from "./placeholder-email";
import { ROUTES } from "./site";

export const baseAuthOptions = {
  database: authPool,
  plugins: [accountIssuerCompatibility],
  socialProviders: {
    discord: {
      clientId: process.env.DISCORD_CLIENT_ID as string,
      clientSecret: process.env.DISCORD_CLIENT_SECRET as string,
      // デフォルトの identify, email に追加で指定される。
      // guilds はギルド選択画面でユーザーの所属サーバー一覧を取得するために必要
      scope: ["guilds"],
      // メールアドレスが無いと Better Auth は email_not_found で失敗する。識別には使わないので仮の値で通す (#515)
      mapProfileToUser: (profile: { id: string; email?: string | null }) =>
        profile.email
          ? {}
          : { email: placeholderEmail(profile.id), emailVerified: false },
    },
  },
  // 既定では理由を表示しないトップページ (/?error=...) に戻される。
  // state を読めなかったときなど、signIn の errorCallbackURL が使えない失敗はここに来る
  onAPIError: { errorURL: ROUTES.login },
};

export const auth = betterAuth({
  ...baseAuthOptions,
  // Discord の Activity (#350) は discordsays.com のプロキシ経由で POST する
  trustedOrigins: activityTrustedOrigins(),
  plugins: [
    ...baseAuthOptions.plugins,
    discordActivity(),
    ...(mcpEnabled() ? mcpPlugins() : []),
    nextCookies(),
  ],
});

export type Session = typeof auth.$Infer.Session;
