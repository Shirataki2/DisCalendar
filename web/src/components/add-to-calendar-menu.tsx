"use client";

import { CalendarPlusIcon, DownloadIcon, ExternalLinkIcon } from "lucide-react";
import { useLanguage } from "@/components/language-provider";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { isDiscordActivityHost, publicOrigin } from "@/lib/activity/links";
import {
  type ExportableEvent,
  googleCalendarUrl,
  isMobileUserAgent,
  outlookCalendarUrl,
} from "@/lib/add-to-calendar";

interface Props {
  event: ExportableEvent;
  /**
   * DisCalendar 上でこの予定を開くパス (説明の末尾に入れるリンク)。
   * 詳細からはカレンダー画面、公開共有ページからは共有ページ自身
   * (共有ページの閲覧者は未ログインで、メンバーとは限らない)
   */
  eventPath: string;
  /** 1 件分の ICS のパス (api が認可して返す) */
  icsPath: string;
  /** `icon` は予定の詳細の操作行に並べる、ラベルなしのボタン */
  trigger?: "button" | "icon";
  /** ラベル付きのボタンの大きさ。本文の文字が大きい公開共有ページでは `lg` */
  size?: "sm" | "lg";
}

/**
 * 予定を自分の外部カレンダーに 1 件だけ追加するメニュー (#348)。
 * Google カレンダーと Outlook.com は予定作成画面を新しいタブで開き、.ics は api からダウンロードする。
 * 購読 (フィード #95) ではないので、追加したあとの変更は反映されない。その旨をメニューの中で伝える
 */
export function AddToCalendarMenu({
  event,
  eventPath,
  icsPath,
  trigger = "button",
  size = "sm",
}: Props) {
  const { t } = useLanguage();
  const label = t("自分のカレンダーに追加");
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          trigger === "icon" ? (
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              aria-label={label}
              title={label}
            />
          ) : (
            <Button type="button" variant="outline" size={size} />
          )
        }
      >
        <CalendarPlusIcon aria-hidden />
        {trigger === "button" && label}
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="w-72 max-w-[calc(100vw-1rem)]"
      >
        <AddToCalendarItems
          event={event}
          eventPath={eventPath}
          icsPath={icsPath}
        />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * メニューの中身。開いたときにだけ描画されるので、ここでは `window` (表示中のオリジン) を読んでよい
 * (SSR される公開共有ページでも、閉じている間はサーバーとブラウザの出力が食い違わない)
 */
function AddToCalendarItems({
  event,
  eventPath,
  icsPath,
}: Pick<Props, "event" | "eventPath" | "icsPath">) {
  const { t } = useLanguage();
  const link = `${publicOrigin()}${eventPath}`;
  // Discord の Activity (#350) の iframe には cookie のセッションが届かず、ファイルの保存もできないので、
  // 動かない .ics の項目は出さない (Google / Outlook は Activity のリンク処理がブラウザで開く)
  const canDownload = !isDiscordActivityHost();
  // Outlook は終日予定の終了日の読み方がスマートフォンと PC で違うので、見ている端末に合わせる
  const mobile = isMobileUserAgent(
    navigator.userAgent,
    navigator.maxTouchPoints,
  );
  return (
    <>
      <DropdownMenuItem
        className="min-h-9"
        render={
          <a
            href={googleCalendarUrl(event, link)}
            target="_blank"
            rel="noopener noreferrer"
          />
        }
      >
        <ExternalLinkIcon aria-hidden />
        {t("Google カレンダー")}
      </DropdownMenuItem>
      <DropdownMenuItem
        className="min-h-9"
        render={
          <a
            href={outlookCalendarUrl(event, link, { mobile })}
            target="_blank"
            rel="noopener noreferrer"
          />
        }
      >
        <ExternalLinkIcon aria-hidden />
        Outlook.com
      </DropdownMenuItem>
      {canDownload && (
        // download を付けて、応答がエラーでもページを離れないようにする (ファイル名は api の応答が決める)
        <DropdownMenuItem
          className="min-h-9"
          render={<a href={icsPath} download />}
        >
          <DownloadIcon aria-hidden />
          <span className="flex flex-col">
            {t(".ics をダウンロード")}
            <span className="text-xs text-muted-foreground">
              {t("Apple カレンダーなど")}
            </span>
          </span>
        </DropdownMenuItem>
      )}
      <DropdownMenuSeparator />
      <p className="px-1.5 py-1 text-xs text-muted-foreground">
        {t(
          "いまの内容を 1 回だけ追加します。あとで予定が変更・削除されても、追加したカレンダーには反映されません。",
        )}
      </p>
    </>
  );
}
