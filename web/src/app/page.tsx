"use client";

import { ExternalLinkIcon } from "lucide-react";
import Image from "next/image";
import Link from "next/link";
import calendarShot from "@/assets/lp/calendar.png";
import dialogShot from "@/assets/lp/dialog.png";
import settingsShot from "@/assets/lp/settings.png";
import { AdoptionCount } from "@/components/adoption-count";
import { AnnouncementBanner } from "@/components/announcement-banner";
import { useLanguage } from "@/components/language-provider";
import { SessionLink } from "@/components/session-link";
import { SiteFooter } from "@/components/site-footer";
import { SiteHeader } from "@/components/site-header";
import { inviteHref, ROUTES, SUPPORT_SERVER_URL } from "@/lib/site";
import { USECASE_PAGES, usecasePath } from "@/lib/usecases";

// LP (トップページ)。静的生成される (セッションの有無は SessionLink がブラウザ側で判定し、
// Bot の招待 URL は /invite が実行時に解決する)。
// 配色・文字サイズ・余白は app/tokens.css のトークン、土台は app/base.css ([data-lp] の中だけに効く)

/** 中身の幅。使い方・規約ページの器 (max-w-6xl px-4 sm:px-6) と同じ */
const container = "mx-auto w-full max-w-(--container) px-(--gutter)";

const buttonBase =
  "inline-flex h-12 items-center justify-center gap-2 whitespace-nowrap rounded-pill px-7 text-base font-bold transition-colors duration-(--dur-micro)";

/** 塗りのボタンはページに 1 種類だけ (Bot の導入) */
const buttonPrimary = `${buttonBase} bg-signal text-signal-ink hover:bg-signal-hover active:bg-signal-active`;

const buttonSecondary = `${buttonBase} border border-rule-2 text-ink hover:border-ink-3 hover:bg-paper-3 active:bg-paper-2`;

const textLink =
  "font-bold text-ink underline decoration-rule-2 underline-offset-4 transition-colors duration-(--dur-micro) hover:decoration-ink active:text-ink-2";

export default function Home() {
  const { language } = useLanguage();
  return (
    <>
      <SiteHeader />
      {/* 管理コンソールから出すお知らせ (#502)。静的生成のままブラウザで取得する */}
      <AnnouncementBanner />
      <main lang={language} data-lp className="flex-1 bg-paper">
        <Hero />
        <Features />
        <Usecases />
        <Steps />
        <Close />
      </main>
      <SiteFooter />
    </>
  );
}

function Hero() {
  const { t } = useLanguage();
  return (
    <section
      aria-labelledby="hero-heading"
      className="lp-hero py-16 lg:min-h-[calc(100svh-4rem)] lg:py-12"
    >
      <div className="lp-hero-text">
        <h1 id="hero-heading" className="text-display-s">
          {t("サーバーの予定を、ひとつのカレンダーに")}
        </h1>
        <p className="mt-6 max-w-[36ch] text-lead leading-relaxed text-ink-2">
          {t(
            "Discord 用の予定管理 Bot です。予定の作成から通知まで、コマンドはほとんど要りません。",
          )}
        </p>
        <div className="mt-8 flex flex-col gap-3 sm:flex-row">
          <a
            href={inviteHref("lp-hero")}
            target="_blank"
            rel="noopener noreferrer"
            className={buttonPrimary}
          >
            {t("BOT を導入する")}
            <ExternalLinkIcon className="size-4 shrink-0" aria-hidden />
          </a>
          <SessionLink className={buttonSecondary} />
        </div>
        <p className="mt-5 text-sm">
          <Link href={ROUTES.tutorial} className={textLink}>
            {t("ログインせずに操作を試す")}
          </Link>
        </p>
        <AdoptionCount className="mt-10 border-t border-rule pt-6" />
      </div>
      <figure className="lp-hero-visual relative aspect-[2800/1520] overflow-hidden rounded-card border border-rule bg-paper-2 lg:aspect-auto lg:h-[clamp(22rem,66svh,38rem)] lg:rounded-r-none lg:border-r-0">
        <Image
          src={calendarShot}
          alt={t(
            "DisCalendar のカレンダー画面。月表示に色分けされた予定が並んでいる",
          )}
          priority
          fill
          sizes="(min-width: 64rem) 60vw, 100vw"
          className="object-cover object-left-top"
        />
      </figure>
    </section>
  );
}

interface Showcase {
  title: string;
  body: string;
  image: { src: typeof dialogShot; alt: string };
}

/** スクリーンショット付きで見せる機能 (画像と文章を左右に並べ、2 つ目で左右を入れ替える) */
const SHOWCASES: Showcase[] = [
  {
    title: "ブラウザから予定を追加・編集",
    body: "Discord アカウントでログインすると、参加しているサーバーのカレンダーを開けます。日付をクリックして予定を作り、ドラッグで移動。月・週・日の表示を切り替えて、スマホからも操作できます。",
    image: {
      src: dialogShot,
      alt: "予定の編集ダイアログ。「基本」「繰り返し・通知」「添付・共有」のタブと、タイトル・日時・色・場所・説明の入力欄がある",
    },
  },
  {
    title: "編集できる人を制限 (restricted モード)",
    body: "サーバー設定で restricted モードを有効にすると、「管理者」「サーバー管理」「ロールの管理」「メッセージの管理」のいずれかの権限、または編集を許可されたロールを持つメンバーが予定を追加・編集・削除できます。閲覧はメンバー全員ができます。",
    image: {
      src: settingsShot,
      alt: "サーバー設定のページ。左に全般・外部カレンダー・Webhook と API トークン・削除した予定の項目が並び、全般には通知・投稿の言語、編集制限と編集ロール、Discord への通知、今日・今週のまとめ投稿の設定がある",
    },
  },
];

/** 画像の無い機能。帯の上に 2 列で並べる */
const FEATURES = [
  {
    title: "Discord へ自動で通知",
    body: "予定ごとに「30 分前」「1 日前」のような事前通知を最大 10 件まで設定できます。時刻になると Bot がサーバー設定で選んだチャンネルに埋め込みメッセージを投稿するので、リマインドの手間がありません。",
  },
  {
    title: "Discord からも操作できる",
    body: "/create で予定の作成、/list で一覧表示、/init で通知先チャンネルの設定。ブラウザを開かなくても Discord のスラッシュコマンドから同じカレンダーを扱えます。",
  },
] as const;

function Features() {
  const { t } = useLanguage();
  return (
    <section aria-labelledby="features-heading" className="pt-(--section-gap)">
      <div className={container}>
        <h2 id="features-heading" className="text-section">
          {t("できること")}
        </h2>
        <div className="mt-16 flex flex-col gap-(--space-3xl)">
          {SHOWCASES.map((item, index) => {
            const flipped = index % 2 === 1;
            return (
              <article
                key={item.title}
                className="grid items-center gap-10 lg:grid-cols-12 lg:gap-(--gap-columns)"
              >
                <div
                  className={
                    flipped
                      ? "lg:col-span-5 lg:col-start-8 lg:row-start-1"
                      : "lg:col-span-5"
                  }
                >
                  <h3 className="text-title">{t(item.title)}</h3>
                  <p className="mt-4 max-w-[38ch] text-base leading-[1.8] text-ink-2">
                    {t(item.body)}
                  </p>
                </div>
                <figure
                  className={`overflow-hidden rounded-card border border-rule ${
                    flipped
                      ? "lg:col-span-6 lg:col-start-1 lg:row-start-1"
                      : "lg:col-span-6 lg:col-start-7"
                  }`}
                >
                  <Image
                    src={item.image.src}
                    alt={t(item.image.alt)}
                    sizes="(min-width: 72rem) 536px, (min-width: 64rem) 50vw, 100vw"
                    className="h-auto w-full"
                  />
                </figure>
              </article>
            );
          })}
        </div>
      </div>
      <div className="mt-(--section-gap) bg-paper-2 py-(--section-gap-s)">
        <ul className={`${container} grid gap-12 lg:grid-cols-2 lg:gap-0`}>
          {FEATURES.map((feature, index) => (
            <li
              key={feature.title}
              className={
                index === 0
                  ? "lg:pr-(--space-2xl)"
                  : "border-t border-rule pt-12 lg:border-t-0 lg:border-l lg:pt-0 lg:pl-(--space-2xl)"
              }
            >
              <h3 className="text-title">{t(feature.title)}</h3>
              <p className="mt-4 max-w-[40ch] text-base leading-[1.8] text-ink-2">
                {t(feature.body)}
              </p>
            </li>
          ))}
        </ul>
      </div>
    </section>
  );
}

/** 用途別の紹介ページ (#381) への入口。見出しを左に、ページの一覧を右に並べる */
function Usecases() {
  const { t } = useLanguage();
  return (
    <section aria-labelledby="usecases-heading" className="py-(--section-gap)">
      <div
        className={`${container} grid gap-10 lg:grid-cols-12 lg:gap-(--gap-columns)`}
      >
        <div className="lg:col-span-5">
          <h2 id="usecases-heading" className="text-section">
            {t("こんな集まりで")}
          </h2>
          <p className="mt-4 max-w-[32ch] text-base leading-[1.8] text-ink-3">
            {t(
              "予定を合わせることが多いコミュニティでの使い方を紹介しています。",
            )}
          </p>
        </div>
        <ul className="border-t border-rule lg:col-span-7">
          {USECASE_PAGES.map((page) => (
            <li key={page.slug} className="border-b border-rule">
              <Link
                href={usecasePath(page.slug)}
                className="group grid gap-4 py-8 transition-colors duration-(--dur-short) hover:bg-paper-2 active:bg-paper-3 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-end sm:gap-(--gap-columns) sm:px-6"
              >
                <div className="flex min-w-0 flex-col gap-3">
                  <h3 className="text-title">{t(page.name)}</h3>
                  <p className="max-w-[44ch] text-base leading-[1.8] text-ink-2">
                    {t(page.lead)}
                  </p>
                </div>
                <span className="text-sm font-bold whitespace-nowrap text-ink underline decoration-rule-2 underline-offset-4 group-hover:decoration-ink">
                  {t("使い方の例を見る")}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      </div>
    </section>
  );
}

const STEPS = [
  {
    title: "Bot をサーバーに招待する",
    body: "「BOT を導入する」から Discord の画面でサーバーを選んで追加します。サーバーの管理権限が必要です。",
  },
  {
    title: "サーバー設定で通知先を決める",
    body: "Web にログインし、カレンダー右上のサーバー設定で通知先チャンネルを選びます。サーバーのオーナーか「管理者」「サーバー管理」「メッセージの管理」「ロールの管理」のいずれかの権限を持つ人が設定でき、Discord の /init でも変更できます。",
  },
  {
    title: "予定を追加する",
    body: "Discord アカウントでログインし、サーバーを選んでカレンダーを開けば、あとは日付をクリックするだけです。",
  },
] as const;

function Steps() {
  const { t } = useLanguage();
  return (
    <section aria-labelledby="steps-heading" className="pb-(--section-gap-l)">
      <div className={container}>
        <h2 id="steps-heading" className="text-section">
          {t("はじめかた")}
        </h2>
        <ol className="lp-steps mt-16 grid gap-12 md:grid-cols-3 md:gap-(--gap-columns)">
          {STEPS.map((step) => (
            <li key={step.title} className="border-t border-rule pt-8">
              <h3 className="text-title">{t(step.title)}</h3>
              <p className="mt-3 text-base leading-[1.8] text-ink-2">
                {t(step.body)}
              </p>
            </li>
          ))}
        </ol>
        <p className="mt-12 text-base text-ink-3">
          {t("くわしい手順は")}{" "}
          <Link href={ROUTES.docs} className={`mx-1 ${textLink}`}>
            {t("使い方")}
          </Link>
          {t("を参照してください。")}
        </p>
      </div>
    </section>
  );
}

/** ページの締め。もう一度 Bot の導入へ誘い、困ったときの行き先 (サポートサーバー) を添える */
function Close() {
  const { t } = useLanguage();
  return (
    <section
      aria-labelledby="close-heading"
      className="bg-paper-2 py-(--section-gap-s)"
    >
      <div
        className={`${container} grid gap-10 lg:grid-cols-12 lg:items-end lg:gap-(--gap-columns)`}
      >
        <div className="lg:col-span-7">
          <h2 id="close-heading" className="text-section">
            {t("まずは Bot をサーバーに追加してみてください")}
          </h2>
          <p className="mt-6 max-w-[40ch] text-lead leading-relaxed text-ink-2">
            {t(
              "無料で使えます。困ったときはサポートサーバーで質問してください。",
            )}
          </p>
        </div>
        <div className="flex flex-col items-start gap-6 lg:col-span-5 lg:items-end">
          <div className="flex w-full flex-col gap-3 sm:w-auto sm:flex-row">
            <a
              href={inviteHref("lp-footer")}
              target="_blank"
              rel="noopener noreferrer"
              className={buttonPrimary}
            >
              {t("BOT を導入する")}
              <ExternalLinkIcon className="size-4 shrink-0" aria-hidden />
            </a>
            <SessionLink className={buttonSecondary} />
          </div>
          <a
            href={SUPPORT_SERVER_URL}
            target="_blank"
            rel="noopener noreferrer"
            className={textLink}
          >
            {t("サポートサーバーへ参加")}
          </a>
        </div>
      </div>
    </section>
  );
}
