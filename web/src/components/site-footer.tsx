"use client";

import Link from "next/link";
import { useLanguage } from "@/components/language-provider";
import { Logo } from "@/components/logo";
import { GITHUB_URL, ROUTES, SUPPORT_SERVER_URL } from "@/lib/site";
import { USECASE_PAGES, usecasePath } from "@/lib/usecases";

const INTERNAL_LINKS = [
  { href: ROUTES.docs, label: "使い方" },
  { href: ROUTES.changelog, label: "更新履歴" },
  { href: ROUTES.donation, label: "支援" },
  { href: ROUTES.tos, label: "利用規約" },
  { href: ROUTES.privacy, label: "プライバシーポリシー" },
  { href: ROUTES.tokushoho, label: "特定商取引法に基づく表記" },
] as const;

/** 用途別の紹介ページ (#381)。LP からも辿れるが、使い方や規約のページからも行けるようにフッタに並べる */
const USECASE_LINKS = USECASE_PAGES.map((page) => ({
  href: usecasePath(page.slug),
  name: page.name,
}));

const EXTERNAL_LINKS = [
  { href: SUPPORT_SERVER_URL, label: "サポートサーバー" },
  { href: GITHUB_URL, label: "GitHub" },
] as const;

const linkClass =
  "transition-colors duration-(--dur-micro) hover:text-ink active:text-ink-3";

/**
 * 公開ページ (LP / docs / 規約) 共通のフッタ。ワードマークを大きく置き、その下にリンクを並べる。
 * 配色は app/tokens.css のトークン
 */
export function SiteFooter() {
  const { t } = useLanguage();
  return (
    <footer data-lp className="border-t border-rule bg-paper">
      <div className="mx-auto flex w-full max-w-(--container) flex-col gap-10 px-(--gutter) pt-16 pb-10">
        <Logo className="text-[clamp(2.5rem,8vw,6rem)] text-ink" />
        <nav aria-label={t("フッタのリンク")}>
          <ul className="flex flex-wrap gap-x-6 gap-y-3 text-sm text-ink-2">
            {INTERNAL_LINKS.map((link) => (
              <li key={link.href}>
                <Link href={link.href} className={linkClass}>
                  {t(link.label)}
                </Link>
              </li>
            ))}
            {USECASE_LINKS.map((link) => (
              <li key={link.href}>
                <Link href={link.href} className={linkClass}>
                  {t("{name}で使う", { name: t(link.name) })}
                </Link>
              </li>
            ))}
            {EXTERNAL_LINKS.map((link) => (
              <li key={link.href}>
                <a
                  href={link.href}
                  target="_blank"
                  rel="noopener noreferrer"
                  className={linkClass}
                >
                  {t(link.label)}
                </a>
              </li>
            ))}
          </ul>
        </nav>
        <p className="border-t border-rule pt-6 text-sm text-ink-3">
          &copy; 2021 DisCalendar
        </p>
      </div>
    </footer>
  );
}
