"use client";

import { CheckIcon, ChevronsUpDownIcon, SettingsIcon } from "lucide-react";
import Link from "next/link";
import { useState } from "react";
import { ChannelAlertBanner } from "@/components/channel-alert-banner";
import { DonationNotice } from "@/components/donation-notice";
import { EventCalendar } from "@/components/event-calendar";
import { FirstEventGuide } from "@/components/first-event-guide";
import { useLanguage } from "@/components/language-provider";
import { buttonVariants } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { Guild } from "@/lib/api/types";
import { firstChar } from "@/lib/char-count";
import { guildSettingsPath } from "@/lib/guild-settings";
import {
  canEditEvents,
  useGuildConfigQuery,
  useGuildEventSummaryQuery,
  useMyPermissionsQuery,
  useRefreshMyPermissions,
} from "@/lib/query/guild";
import { ROUTES } from "@/lib/site";

interface Props {
  guild: Guild;
  guildChoices: GuildChoice[];
  initialDate?: string;
  initialEventId?: number;
}

export interface GuildChoice {
  id: string;
  name: string;
  iconUrl: string | null;
  accessLabel: string | null;
}

/**
 * ギルドのカレンダー画面 (見出し + カレンダー)。サーバー設定は別ページ (`/dashboard/[id]/settings`)。
 * restricted 設定と自分の権限は TanStack Query のキャッシュから読むので、
 * サーバー設定で保存してから戻ると、カレンダーの編集可否が切り替わっている
 */
export function GuildDashboard({
  guild,
  guildChoices,
  initialDate,
  initialEventId,
}: Props) {
  const { t } = useLanguage();
  const guildId = guild.guild_id;
  const configQuery = useGuildConfigQuery(guildId);
  const permissionsQuery = useMyPermissionsQuery(guildId);
  const refreshPermissions = useRefreshMyPermissions(guildId);
  const eventSummaryQuery = useGuildEventSummaryQuery(guildId);
  // 取得できるまで・失敗したときは出さない (予定があるサーバーに一瞬でも出さないため)
  const showFirstEventGuide = eventSummaryQuery.data?.has_events === false;
  // サーバー設定から「カレンダーに戻る」で同じ日付を開けるよう、表示中の日付を設定ページへ渡す (#440)
  const [displayDate, setDisplayDate] = useState(initialDate);
  const settingsHref = guildSettingsPath(guildId, "", displayDate);

  const canEdit = canEditEvents(
    permissionsQuery.isError ? undefined : permissionsQuery.data,
  );
  // 連携の可否は、取得できていないときだけでなく**取得に失敗したとき**も無効側に倒す (#122)。
  // Bot がサーバーから外れているとこのクエリ自体が 403 になり、TanStack Query は
  // 直前に成功した「権限あり」を持ち続けるため、そのままだと操作できるように見えてしまう
  const discordPermissions = permissionsQuery.isError
    ? undefined
    : permissionsQuery.data;

  return (
    <main className="flex min-h-0 flex-1 flex-col gap-2 p-4">
      <div className="flex shrink-0 flex-wrap items-center justify-end gap-x-3 gap-y-1">
        {configQuery.data?.restricted && !canEdit && (
          <span className="rounded-md border border-brand-border bg-brand-subtle px-3 py-2 text-xs text-muted-foreground">
            {t(
              "このサーバーでは管理権限または指定ロールを持つメンバーが予定を編集できます",
            )}
            <Link
              href={ROUTES.tutorial}
              className="ml-2 inline-block rounded-xs font-medium text-foreground underline underline-offset-4 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              {t("練習用カレンダーで操作を試す")}
            </Link>
          </span>
        )}
        <div className="flex min-w-0 items-center gap-1">
          <GuildSwitcher currentGuildId={guildId} guilds={guildChoices} />
          {/* 別ページへの移動なので、ボタンの見た目のリンクにする */}
          <Link
            href={settingsHref}
            aria-label={t("サーバー設定")}
            title={t("サーバー設定")}
            className={buttonVariants({
              variant: "ghost",
              size: "icon",
              className: "shrink-0",
            })}
          >
            <SettingsIcon />
          </Link>
        </div>
      </div>
      <ChannelAlertBanner guildId={guildId} settingsHref={settingsHref} />
      <EventCalendar
        guildName={guild.name ?? guildId}
        guildId={guildId}
        canEdit={canEdit}
        initialDate={initialDate}
        initialEventId={initialEventId}
        onDisplayDateChange={setDisplayDate}
        // 新規作成の事前通知の初期値はサーバー設定 (#181)。RSC で hydrate 済みなので通常は取れている
        defaultNotifications={configQuery.data?.default_notifications}
        notice={
          showFirstEventGuide
            ? ({ openCreate }) => (
                <FirstEventGuide
                  guildId={guildId}
                  canEdit={canEdit}
                  onCreate={openCreate}
                  settingsHref={settingsHref}
                />
              )
            : // 最初の予定の案内と重ならないよう、出さないときだけ支援のお知らせの候補にする (#371)。
              // 予定の有無を取得できるまでは出さない
              eventSummaryQuery.data?.has_events
              ? () => <DonationNotice />
              : undefined
        }
        // 権限を取得できるまでは無効 (disabled + 案内) 側に倒す
        discordSync={{
          botCreateEvents: discordPermissions?.bot_create_events ?? false,
          canCreateEvents: discordPermissions?.create_events ?? false,
          // Bot の招待し直しやロール付与の直後でも待たずに反映できるようにする (#122)
          onRefresh: () => refreshPermissions.mutateAsync(),
        }}
      />
    </main>
  );
}

function GuildSwitcher({
  currentGuildId,
  guilds,
}: {
  currentGuildId: string;
  guilds: GuildChoice[];
}) {
  const { t } = useLanguage();
  const current = guilds.find((guild) => guild.id === currentGuildId);
  if (!current) return null;

  const content = (
    <>
      <GuildIcon guild={current} className="size-8" />
      <span
        className="min-w-0 truncate text-lg font-semibold"
        title={current.name}
      >
        {current.name}
      </span>
    </>
  );

  if (guilds.length === 1) {
    return (
      <div className="flex min-w-0 items-center gap-3 px-2">{content}</div>
    );
  }

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        aria-label={t("サーバーを切り替え: {name}", { name: current.name })}
        className="flex h-11 min-w-0 max-w-full items-center gap-3 rounded-md px-2 outline-none hover:bg-foreground/10 focus-visible:ring-2 focus-visible:ring-ring"
      >
        {content}
        <ChevronsUpDownIcon
          className="size-4 shrink-0 text-muted-foreground"
          aria-hidden
        />
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="end"
        className="max-h-[min(24rem,var(--available-height))] w-80 max-w-[calc(100dvw-2rem)]"
      >
        <DropdownMenuGroup>
          <DropdownMenuLabel>{t("サーバーを切り替え")}</DropdownMenuLabel>
          {guilds.map((choice) => {
            const selected = choice.id === currentGuildId;
            const itemContent = (
              <>
                <GuildIcon guild={choice} className="size-8" />
                <span className="min-w-0 flex-1">
                  <span
                    className="block truncate font-medium"
                    title={choice.name}
                  >
                    {choice.name}
                  </span>
                  {choice.accessLabel && (
                    <span className="block text-xs text-muted-foreground">
                      {t(choice.accessLabel)}
                    </span>
                  )}
                </span>
                {selected && <CheckIcon className="size-4" aria-hidden />}
              </>
            );
            return selected ? (
              <DropdownMenuItem
                key={choice.id}
                disabled
                aria-current="page"
                className="min-h-11 px-2 py-1.5 opacity-100"
              >
                {itemContent}
              </DropdownMenuItem>
            ) : (
              <DropdownMenuItem
                key={choice.id}
                render={
                  <Link href={`/dashboard/${choice.id}`} prefetch={false} />
                }
                className="min-h-11 px-2 py-1.5"
              >
                {itemContent}
              </DropdownMenuItem>
            );
          })}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function GuildIcon({
  guild,
  className,
}: {
  guild: GuildChoice;
  className: string;
}) {
  return guild.iconUrl ? (
    // biome-ignore lint/performance/noImgElement: Discord CDN のアイコンは最適化不要
    <img
      src={guild.iconUrl}
      alt=""
      className={`${className} shrink-0 rounded-full`}
    />
  ) : (
    <span
      className={`${className} flex shrink-0 items-center justify-center rounded-full bg-foreground/10 font-bold`}
      aria-hidden
    >
      {firstChar(guild.name)}
    </span>
  );
}
