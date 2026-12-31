"use client";

import type {
  CalendarRef,
  DatesSetInfo,
  EventDisplayInfo,
} from "@fullcalendar/react";
import {
  type RefObject,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { OPEN_OVERLAY_SELECTOR } from "@/hooks/use-calendar-shortcuts";
import type { ApiEvent } from "@/lib/api/types";
import {
  isWithinRange,
  parseApiDateTime,
  sourceOf,
  toApiDateTime,
} from "@/lib/calendar-events";
import type { EventRange, useEventsQuery } from "@/lib/query/events";

/** 移動先の予定。お知らせ (#526) からは ID と開始日時だけが分かる */
export type RevealTarget = Pick<ApiEvent, "id" | "start_at">;

/** 予定の要素が描画されて位置が落ち着くまで待つ時間の上限 */
const SETTLE_TIMEOUT_MS = 500;

interface Options {
  calendarRef: RefObject<CalendarRef | null>;
  /** FullCalendar を包む要素 */
  shellRef: RefObject<HTMLElement | null>;
  range: EventRange | null;
  eventsQuery: ReturnType<typeof useEventsQuery>;
  /** 予定を画面に出せたとき。rect は詳細のポップオーバーを寄せる位置 */
  onReveal: (eventId: number, rect: DOMRect) => void;
  /** 取り直しても予定が無かったとき (検索した・お知らせの一覧を開いた後に、ほかの人が動かした・消した) */
  onMissing: () => void;
}

/**
 * 予定の日付へカレンダーを移動し、その予定が描画されてから位置を知らせる (#488)。
 * 移動先の予定は後から読み込まれるので、datesSet → 取得 → 描画の順に待つ
 */
export function useRevealEvent({
  calendarRef,
  shellRef,
  range,
  eventsQuery,
  onReveal,
  onMissing,
}: Options) {
  const [target, setTarget] = useState<RevealTarget | null>(null);
  const { data, isPlaceholderData, isFetching, refetch } = eventsQuery;
  const callbacks = useRef({ onReveal, onMissing });
  useEffect(() => {
    callbacks.current = { onReveal, onMissing };
  });
  // 取り直しは 1 回だけ。待っている間に対象が変わったかの判定にも使う
  const targetRef = useRef<RevealTarget | null>(null);
  const refetchedFor = useRef<RevealTarget | null>(null);
  useEffect(() => {
    targetRef.current = target;
  }, [target]);

  useEffect(() => {
    const view = calendarRef.current?.getApi().view;
    if (!target || !range || !view || isPlaceholderData) return;
    // 移動 (gotoDate) が取得範囲に反映されるのを待つ
    if (
      toApiDateTime(view.activeStart) !== range.start ||
      toApiDateTime(view.activeEnd) !== range.end ||
      !isWithinRange(target.start_at, range)
    )
      return;

    const event = data?.find(({ id }) => id === target.id);
    if (event) {
      return waitForStableRect(
        () => findEventElement(shellRef.current, event),
        (el) => {
          setTarget(null);
          // 待っている間に別のダイアログが開いたら、その操作を邪魔しない
          if (document.querySelector(OPEN_OVERLAY_SELECTOR)) return;
          const anchor =
            el ?? findDayElement(shellRef.current, event) ?? shellRef.current;
          if (!anchor) return;
          anchor.scrollIntoView({ block: "nearest", inline: "nearest" });
          callbacks.current.onReveal(event.id, anchor.getBoundingClientRect());
        },
      );
    }
    // 検索やお知らせには出ていたのに一覧に無いのは、一覧のキャッシュが古いとき。1 回だけ取り直す
    if (isFetching || refetchedFor.current === target) return;
    refetchedFor.current = target;
    void refetch().then((result) => {
      if (targetRef.current !== target) return;
      if (result.data?.some(({ id }) => id === target.id)) return;
      setTarget(null);
      // 取得に失敗したときは、カレンダーの上に取得のエラーが出る
      if (result.isSuccess) callbacks.current.onMissing();
    });
  }, [
    calendarRef,
    shellRef,
    target,
    range,
    data,
    isPlaceholderData,
    isFetching,
    refetch,
  ]);

  // ツールバーの要素 (useMemo) の依存に入るので、参照を固定する
  const cancelReveal = useCallback(() => setTarget(null), []);

  return {
    reveal: (event: RevealTarget) => {
      setTarget(event);
      calendarRef.current?.getApi().gotoDate(parseApiDateTime(event.start_at));
    },
    /** 待っている間に別の操作を始めたとき、後から詳細が割り込まないようにする */
    cancelReveal,
    /** 待っている間に別の期間へ動いたら取りやめる */
    handleDatesSet: (info: DatesSetInfo) => {
      const next = {
        start: toApiDateTime(info.start),
        end: toApiDateTime(info.end),
      };
      setTarget((current) =>
        current && isWithinRange(current.start_at, next) ? current : null,
      );
    },
    /** FullCalendar v7 のクラス名では予定を特定できないので、要素に予定 ID を付けておく */
    markEventElement: (info: EventDisplayInfo & { el: HTMLElement }) => {
      const source = sourceOf(info.event);
      if (source) info.el.dataset.eventId = String(source.id);
    },
  };
}

function isVisible(el: HTMLElement): boolean {
  const { width, height } = el.getBoundingClientRect();
  return (
    width > 0 && height > 0 && getComputedStyle(el).visibility !== "hidden"
  );
}

/** 予定の要素。月表示の「他 N 件」に隠れていて見えないものは除く */
function findEventElement(
  shell: HTMLElement | null,
  event: RevealTarget,
): HTMLElement | null {
  const elements =
    shell?.querySelectorAll<HTMLElement>(`[data-event-id="${event.id}"]`) ?? [];
  return Array.from(elements).find(isVisible) ?? null;
}

/** 予定の開始日のセル (月表示) や列 (週・日表示) */
function findDayElement(
  shell: HTMLElement | null,
  event: RevealTarget,
): HTMLElement | null {
  const elements =
    shell?.querySelectorAll<HTMLElement>(
      `[data-date="${event.start_at.slice(0, 10)}"]`,
    ) ?? [];
  return Array.from(elements).find(isVisible) ?? null;
}

/**
 * 要素が見つかり、位置が前のフレームから動かなくなったら知らせる。
 * 時間内に見つからなければ null で知らせる。返り値で取りやめる
 */
function waitForStableRect(
  find: () => HTMLElement | null,
  done: (el: HTMLElement | null) => void,
): () => void {
  const deadline = performance.now() + SETTLE_TIMEOUT_MS;
  let last: DOMRect | null = null;
  let frame = 0;
  const tick = () => {
    const el = find();
    const rect = el?.getBoundingClientRect() ?? null;
    const stable =
      rect && last && rect.top === last.top && rect.left === last.left;
    if (stable || performance.now() >= deadline) {
      done(el);
      return;
    }
    last = rect;
    frame = requestAnimationFrame(tick);
  };
  frame = requestAnimationFrame(tick);
  return () => cancelAnimationFrame(frame);
}
