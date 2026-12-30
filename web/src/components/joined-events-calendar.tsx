"use client";

import Calendar, {
  type CalendarRef,
  type DateClickInfo,
  type DateSelectInfo,
  type DatesSetInfo,
  type EventClickInfo,
} from "@fullcalendar/react";
import { useQueryClient } from "@tanstack/react-query";
import { PlusIcon, XIcon } from "lucide-react";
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
  useCalendarToolbar,
  useLocalizedCalendarOptions,
} from "@/components/calendar-base";
import { CalendarLegendChip } from "@/components/calendar-legend-chip";
import { EventPopover, type PopoverAnchor } from "@/components/event-popover";
import {
  CreateDestinationPicker,
  JoinedEventCreateDialog,
} from "@/components/joined-event-create";
import { useLanguage } from "@/components/language-provider";
import { Button } from "@/components/ui/button";
import { readCalendarSettings } from "@/hooks/use-calendar-settings";
import { useCalendarShortcuts } from "@/hooks/use-calendar-shortcuts";
import { useHiddenGuildIds } from "@/hooks/use-hidden-guild-ids";
import { describeApiError } from "@/lib/api";
import type { ApiEvent, Notification } from "@/lib/api/types";
import {
  describeEventRange,
  sourceOf,
  toCalendarEvent,
} from "@/lib/calendar-events";
import {
  defaultEventFormValues,
  type EventFormValues,
  eventFormToApiInput,
  newEventFormValues,
} from "@/lib/event-form";
import { assignGuildColors } from "@/lib/guild-colors";
import { type EventRange, useJoinedEventsQuery } from "@/lib/query/events";
import {
  createEntry,
  editableGuilds,
  guildConfigQueryOptions,
  useJoinedPermissions,
} from "@/lib/query/guild";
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

/** 作成の始め方 (「新規作成」ボタン・ショートカット・日付のクリックやドラッグ)。保存先はこのあと決める */
interface CreateRequest {
  /**
   * フォームの初期値を作る。事前通知の初期値は保存先のサーバーの設定で決まるので、
   * 保存先が決まってその設定を読み込んでから呼ぶ
   */
  buildValues: (
    defaultNotifications?: readonly Notification[],
  ) => EventFormValues;
  /** 保存先を選ぶポップオーバーを寄せる先 */
  anchor: PopoverAnchor;
  /** カレンダーの日付や時間帯から始めたときの日時 (保存先を選ぶポップオーバーに出す) */
  range?: string;
}

/** 開いている (または閉じたばかりの) 作成ダイアログ。`key` は作成を始めるたびに変える */
interface CreateSession {
  key: number;
  guild: JoinedGuildSummary;
  values: EventFormValues;
}

/** カレンダーで押した位置。押した要素は再描画で差し替わるので、その時点の座標を仮想要素として覚えておく */
function pointAnchor(
  event: MouseEvent | null,
  fallback?: HTMLElement,
): PopoverAnchor {
  const rect = event
    ? new DOMRect(event.clientX, event.clientY)
    : (fallback?.getBoundingClientRect() ?? new DOMRect());
  return { getBoundingClientRect: () => rect };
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
 * 参加している全サーバーの予定をまとめて表示するカレンダー (#98)。
 * 予定はサーバーごとの色で塗り、上の凡例で見分ける。凡例のチップを押すとそのサーバーの予定を
 * 隠せる (端末ごとに記憶し、次に開いたときも隠れたまま。#163)。
 *
 * 予定の作成はここからできる (#490)。「新規作成」・日付のクリックやドラッグ・"n" のどれから始めても、
 * 予定を編集できるサーバーの中から保存先を選び (1 つだけなら選ばせない)、そのサーバーの設定で作成ダイアログを開く。
 * 既存の予定の編集・ドラッグはできず、予定のポップオーバーからそのサーバーのカレンダーへ移動して行う
 */
export function JoinedEventsCalendar({ guilds }: Props) {
  const { t, language } = useLanguage();
  const queryClient = useQueryClient();
  const calendarRef = useRef<CalendarRef>(null);
  const calendarOptions = useLocalizedCalendarOptions();
  const toolbar = useCalendarToolbar(calendarRef);
  const { initialView, firstDay, scrollTime } = useCalendarBase();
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

  // 予定の作成 (#490)。権限を確認できたサーバーだけを保存先にする (確認中・失敗は閲覧のみに倒す)
  const { permissions, isChecking } = useJoinedPermissions(guildIds);
  const destinations = useMemo(
    () => editableGuilds(guilds, permissions),
    [guilds, permissions],
  );
  const entry = createEntry(destinations.length, isChecking);
  const canCreate = entry === "available";
  const createButtonRef = useRef<HTMLButtonElement>(null);
  // 保存先を選んでいる最中の作成 (ポップオーバーを開いている)
  const [request, setRequest] = useState<CreateRequest | null>(null);
  // 保存先に決まり、設定を読み込んでいるサーバー
  const [loadingGuildId, setLoadingGuildId] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<unknown>(null);
  const [session, setSession] = useState<CreateSession | null>(null);
  const [actionError, setActionError] = useState<unknown>(null);
  // 凡例で隠しているサーバーに作成した予定 (カレンダーに現れないので知らせる)
  const [hiddenCreated, setHiddenCreated] = useState<{
    guildId: string;
    name: string;
  } | null>(null);
  // 読み込みの世代。やめた・選び直した読み込みの結果でダイアログを開かないようにする
  const loadToken = useRef(0);

  // 保存先のサーバーの設定を読み込んでから作成ダイアログを開く。フォームの初期値 (既定の事前通知) は
  // マウント時に決まるので、読み込む前には開かない
  const openForm = async (guild: JoinedGuildSummary, source: CreateRequest) => {
    loadToken.current += 1;
    const token = loadToken.current;
    setLoadError(null);
    setLoadingGuildId(guild.id);
    try {
      const config = await queryClient.fetchQuery(
        guildConfigQueryOptions(guild.id),
      );
      if (token !== loadToken.current) return;
      setRequest(null);
      setSession({
        key: token,
        guild,
        values: source.buildValues(config.default_notifications),
      });
    } catch (error) {
      if (token !== loadToken.current) return;
      setLoadError(error);
    } finally {
      if (token === loadToken.current) setLoadingGuildId(null);
    }
  };

  const startCreate = (source: CreateRequest) => {
    if (!canCreate || loadingGuildId !== null) return;
    setPopover(null);
    setLoadError(null);
    setActionError(null);
    // 保存先が 1 つに決まっているなら選ばせない。ほかのサーバーを確認している間は、あとから増えうるので選ばせる
    if (destinations.length === 1 && !isChecking) {
      void openForm(destinations[0], source);
    } else {
      setRequest(source);
    }
  };

  const cancelCreate = () => {
    loadToken.current += 1;
    setRequest(null);
    setLoadingGuildId(null);
    setLoadError(null);
  };

  // 「新規作成」ボタンとショートカットからの初期値。操作時点の個人設定を使う
  const openCreateDefault = () =>
    startCreate({
      buildValues: (defaultNotifications) =>
        defaultEventFormValues(
          new Date(),
          defaultNotifications,
          readCalendarSettings(),
        ),
      anchor: createButtonRef.current ?? pointAnchor(null),
    });

  // キーボードショートカット (#160)。"n" は「新規作成」ボタンと同じで、作成できるサーバーが無ければ効かない。
  // 保存先を選んでいる間 (ポップオーバーを開いている・選んだサーバーの設定を読み込んでいる) は、
  // 後ろのカレンダーを切り替えないよう止める
  useCalendarShortcuts({
    calendarRef,
    onCreate: canCreate ? openCreateDefault : undefined,
    disabled: request !== null || loadingGuildId !== null,
  });

  const describeRange = (values: EventFormValues) =>
    describeEventRange(eventFormToApiInput({ ...values, name: "-" }), language);

  const handleSelect = (info: DateSelectInfo) => {
    calendarRef.current?.getApi().unselect();
    const buildValues = (defaultNotifications?: readonly Notification[]) =>
      newEventFormValues(
        info.start,
        info.end,
        info.allDay,
        defaultNotifications,
        readCalendarSettings(),
      );
    startCreate({
      buildValues,
      anchor: pointAnchor(info.jsEvent),
      range: describeRange(buildValues()),
    });
  };

  // クリックは終了未指定、ドラッグは select の範囲を使う。
  // selectMinDistance で単なるクリックによる select の二重発火を避ける (サーバーのカレンダーと同じ)
  const handleDateClick = (info: DateClickInfo) => {
    const buildValues = (defaultNotifications?: readonly Notification[]) =>
      newEventFormValues(
        info.date,
        null,
        info.allDay,
        defaultNotifications,
        readCalendarSettings(),
      );
    startCreate({
      buildValues,
      anchor: pointAnchor(info.jsEvent, info.dayEl),
      range: describeRange(buildValues()),
    });
  };

  const handleCreated = (event: ApiEvent) => {
    setHiddenCreated(
      hiddenGuildIds.has(event.guild_id)
        ? { guildId: event.guild_id, name: event.name }
        : null,
    );
  };
  const hiddenCreatedGuild =
    hiddenCreated && hiddenGuildIds.has(hiddenCreated.guildId)
      ? guildById.get(hiddenCreated.guildId)
      : undefined;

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
        {/* 作成できるサーバーが 1 つも無ければ出さない。確認が済むまでは押せない状態で場所を取っておき、
            あとから現れて凡例を押し下げないようにする */}
        {entry !== "unavailable" && (
          <Button
            ref={createButtonRef}
            type="button"
            size="lg"
            onClick={openCreateDefault}
            disabled={!canCreate || loadingGuildId !== null}
            title={
              canCreate
                ? t("新規作成 (n)")
                : t("予定を作成できるサーバーを確認しています…")
            }
            className="h-11 rounded-full bg-brand px-5 font-semibold text-brand-foreground hover:bg-brand-hover"
          >
            <PlusIcon />
            {t("新規作成")}
          </Button>
        )}
        {/* 凡例。既定は 1 行に折り畳み (あふれた分は隠す)、開いたときも数行分でスクロールさせて
            カレンダーの高さを食い潰さないようにする。幅は「新規作成」と同じ行の残り (チップが少なければ
            その分だけ) にして、スマホ幅でもボタンの行に並べる */}
        <ul
          ref={legendRef}
          aria-label={t("サーバーの凡例")}
          className={cn(
            "flex min-w-0 max-w-max grow basis-36 flex-wrap gap-1.5 p-1",
            legendExpanded
              ? "max-h-32 overflow-y-auto"
              : "max-h-11 overflow-hidden",
          )}
        >
          {guilds.map((guild) => {
            const shown = !hiddenGuildIds.has(guild.id);
            const color = colors.get(guild.id);
            return (
              <li key={guild.id} className="max-w-full">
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
        {/* 保存先を選ぶポップオーバーを開いている間は、失敗をその中に出す */}
        {!!loadError && !request && (
          <span
            role="alert"
            className="flex items-center gap-2 rounded-md bg-destructive/10 px-3 py-1.5 text-sm text-destructive"
          >
            {t("保存先のサーバーの設定を取得できませんでした:")}{" "}
            {describeApiError(loadError, language)}
            <button
              type="button"
              onClick={() => setLoadError(null)}
              className="rounded-xs underline outline-none hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              {t("閉じる")}
            </button>
          </span>
        )}
        {!!actionError && (
          <span
            role="alert"
            className="flex items-center gap-2 rounded-md bg-destructive/10 px-3 py-1.5 text-sm text-destructive"
          >
            {describeApiError(actionError, language)}
            <button
              type="button"
              onClick={() => setActionError(null)}
              className="rounded-xs underline outline-none hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            >
              {t("閉じる")}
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
            {...toolbar}
            initialView={initialView}
            firstDay={firstDay}
            scrollTime={scrollTime}
            events={events}
            editable={false}
            selectable={canCreate}
            selectMirror
            selectMinDistance={5}
            select={handleSelect}
            dateClick={handleDateClick}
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
      {request && (
        <CreateDestinationPicker
          anchor={request.anchor}
          range={request.range}
          guilds={destinations}
          colors={colors}
          hiddenGuildIds={hiddenGuildIds}
          loadingGuildId={loadingGuildId}
          isChecking={isChecking}
          error={loadError}
          onSelect={(guild) => void openForm(guild, request)}
          onClose={cancelCreate}
        />
      )}
      {session && (
        <JoinedEventCreateDialog
          key={session.key}
          guild={session.guild}
          values={session.values}
          onCreated={handleCreated}
          onError={setActionError}
        />
      )}
      {hiddenCreated && hiddenCreatedGuild && (
        <div className="pointer-events-none fixed inset-x-0 bottom-4 z-50 flex justify-center px-4">
          <div
            role="status"
            className="pointer-events-auto flex max-w-full items-center gap-3 rounded-lg border bg-popover py-2 pr-2 pl-4 text-sm text-popover-foreground shadow-lg"
          >
            <span className="min-w-0 break-words">
              {t(
                "「{name}」を作成しました。「{guild}」は非表示にしているため、カレンダーには表示されていません",
                { name: hiddenCreated.name, guild: hiddenCreatedGuild.name },
              )}
            </span>
            <Button
              type="button"
              size="sm"
              variant="outline"
              className="shrink-0"
              onClick={() => {
                toggleGuild(hiddenCreated.guildId);
                setHiddenCreated(null);
              }}
            >
              {t("このサーバーを表示")}
            </Button>
            <Button
              type="button"
              size="icon-sm"
              variant="ghost"
              className="shrink-0"
              aria-label={t("閉じる")}
              onClick={() => setHiddenCreated(null)}
            >
              <XIcon />
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
