"use client";

import Calendar, {
  type CalendarRef,
  type DatesSetInfo,
  type EventClickInfo,
} from "@fullcalendar/react";
import {
  type RefObject,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  datesSetToRange,
  useCalendarBase,
  useCalendarToolbarElements,
  useLocalizedCalendarOptions,
} from "@/components/calendar-base";
import { CalendarLegendChip } from "@/components/calendar-legend-chip";
import { EventPopover, type PopoverAnchor } from "@/components/event-popover";
import { useLanguage } from "@/components/language-provider";
import { useCalendarShortcuts } from "@/hooks/use-calendar-shortcuts";
import { useHiddenGuildIds } from "@/hooks/use-hidden-guild-ids";
import { describeApiError } from "@/lib/api";
import { sourceOf, toCalendarEvent } from "@/lib/calendar-events";
import { assignGuildColors } from "@/lib/guild-colors";
import { type EventRange, useJoinedEventsQuery } from "@/lib/query/events";
import { cn } from "@/lib/utils";

/** 横断カレンダーに載せるサーバー (Bot 参加済み)。並び順で色を割り当てる */
export interface JoinedGuildSummary {
  id: string;
  name: string;
  iconUrl: string | null;
}

interface Props {
  guilds: JoinedGuildSummary[];
}

interface PopoverState {
  eventId: number;
  anchor: PopoverAnchor;
}

/**
 * 凡例のうち、折り畳んだ 1 行に収まらずに隠れているチップの数。
 * サーバーが多い利用者やスマホ幅でも凡例がカレンダーの高さを食い潰さないよう、凡例は既定で 1 行に
 * 折り畳み、あふれた分は「他 N サーバーを表示」で開く。何件あふれるかは幅と名前の長さで変わるので、
 * 描画後に実際の位置で数える (行の下端より下から始まるチップ = 隠れている)
 */
function useOverflowCount(
  listRef: RefObject<HTMLUListElement | null>,
  collapsed: boolean,
): number {
  const [count, setCount] = useState(0);
  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || !collapsed) {
      setCount(0);
      return;
    }
    const measure = () => {
      const bottom = list.getBoundingClientRect().bottom;
      let hidden = 0;
      for (const child of list.children) {
        if (child.getBoundingClientRect().top >= bottom - 1) hidden += 1;
      }
      setCount(hidden);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(list);
    return () => observer.disconnect();
    // チップの増減 (サーバー一覧は RSC が渡すのでページ内では変わらない) も高さの変化として
    // ResizeObserver が拾うので、依存に入れるのは折り畳みの状態だけでよい
  }, [listRef, collapsed]);
  return count;
}

/**
 * 参加している全サーバーの予定をまとめて表示する閲覧専用のカレンダー (#98)。
 * 予定はサーバーごとの色で塗り、上の凡例で見分ける。凡例のチップを押すとそのサーバーの予定を
 * 隠せる (端末ごとに記憶し、次に開いたときも隠れたまま。#163)。作成・編集・ドラッグはできず、
 * 予定のポップオーバーからそのサーバーのカレンダーへ移動して行う
 */
export function JoinedEventsCalendar({ guilds }: Props) {
  const { t, language } = useLanguage();
  const calendarRef = useRef<CalendarRef>(null);
  const calendarOptions = useLocalizedCalendarOptions();
  const toolbarElements = useCalendarToolbarElements(calendarRef);
  const { initialView, firstDay, scrollTime } = useCalendarBase();
  // キーボードショートカット (#160)。閲覧専用なので "n" (新規作成) は渡さない
  useCalendarShortcuts({ calendarRef });
  const [range, setRange] = useState<EventRange | null>(null);
  const [popover, setPopover] = useState<PopoverState | null>(null);
  // 凡例の折り畳み。既定は 1 行で、あふれたときだけ開閉ボタンを出す
  const [legendExpanded, setLegendExpanded] = useState(false);
  const legendRef = useRef<HTMLUListElement>(null);
  const overflowCount = useOverflowCount(legendRef, !legendExpanded);

  // guildIds はクエリキーに入るので参照を固定する。色は一覧の並び順で決まる
  const guildIds = useMemo(() => guilds.map((guild) => guild.id), [guilds]);
  // 隠したサーバーは端末に記憶する (#163)。予定の取得は変えず、描画時に絞り込むだけにして
  // 戻したときにすぐ表示できるようにする
  const { hiddenGuildIds, toggleGuild, showAll } = useHiddenGuildIds(guildIds);
  const colors = useMemo(() => assignGuildColors(guildIds), [guildIds]);
  const guildById = useMemo(
    () => new Map(guilds.map((guild) => [guild.id, guild])),
    [guilds],
  );

  const eventsQuery = useJoinedEventsQuery(guildIds, range);
  const events = useMemo(
    () =>
      (eventsQuery.data ?? [])
        .filter((event) => !hiddenGuildIds.has(event.guild_id))
        .map((event) =>
          toCalendarEvent(event, colors.get(event.guild_id) ?? event.color),
        ),
    [eventsQuery.data, hiddenGuildIds, colors],
  );
  // ポップオーバーに出す予定はキャッシュから最新を引く (予定 ID は全サーバーを通して一意)
  const popoverEvent = useMemo(
    () =>
      popover
        ? (eventsQuery.data?.find((event) => event.id === popover.eventId) ??
          null)
        : null,
    [eventsQuery.data, popover],
  );
  const popoverGuild = popoverEvent
    ? guildById.get(popoverEvent.guild_id)
    : undefined;

  const handleDatesSet = (info: DatesSetInfo) =>
    setRange(datesSetToRange(info));

  // クリックで概要ポップオーバー (単独カレンダーと同じ)。予定の要素は再描画で差し替わるので位置を覚えておく
  const handleEventClick = (info: EventClickInfo) => {
    const source = sourceOf(info.event);
    if (!source) return;
    const rect = info.el.getBoundingClientRect();
    setPopover({
      eventId: source.id,
      anchor: { getBoundingClientRect: () => rect },
    });
  };

  const handleToggleGuild = (guildId: string) => {
    setPopover(null);
    toggleGuild(guildId);
  };

  const handleShowAll = () => {
    setPopover(null);
    showAll();
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-3">
        {/* 凡例。既定は 1 行に折り畳み (あふれた分は隠す)、開いたときも数行分でスクロールさせて
            カレンダーの高さを食い潰さないようにする */}
        <ul
          ref={legendRef}
          aria-label={t("サーバーの凡例")}
          className={cn(
            "flex min-w-0 flex-wrap gap-1.5 p-1",
            legendExpanded
              ? "max-h-32 overflow-y-auto"
              : "max-h-11 overflow-hidden",
          )}
        >
          {guilds.map((guild) => {
            const shown = !hiddenGuildIds.has(guild.id);
            const color = colors.get(guild.id);
            return (
              <li key={guild.id}>
                <CalendarLegendChip
                  name={guild.name}
                  color={color ?? "var(--muted-foreground)"}
                  shown={shown}
                  iconUrl={guild.iconUrl}
                  title={
                    shown
                      ? t("このサーバーの予定を隠す")
                      : t("このサーバーの予定を表示する")
                  }
                  onClick={() => handleToggleGuild(guild.id)}
                />
              </li>
            );
          })}
        </ul>
        {(legendExpanded || overflowCount > 0) && (
          <button
            type="button"
            aria-expanded={legendExpanded}
            onClick={() => {
              legendRef.current?.scrollTo({ top: 0 });
              setLegendExpanded((value) => !value);
            }}
            className="shrink-0 rounded-xs text-xs text-muted-foreground underline outline-none tabular-nums hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
          >
            {legendExpanded
              ? t("凡例を折りたたむ")
              : t("他 {count} サーバーを表示", { count: overflowCount })}
          </button>
        )}
        {/* 隠したサーバーは次回も隠れたままなので、全部隠して空のカレンダーになっても戻せるよう
            件数とリセットを出す。折り畳みの開閉ボタンと同じ行に並ぶので、スマホ幅でも 1 塊で折り返す */}
        {hiddenGuildIds.size > 0 && (
          <span className="flex shrink-0 items-center gap-2 text-xs text-muted-foreground tabular-nums">
            {t("{count} サーバーを非表示中", { count: hiddenGuildIds.size })}
            <button
              type="button"
              onClick={handleShowAll}
              className="rounded-xs underline outline-none hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              {t("すべて表示")}
            </button>
          </span>
        )}
        {eventsQuery.isFetching && (
          <span className="text-xs text-muted-foreground">
            {t("読み込み中…")}
          </span>
        )}
        {eventsQuery.isError && (
          <span className="flex items-center gap-2 rounded-md bg-destructive/10 px-3 py-1.5 text-sm text-destructive">
            {t("予定を取得できませんでした:")}{" "}
            {describeApiError(eventsQuery.error, language)}
            <button
              type="button"
              onClick={() => eventsQuery.refetch()}
              className="rounded-xs underline outline-none hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              {t("再試行")}
            </button>
          </span>
        )}
      </div>
      {/* calendar-shell は globals.css の微調整の起点 (単独カレンダーと同じ) */}
      <div className="calendar-shell min-h-0 flex-1">
        {initialView && (
          <Calendar
            ref={calendarRef}
            {...calendarOptions}
            toolbarElements={toolbarElements}
            initialView={initialView}
            firstDay={firstDay}
            scrollTime={scrollTime}
            events={events}
            editable={false}
            selectable={false}
            datesSet={handleDatesSet}
            eventClick={handleEventClick}
          />
        )}
      </div>

      <EventPopover
        event={popoverEvent}
        anchor={popover?.anchor ?? null}
        canEdit={false}
        color={popoverEvent ? colors.get(popoverEvent.guild_id) : undefined}
        guild={
          popoverGuild && popoverEvent
            ? {
                name: popoverGuild.name,
                iconUrl: popoverGuild.iconUrl,
                href: `/dashboard/${popoverGuild.id}?${new URLSearchParams({
                  date: popoverEvent.start_at.slice(0, 10),
                  event: String(popoverEvent.id),
                })}`,
              }
            : undefined
        }
        onClose={() => setPopover(null)}
      />
    </div>
  );
}
