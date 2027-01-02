"use client";

import { useQueryClient } from "@tanstack/react-query";
import { BellIcon } from "lucide-react";
import Link from "next/link";
import { type MouseEvent, useContext, useRef, useState } from "react";
import { useLanguage } from "@/components/language-provider";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTitle,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  Sheet,
  SheetContent,
  SheetTitle,
  SheetTrigger,
} from "@/components/ui/sheet";
import { useMediaQuery } from "@/hooks/use-media-query";
import { CalendarEventOpenerContext } from "@/hooks/use-open-calendar-event";
import { describeApiError } from "@/lib/api";
import type { UserNotification } from "@/lib/api/types";
import { queryKeys } from "@/lib/query/keys";
import {
  useReadNotifications,
  useUnreadNotificationCount,
  useUserNotifications,
} from "@/lib/query/user-notifications";
import {
  describeNotification,
  formatElapsed,
  notificationEventPath,
  notificationPollPath,
  unreadBadge,
} from "@/lib/user-notifications";
import { cn } from "@/lib/utils";

/** Tailwind の sm 未満 (スマホ) では、ポップオーバーではなくシートで出す */
const MOBILE_QUERY = "(max-width: 39.99rem)";

/**
 * 自分宛てのお知らせ (ヘッダーの 🔔、#526)。サーバーをまたいで、特定の 1 人に関わる出来事だけを出す。
 * 全利用者向けのお知らせ (AnnouncementBanner) と、予定の時刻に届くプッシュ通知とは別のもの。
 * 開いただけでは既読にせず、行を押すか「すべて既読にする」で既読にする
 */
export function NotificationCenter() {
  const { t } = useLanguage();
  const mobile = useMediaQuery(MOBILE_QUERY);
  const [open, setOpen] = useState(false);
  const unread = useUnreadNotificationCount();
  const count = unread.data?.count ?? 0;
  // パネルを閉じても既読の処理を続けられるよう、開閉で消えないここで持つ
  const read = useReadNotifications();
  // 予定を開くために閉じたときは、続けて出る予定の詳細からフォーカスを奪わないよう、🔔 へ戻さない
  const leaving = useRef(false);

  const handleOpenChange = (next: boolean) => {
    leaving.current = false;
    setOpen(next);
    if (!next) return;
    read.reset();
    void unread.refetch();
  };

  const title = t("自分宛てのお知らせ");
  const trigger = (
    <Button
      type="button"
      variant="ghost"
      size="icon-lg"
      aria-label={
        count > 0 ? t("自分宛てのお知らせ (未読 {count} 件)", { count }) : title
      }
      title={title}
      className="relative ml-auto"
    >
      <BellIcon className="size-5" />
      {count > 0 && (
        <span
          aria-hidden
          data-slot="unread-badge"
          className="absolute top-0 right-0 min-w-4 rounded-full bg-red-600 px-1 text-center text-[0.625rem] leading-4 font-bold text-white tabular-nums"
        >
          {unreadBadge(count)}
        </span>
      )}
    </Button>
  );
  const panel = (
    <NotificationPanel
      unreadCount={count}
      read={read}
      onLeave={() => {
        leaving.current = true;
        setOpen(false);
      }}
    />
  );
  const finalFocus = () => !leaving.current;

  if (mobile) {
    return (
      <Sheet open={open} onOpenChange={handleOpenChange}>
        <SheetTrigger render={trigger} />
        <SheetContent
          side="right"
          finalFocus={finalFocus}
          className="gap-0 data-[side=right]:w-[min(24rem,calc(100vw-2rem))]"
        >
          {/* 右上の閉じるボタンと重ならない高さにする */}
          <SheetTitle className="flex h-13 shrink-0 items-center px-4">
            {title}
          </SheetTitle>
          {panel}
        </SheetContent>
      </Sheet>
    );
  }
  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger render={trigger} />
      <PopoverContent
        align="end"
        finalFocus={finalFocus}
        className="max-h-[min(36rem,var(--available-height))] w-96 gap-0 p-0"
      >
        <PopoverTitle className="px-4 pt-3 pb-1">{title}</PopoverTitle>
        {panel}
      </PopoverContent>
    </Popover>
  );
}

/** 一覧。開いている間だけマウントされるので、閉じている間は取得しない */
function NotificationPanel({
  unreadCount,
  read,
  onLeave,
}: {
  unreadCount: number;
  read: ReturnType<typeof useReadNotifications>;
  /** 予定を開くとき。パネルを閉じる */
  onLeave: () => void;
}) {
  const { t, language } = useLanguage();
  const list = useUserNotifications();
  // 経過時間の基準。描画のたびに動かさず、開いたときの時刻で揃える
  const [now] = useState(() => Date.now());

  if (list.isPending) {
    return (
      <p role="status" className="px-4 py-6 text-sm text-muted-foreground">
        {t("読み込み中…")}
      </p>
    );
  }
  const notifications =
    list.data?.pages.flatMap((page) => page.notifications) ?? [];
  // 画面に出ている最新の ID。これより後に届いた、まだ見ていないものは「すべて既読」でも未読のまま残る
  const newest = notifications[0]?.id;
  const hasUnread =
    unreadCount > 0 || notifications.some(({ read_at }) => read_at === null);

  return (
    <>
      {newest !== undefined && (
        <div className="flex shrink-0 justify-end border-b border-border px-2 pb-1">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            // 押すと無効になる。フォーカスの行き場を失わないよう、無効の間もフォーカスは残す
            focusableWhenDisabled
            disabled={!hasUnread || read.isPending}
            onClick={() => read.mutate({ up_to: newest })}
            className="aria-disabled:opacity-50"
          >
            {t("すべて既読にする")}
          </Button>
        </div>
      )}
      {read.isError && (
        <p role="alert" className="px-4 py-2 text-sm text-destructive">
          {t("既読にできませんでした:")}{" "}
          {describeApiError(read.error, language)}
        </p>
      )}
      {list.isError && (
        <div
          role="alert"
          className="flex flex-col items-start gap-2 px-4 py-3 text-sm"
        >
          <p className="text-destructive">
            {t("お知らせを取得できませんでした:")}{" "}
            {describeApiError(list.error, language)}
          </p>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() =>
              void (list.isFetchNextPageError
                ? list.fetchNextPage()
                : list.refetch())
            }
          >
            {t("再試行")}
          </Button>
        </div>
      )}
      {notifications.length > 0 ? (
        <ul
          aria-label={t("自分宛てのお知らせ")}
          className="min-h-0 overflow-y-auto overscroll-contain p-1"
        >
          {notifications.map((notification) => (
            <li key={notification.id}>
              <NotificationRow
                notification={notification}
                now={now}
                onRead={() => read.mutate({ ids: [notification.id] })}
                onLeave={onLeave}
              />
            </li>
          ))}
          {list.hasNextPage && (
            <li className="p-1">
              <Button
                type="button"
                variant="outline"
                focusableWhenDisabled
                disabled={list.isFetchingNextPage}
                onClick={() => void list.fetchNextPage()}
                className="min-h-11 w-full aria-disabled:opacity-50"
              >
                {list.isFetchingNextPage ? t("読み込み中…") : t("さらに表示")}
              </Button>
            </li>
          )}
        </ul>
      ) : (
        list.isSuccess && (
          <div className="flex flex-col gap-1 px-4 py-6 text-sm">
            <p>{t("お知らせはまだありません。")}</p>
            <p className="text-muted-foreground">
              {t(
                "回答した日程調整の日時が決まったときや、作成した日程調整が締切を過ぎたときに、ここに届きます。",
              )}
            </p>
          </div>
        )
      )}
    </>
  );
}

const ROW_CLASS =
  "flex min-h-11 w-full items-start gap-2.5 rounded-lg px-2 py-2.5 text-left text-sm outline-none focus-visible:ring-3 focus-visible:ring-ring/50";

function NotificationRow({
  notification,
  now,
  onRead,
  onLeave,
}: {
  notification: UserNotification;
  now: number;
  onRead: () => void;
  onLeave: () => void;
}) {
  const { t, language } = useLanguage();
  const client = useQueryClient();
  const openerRef = useContext(CalendarEventOpenerContext);
  const { guild_id: guildId, event, poll } = notification;
  const unread = notification.read_at === null;
  const text = describeNotification(notification, language);

  const content = (
    <>
      <span
        aria-hidden
        className={cn(
          "mt-1.5 size-2 shrink-0 rounded-full",
          unread && "bg-brand",
        )}
      />
      <span className="flex min-w-0 flex-1 flex-col gap-0.5">
        {unread && <span className="sr-only">{t("未読")}</span>}
        <span className={cn("break-words", unread && "font-semibold")}>
          {text.title}
        </span>
        {text.details.map((detail) => (
          <span key={detail} className="break-words tabular-nums">
            {detail}
          </span>
        ))}
        {text.missing && (
          <span className="text-muted-foreground">{text.missing}</span>
        )}
        <span className="flex gap-2 text-xs text-muted-foreground">
          <span className="min-w-0 truncate">
            {notification.guild_name ?? guildId}
          </span>
          <time dateTime={notification.created_at} className="shrink-0">
            {formatElapsed(notification.created_at, now, language)}
          </time>
        </span>
      </span>
    </>
  );

  const href = event
    ? notificationEventPath(guildId, event)
    : poll
      ? notificationPollPath(guildId, poll.id)
      : null;
  // 開けるものが無いお知らせはリンクにせず、押すと既読になるだけにする
  if (!href) {
    return (
      <button
        type="button"
        aria-disabled={!unread}
        onClick={() => {
          if (unread) onRead();
        }}
        className={cn(
          ROW_CLASS,
          unread ? "hover:bg-foreground/10" : "cursor-default",
        )}
      >
        {content}
      </button>
    );
  }

  const handleClick = (click: MouseEvent) => {
    if (unread) onRead();
    // お知らせは画面の外の出来事で届くので、手元に残っている内容は古いことがある
    void client.invalidateQueries({
      queryKey: event
        ? queryKeys.events.all(guildId)
        : queryKeys.polls.all(guildId),
    });
    // 新しいタブで開く操作では、いまの画面を変えない
    if (click.metaKey || click.ctrlKey || click.shiftKey || click.altKey)
      return;
    onLeave();
    if (!event) return;
    const opener = openerRef?.current;
    if (opener?.guildId !== guildId) return;
    // 同じサーバーのカレンダーを開いているときは URL を変えても詳細が開かないので、その場で開く
    click.preventDefault();
    opener.open(event);
  };
  return (
    <Link
      href={href}
      // 開くたびに行の数だけページを先読みしない
      prefetch={false}
      onClick={handleClick}
      className={cn(ROW_CLASS, "hover:bg-foreground/10")}
    >
      {content}
    </Link>
  );
}
