"use client";

import Link from "next/link";
import { useLanguage } from "@/components/language-provider";
import { LanguageSwitcher } from "@/components/language-switcher";
import { Logo } from "@/components/logo";
import { SessionLink } from "@/components/session-link";
import { ROUTES } from "@/lib/site";

const NAV_LINKS = [
  { href: ROUTES.docs, label: "使い方" },
  { href: ROUTES.changelog, label: "更新履歴" },
  { href: ROUTES.donation, label: "支援" },
  { href: ROUTES.tos, label: "利用規約" },
  { href: ROUTES.privacy, label: "プライバシーポリシー" },
] as const;

/**
 * 公開ページ (LP / docs / 規約) 共通のヘッダ。配色は app/tokens.css のトークン
 * (data-lp で app/base.css のフォーカスリングなどが効く)
 */
export function SiteHeader() {
  const { t } = useLanguage();
  return (
    <header
      data-lp
      className="sticky top-0 z-(--z-sticky-nav) border-b border-rule bg-paper"
    >
      <div className="mx-auto flex h-16 w-full max-w-(--container) items-center gap-2 px-(--gutter) sm:gap-8">
        <Link
          href="/"
          className="shrink-0 text-ink"
          aria-label={t("DisCalendar ホーム")}
        >
          <Logo className="text-base sm:text-xl" />
        </Link>
        {/* 1024px 未満だとロゴ + 5 項目 + 右の操作が 1 行に収まらず折り返すので、lg から出す (それ未満はフッタに同じリンクがある) */}
        <nav aria-label={t("サイト内リンク")} className="hidden lg:block">
          <ul className="flex items-center gap-6 text-sm text-ink-2">
            {NAV_LINKS.map((link) => (
              <li key={link.href}>
                <Link
                  href={link.href}
                  className="whitespace-nowrap transition-colors duration-(--dur-micro) hover:text-ink active:text-ink-3"
                >
                  {t(link.label)}
                </Link>
              </li>
            ))}
          </ul>
        </nav>
        <div className="ml-auto flex min-w-0 items-center gap-2">
          <LanguageSwitcher className="border-rule-2 bg-paper text-ink focus-visible:outline-focus" />
          <SessionLink className="inline-flex h-11 items-center rounded-pill border border-rule-2 px-4 text-sm whitespace-nowrap text-ink transition-colors duration-(--dur-micro) hover:bg-paper-3 active:bg-paper-2" />
        </div>
      </div>
    </header>
  );
}
