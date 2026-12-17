"use client";

import { useQuery } from "@tanstack/react-query";
import {
  ExternalLinkIcon,
  InfoIcon,
  TriangleAlertIcon,
  WrenchIcon,
  XIcon,
} from "lucide-react";
import Link from "next/link";
import { useEffect, useState } from "react";
import { useLanguage } from "@/components/language-provider";
import {
  ANNOUNCEMENT_KIND_LABELS,
  announcementBody,
  dismissAnnouncement,
  isInternalAnnouncementLink,
  nextAnnouncementChange,
  readDismissed,
  visibleAnnouncements,
} from "@/lib/announcements";
import { api } from "@/lib/api";
import type { AnnouncementKind, PublicAnnouncement } from "@/lib/api/types";
import { queryKeys } from "@/lib/query/keys";
import { cn } from "@/lib/utils";

/**
 * 開いたままの画面で公開・編集・手動の終了を拾う再取得の間隔 (api は 60 秒のブラウザキャッシュを許す)。
 * 全利用者の開いている画面から呼ばれるので短くしすぎない。決まった終了日時はタイマーで別に取り下げる
 */
const REFETCH_INTERVAL_MS = 5 * 60 * 1000;

/** setTimeout に渡せる上限 (約 24.8 日)。それより先の終了日時は、届いた時点でもう一度待ち直す */
const MAX_TIMEOUT_MS = 2 ** 31 - 1;

const KIND_STYLES: Record<
  AnnouncementKind,
  { className: string; icon: typeof InfoIcon }
> = {
  info: {
    className:
      "border-sky-200 bg-sky-50 text-sky-950 dark:border-sky-900 dark:bg-sky-950 dark:text-sky-50",
    icon: InfoIcon,
  },
  maintenance: {
    className:
      "border-amber-200 bg-amber-50 text-amber-950 dark:border-amber-900 dark:bg-amber-950 dark:text-amber-50",
    icon: WrenchIcon,
  },
  incident: {
    className:
      "border-red-200 bg-red-50 text-red-950 dark:border-red-900 dark:bg-red-950 dark:text-red-50",
    icon: TriangleAlertIcon,
  },
};

/**
 * 管理コンソールから出す利用者向けのお知らせ (#502)。ダッシュボードと LP の上部に置く。
 *
 * お知らせは api の `GET /announcements` から取る (ログイン不要。取れなければ何も出さない)。
 * 閉じた記録は lib/announcements.ts のとおり端末の localStorage に `id:revision` で持つ。
 * localStorage はサーバーで読めないので、閉じたはずのお知らせが一瞬出ないよう hydration の後に読み、
 * それまでは何も出さない
 */
export function AnnouncementBanner({ className }: { className?: string }) {
  const [dismissed, setDismissed] = useState<string[] | null>(null);
  useEffect(() => {
    setDismissed(readDismissed());
  }, []);

  const { data } = useQuery({
    queryKey: queryKeys.announcements,
    queryFn: ({ signal }) => api.announcements.active(signal),
    staleTime: 60 * 1000,
    refetchInterval: REFETCH_INTERVAL_MS,
    // お知らせは無くても困らないので、失敗しても再試行で api に負荷をかけない
    retry: false,
  });

  // 表示中のお知らせが終了日時 (や取得済みで未開始のものの開始日時) を迎えたら判定し直す。
  // 再取得 (5 分おき) を待たず、api に届かない間も終わったお知らせを出し続けないようにする
  const [, setTick] = useState(0);
  useEffect(() => {
    if (!data) return;
    const now = Date.now();
    const next = nextAnnouncementChange(data, now);
    if (next === null) return;
    const timer = setTimeout(
      () => setTick((tick) => tick + 1),
      Math.min(next - now + 100, MAX_TIMEOUT_MS),
    );
    return () => clearTimeout(timer);
  });

  if (!data || dismissed === null) return null;
  const items = visibleAnnouncements(data, dismissed, Date.now());
  if (items.length === 0) return null;

  return (
    <div className={cn("flex shrink-0 flex-col", className)}>
      {items.map((announcement) => (
        <AnnouncementItem
          key={announcement.id}
          announcement={announcement}
          onDismiss={() =>
            setDismissed((current) =>
              dismissAnnouncement(announcement, current ?? []),
            )
          }
        />
      ))}
    </div>
  );
}

function AnnouncementItem({
  announcement,
  onDismiss,
}: {
  announcement: PublicAnnouncement;
  onDismiss: () => void;
}) {
  const { t, language } = useLanguage();
  const { className, icon: Icon } = KIND_STYLES[announcement.kind];
  const body = announcementBody(announcement, language);
  const label = t(ANNOUNCEMENT_KIND_LABELS[announcement.kind]);
  const link = announcement.link_url;
  const linkClass =
    "inline-flex items-center gap-1 whitespace-nowrap rounded-xs font-medium underline underline-offset-4 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-current";

  return (
    <section
      aria-label={label}
      // 障害・メンテナンスは読み上げでも気づけるよう status として扱う (割り込みはしない)
      role={announcement.kind === "info" ? undefined : "status"}
      className={cn("border-b text-sm", className)}
    >
      <div className="mx-auto flex w-full max-w-6xl items-start gap-2 px-3 py-2 sm:px-4">
        <Icon className="mt-0.5 size-4 shrink-0" aria-hidden />
        <p className="min-w-0 flex-1 leading-relaxed">
          <span className="mr-2 font-bold">{label}</span>
          <span lang={body.lang} className="break-words">
            {body.text}
          </span>
          {link && (
            <>
              {" "}
              {isInternalAnnouncementLink(link) ? (
                <Link href={link} className={linkClass}>
                  {t("詳しく見る")}
                </Link>
              ) : (
                <a
                  href={link}
                  target="_blank"
                  rel="noopener noreferrer"
                  className={linkClass}
                >
                  {t("詳しく見る")}
                  <ExternalLinkIcon className="size-3" aria-hidden />
                  <span className="sr-only">{t("(新しいタブで開く)")}</span>
                </a>
              )}
            </>
          )}
        </p>
        {announcement.dismissible && (
          <button
            type="button"
            aria-label={t("このお知らせを閉じる")}
            title={t("閉じる")}
            onClick={onDismiss}
            className="-my-1 -mr-1 inline-flex size-8 shrink-0 items-center justify-center rounded-md outline-none transition-colors hover:bg-black/5 focus-visible:outline-2 focus-visible:outline-current dark:hover:bg-white/10"
          >
            <XIcon className="size-4" aria-hidden />
          </button>
        )}
      </div>
    </section>
  );
}
