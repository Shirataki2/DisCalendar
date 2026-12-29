"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { use, useEffect } from "react";
import { useLanguage } from "@/components/language-provider";
import { authClient } from "@/lib/auth-client";
import { loginErrorCode, loginErrorMessage } from "@/lib/login-error";
import { dashboardReturnPath, loginUrl } from "@/lib/login-redirect";
import { ROUTES, SUPPORT_SERVER_URL } from "@/lib/site";

const LINK_CLASS =
  "text-indigo-300 underline underline-offset-4 transition-colors hover:text-indigo-200";

export default function LoginPage({ searchParams }: PageProps<"/login">) {
  const { t } = useLanguage();
  const router = useRouter();
  const { data: session } = authClient.useSession();
  const params = use(searchParams);
  const returnTo = dashboardReturnPath(
    typeof params.returnTo === "string" ? params.returnTo : null,
  );
  const error = loginErrorCode(params.error);

  // 認可からの戻りが二重に届くと、ログインできているのに 2 回目が state_mismatch になる。その場合は先へ進める
  const alreadySignedIn = error !== undefined && !!session;
  useEffect(() => {
    if (alreadySignedIn) router.replace(returnTo);
  }, [alreadySignedIn, returnTo, router]);

  const signIn = () => {
    authClient.signIn.social({
      provider: "discord",
      callbackURL: returnTo,
      // 失敗したときも、もとの戻り先を保ったままこの画面に戻す
      errorCallbackURL: loginUrl(returnTo),
    });
  };

  return (
    <main className="flex flex-1 flex-col items-center justify-center gap-8 p-8">
      {/* ロゴはヘッダに出ているので、見出しはこの画面が何かを示す「ログイン」にする */}
      <div className="flex flex-col items-center gap-3 text-center">
        <h1 className="text-2xl font-bold tracking-wide">{t("ログイン")}</h1>
        <p className="text-sm text-neutral-300">
          {t(
            "Discordアカウントでログインして、サーバーのカレンダーを管理できます。",
          )}
        </p>
      </div>
      {error && !alreadySignedIn && (
        <div
          role="alert"
          className="flex max-w-md flex-col gap-2 rounded-md border border-red-400/40 bg-red-900/30 px-4 py-3 text-sm leading-6 text-red-100"
        >
          <p className="font-semibold">{t("ログインできませんでした")}</p>
          <p>{t(loginErrorMessage(error))}</p>
          <p className="text-xs text-red-200">
            {t("エラーコード:")} <code>{error}</code>
            {" / "}
            <a
              href={SUPPORT_SERVER_URL}
              target="_blank"
              rel="noreferrer"
              className="underline underline-offset-4"
            >
              {t("サポートサーバー")}
            </a>
          </p>
        </div>
      )}
      <div className="flex flex-col items-center gap-5">
        <button
          type="button"
          onClick={signIn}
          className="rounded-full bg-[#5865F2] px-10 py-3 text-sm font-semibold tracking-wide transition-colors hover:bg-[#4752c4]"
        >
          {t("Discordでログイン")}
        </button>
        <p className="max-w-xs text-center text-xs leading-6 text-neutral-400">
          {t("ログインすると、")}
          <Link href={ROUTES.tos} className={LINK_CLASS}>
            {t("利用規約")}
          </Link>

          {t("と")}
          <Link href={ROUTES.privacy} className={LINK_CLASS}>
            {t("プライバシーポリシー")}
          </Link>

          {t("に同意したものとみなします。")}
        </p>
      </div>
    </main>
  );
}
