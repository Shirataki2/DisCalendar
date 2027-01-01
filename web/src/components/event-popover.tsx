"use client";

import type { Popover as PopoverPrimitive } from "@base-ui/react/popover";
import {
  AlarmClockIcon,
  ArrowRightIcon,
  BellIcon,
  CopyIcon,
  HistoryIcon,
  LinkIcon,
  MapPinIcon,
  PencilIcon,
  RadioIcon,
  Trash2Icon,
  Volume2Icon,
} from "lucide-react";
import Link from "next/link";
import { type ReactNode, useState } from "react";
import { AddToCalendarMenu } from "@/components/add-to-calendar-menu";
import { CopyLinkResult, useCopyLink } from "@/components/copy-link";
import { EventAttachments } from "@/components/event-attachments";
import { EventAuthors } from "@/components/event-authors";
import { EventDescription } from "@/components/event-description";
import { EventHistoryDialog } from "@/components/event-history-dialog";
import { useLanguage } from "@/components/language-provider";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent } from "@/components/ui/popover";
import { useLastValue } from "@/hooks/use-last-value";
import {
  type ExportableEvent,
  eventIcsPath,
  eventPagePath,
} from "@/lib/add-to-calendar";
import type { ApiEvent } from "@/lib/api/types";
import {
  describeEventRange,
  describeNotification,
  notificationsInFiringOrder,
} from "@/lib/calendar-events";
import { firstChar } from "@/lib/char-count";
import { readableTextColor } from "@/lib/color";
import { locationUrl } from "@/lib/event-location";
import { useGuildEventChannelsQuery } from "@/lib/query/guild";
import { describeRecurrence } from "@/lib/recurrence";

/** ポップオーバーを寄せる先。要素そのもののほか、位置だけを持つ仮想要素も渡せる */
export type PopoverAnchor = NonNullable<
  PopoverPrimitive.Positioner.Props["anchor"]
>;

interface Props {
  guidance?: ReactNode;
  /** null なら閉じている */
  event: ApiEvent | null;
  anchor: PopoverAnchor | null;
  canEdit: boolean;
  resolveAuthors?: boolean;
  allowAttachments?: boolean;
  /** 変更履歴 (#165) を開けるか。通常の API で読めない予定 (管理コンソール・チュートリアル) では false */
  allowHistory?: boolean;
  /**
   * 「自分のカレンダーに追加」(#348) と「リンクをコピー」(#542) を出すか。.ics はメンバー向けの API が返し、
   * リンク先もメンバー向けのカレンダー画面なので、どちらも使えない予定 (管理コンソール・チュートリアル) では false
   */
  allowMemberLinks?: boolean;
  /** ヘッダの色。横断カレンダー (#98) ではサーバーの色で塗る (省略時は予定の色) */
  color?: string;
  /** 横断カレンダー (#98) で出すサーバーの行と、そのサーバーのカレンダーへのリンク */
  guild?: {
    name: string;
    iconUrl: string | null;
    href: string;
  };
  /** 編集の操作。canEdit のときだけ使う (閲覧専用の呼び出し側は渡さなくてよい) */
  onEdit?: (event: ApiEvent) => void;
  onDuplicate?: (event: ApiEvent) => void;
  onDelete?: (event: ApiEvent) => void;
  onClose: () => void;
}

/** 予定をクリックしたときの概要ポップオーバー (旧 SimpleEdit.vue 相当) */
export function EventPopover({
  guidance,
  event,
  anchor,
  canEdit,
  resolveAuthors = true,
  allowAttachments = true,
  allowHistory = true,
  allowMemberLinks = true,
  color,
  guild,
  onEdit,
  onDuplicate,
  onDelete,
  onClose,
}: Props) {
  const { t, language } = useLanguage();
  // 閉じるアニメーションの間も直前の内容を出しておく
  const shown = useLastValue(event);
  const shownAnchor = useLastValue(anchor);
  const shownColor = useLastValue(color ?? null);
  const shownGuild = useLastValue(guild ?? null);
  // 履歴ダイアログはポップオーバーを閉じてから開くので、ポップオーバーの外に置いて対象を別に持つ
  const [historyTarget, setHistoryTarget] = useState<{
    guildId: string;
    eventId: number;
  } | null>(null);
  const shownHistoryTarget = useLastValue(historyTarget);
  const discordChannelId = shown?.discord_scheduled_event_channel_id ?? null;
  const eventChannels = useGuildEventChannelsQuery(
    shown?.guild_id ?? "",
    event !== null && allowAttachments && discordChannelId !== null,
  );
  if (!shown) return null;
  const discordChannel = discordChannelId
    ? eventChannels.data?.find((c) => c.id === discordChannelId)
    : undefined;
  const isStageChannel =
    shown.discord_scheduled_event_entity_type === "stage" ||
    discordChannel?.kind === "stage";
  const showActions = canEdit && !!onEdit && !!onDuplicate && !!onDelete;
  const openHistory = () => {
    setHistoryTarget({ guildId: shown.guild_id, eventId: shown.id });
    onClose();
  };
  const headerColor = shownColor ?? shown.color;
  const addToCalendar = allowMemberLinks && (
    <AddToCalendarMenu
      event={exportableEvent(shown)}
      eventPath={eventPagePath(shown)}
      icsPath={eventIcsPath(shown.guild_id, shown.id)}
      trigger={showActions ? "icon" : "button"}
    />
  );

  const notifications = shown.notifications.length
    ? notificationsInFiringOrder(shown.notifications)
        .map((notification) => describeNotification(notification, language))
        .join(t("・"))
    : "-";

  return (
    <>
      <Popover
        open={event !== null}
        onOpenChange={(open) => {
          if (!open) onClose();
        }}
      >
        <PopoverContent
          anchor={shownAnchor}
          side="right"
          align="start"
          sideOffset={8}
          // 幅 320px 未満の端末でも画面からはみ出さないようにする (#14)
          className="w-80 max-w-[calc(100vw-1rem)] max-h-[calc(100dvh-2rem)] gap-0 overflow-y-auto p-0"
        >
          <div
            className="px-4 py-2.5 font-semibold"
            style={{
              backgroundColor: headerColor,
              color: readableTextColor(headerColor),
            }}
          >
            {shown.name}
          </div>
          <div className="flex flex-col gap-1.5 px-4 py-3">
            {shown.recurrence && (
              <p className="text-sm">
                {describeRecurrence(shown.recurrence.rule, language)}
                {shown.recurrence.is_exception ? t("（この回は個別変更）") : ""}
              </p>
            )}
            <div className="flex items-center gap-2">
              <AlarmClockIcon className="size-4 shrink-0 text-muted-foreground" />
              <span>{describeEventRange(shown, language)}</span>
            </div>
            {discordChannelId ? (
              <div className="flex items-start gap-2">
                {isStageChannel ? (
                  <RadioIcon
                    className="mt-0.5 size-4 shrink-0 text-muted-foreground"
                    aria-hidden
                  />
                ) : (
                  <Volume2Icon
                    className="mt-0.5 size-4 shrink-0 text-muted-foreground"
                    aria-hidden
                  />
                )}
                <a
                  href={`https://discord.com/channels/${shown.guild_id}/${discordChannelId}`}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="min-w-0 break-words text-primary underline underline-offset-4"
                >
                  {discordChannel
                    ? discordChannel.name
                    : isStageChannel
                      ? t("ステージチャンネル")
                      : t("ボイスチャンネル")}
                </a>
              </div>
            ) : (
              (shown.discord_scheduled_event_entity_type === "voice" ||
                shown.discord_scheduled_event_entity_type === "stage") && (
                <div className="flex items-start gap-2 text-muted-foreground">
                  {isStageChannel ? (
                    <RadioIcon className="mt-0.5 size-4 shrink-0" aria-hidden />
                  ) : (
                    <Volume2Icon
                      className="mt-0.5 size-4 shrink-0"
                      aria-hidden
                    />
                  )}
                  <span>
                    {isStageChannel
                      ? t("ステージチャンネル")
                      : t("ボイスチャンネル")}
                  </span>
                </div>
              )
            )}
            {shown.location && (
              <div className="flex items-start gap-2">
                <MapPinIcon className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
                {locationUrl(shown.location) ? (
                  <a
                    href={shown.location}
                    target="_blank"
                    rel="noopener noreferrer"
                    className="min-w-0 break-all text-primary underline underline-offset-4"
                  >
                    {shown.location}
                  </a>
                ) : (
                  <span className="min-w-0 break-words">{shown.location}</span>
                )}
              </div>
            )}
            <div className="flex items-center gap-2">
              <BellIcon className="size-4 shrink-0 text-muted-foreground" />
              <span>{notifications}</span>
            </div>
            {shownGuild && (
              <div className="flex items-center gap-2">
                {shownGuild.iconUrl ? (
                  // biome-ignore lint/performance/noImgElement: Discord CDN のアイコンは最適化不要
                  <img
                    src={shownGuild.iconUrl}
                    alt=""
                    className="size-4 shrink-0 rounded-full"
                  />
                ) : (
                  <span className="flex size-4 shrink-0 items-center justify-center rounded-full bg-foreground/10 text-[0.6rem] font-bold">
                    {firstChar(shownGuild.name)}
                  </span>
                )}
                <span className="truncate">{shownGuild.name}</span>
              </div>
            )}
            <EventAuthors
              event={shown}
              active={event !== null}
              resolveMembers={resolveAuthors}
            />
            {/* 編集できる人には下の操作行にアイコンで出し、狭い画面で概要の高さを増やさない */}
            {!showActions && (allowMemberLinks || allowHistory) && (
              // 下の EventAttachments と key が重ならないようにする
              <WithCopyLink key={`links-${shown.id}`} event={shown}>
                {(copyLink) => (
                  <div className="flex flex-wrap items-center gap-1">
                    {addToCalendar}
                    {allowMemberLinks && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className="text-muted-foreground"
                        title={t("リンクをコピー (サーバーのメンバー向け)")}
                        onClick={copyLink}
                      >
                        <LinkIcon />
                        {t("リンクをコピー")}
                      </Button>
                    )}
                    {allowHistory && (
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className={
                          allowMemberLinks
                            ? "text-muted-foreground"
                            : "-ml-2 text-muted-foreground"
                        }
                        onClick={openHistory}
                      >
                        <HistoryIcon />
                        {t("変更履歴")}
                      </Button>
                    )}
                  </div>
                )}
              </WithCopyLink>
            )}
            {allowAttachments && (
              <EventAttachments
                key={shown.id}
                guildId={shown.guild_id}
                eventId={shown.id}
                active={event !== null}
              />
            )}
            {shown.description && (
              <EventDescription className="mt-1 max-h-40 overflow-y-auto text-xs text-muted-foreground">
                {shown.description}
              </EventDescription>
            )}
          </div>
          {guidance && <div className="px-3 pb-3">{guidance}</div>}
          {shownGuild && (
            <div className="border-t px-2 py-1.5">
              <Link
                href={shownGuild.href}
                className="flex items-center gap-1.5 rounded-md px-2 py-1 text-sm hover:bg-foreground/10"
              >
                {t("このサーバーのカレンダーを開く")}
                <ArrowRightIcon className="size-4" aria-hidden />
              </Link>
            </div>
          )}
          {showActions && onEdit && onDuplicate && onDelete && (
            <div className="border-t px-2 py-1.5">
              <WithCopyLink
                key={`links-${shown.id}`}
                event={shown}
                resultClassName="px-2"
              >
                {(copyLink) => (
                  // 狭い画面 (320px) の英語表示では 1 行に収まらないので、右側のまとまりごと折り返す (#348)
                  <div className="flex flex-wrap items-center justify-between gap-y-1">
                    <div className="flex items-center">
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={() => onEdit(shown)}
                      >
                        <PencilIcon />

                        {t("編集")}
                      </Button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={() => onDuplicate(shown)}
                      >
                        <CopyIcon />

                        {t("複製")}
                      </Button>
                    </div>
                    <div className="ml-auto flex items-center">
                      {addToCalendar}
                      {allowMemberLinks && (
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t("リンクをコピー")}
                          title={t("リンクをコピー (サーバーのメンバー向け)")}
                          onClick={copyLink}
                        >
                          <LinkIcon />
                        </Button>
                      )}
                      {allowHistory && (
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon-sm"
                          aria-label={t("変更履歴")}
                          title={t("変更履歴")}
                          onClick={openHistory}
                        >
                          <HistoryIcon />
                        </Button>
                      )}
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        className="text-destructive hover:text-destructive"
                        onClick={() => onDelete(shown)}
                      >
                        <Trash2Icon />

                        {t("削除")}
                      </Button>
                    </div>
                  </div>
                )}
              </WithCopyLink>
            </div>
          )}
        </PopoverContent>
      </Popover>
      {shownHistoryTarget && (
        <EventHistoryDialog
          guildId={shownHistoryTarget.guildId}
          eventId={shownHistoryTarget.eventId}
          open={historyTarget !== null}
          onOpenChange={(open) => {
            if (!open) setHistoryTarget(null);
          }}
        />
      )}
    </>
  );
}

/**
 * 操作の行と、その上に出す「リンクをコピー」(#542) の結果。
 * 結果は詳細を閉じるか別の予定に移ったら消したいので、EventPopover (閉じている間も残る) ではなくここで持つ
 */
function WithCopyLink({
  event,
  resultClassName,
  children,
}: {
  event: ApiEvent;
  /** 結果の左端を、周りの文字に揃えるための余白 */
  resultClassName?: string;
  children: (copyLink: () => void) => ReactNode;
}) {
  const { t } = useLanguage();
  const path = eventPagePath(event);
  const { result, copy } = useCopyLink(path);
  return (
    <div>
      <CopyLinkResult
        path={path}
        result={result}
        className={resultClassName}
        note={t(
          "開けるのはサーバーのメンバーだけです。誰でも見られる「共有リンク」とは別のものです。",
        )}
      />
      {children(() => void copy())}
    </div>
  );
}

/**
 * 外部カレンダーへ渡す項目 (#348)。場所が無く Discord のチャンネルで開催する予定は、api の .ics と同じく
 * チャンネルの URL を場所にする。閲覧できないチャンネルの ID は api が伏せて返すので、ここには届かない
 */
function exportableEvent(event: ApiEvent): ExportableEvent {
  const channelId = event.discord_scheduled_event_channel_id;
  return {
    name: event.name,
    description: event.description,
    location:
      event.location ||
      (channelId
        ? `https://discord.com/channels/${event.guild_id}/${channelId}`
        : null),
    is_all_day: event.is_all_day,
    start_at: event.start_at,
    end_at: event.end_at,
  };
}
