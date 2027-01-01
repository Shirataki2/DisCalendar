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
import type { PopoverAnchor } from "@/components/event-popover";
import { OPEN_OVERLAY_SELECTOR } from "@/hooks/use-calendar-shortcuts";
import type { ApiEvent } from "@/lib/api/types";
import {
  isWithinRange,
  parseApiDateTime,
  sourceOf,
  toApiDateTime,
} from "@/lib/calendar-events";
import type { EventRange, useEventsQuery } from "@/lib/query/events";

/** 移動先の予定。お知らせ (#526) からは ID と開始日時、リンク (#542) からは ID と日付だけが分かる */
export type RevealTarget = Pick<ApiEvent, "id" | "start_at">;

interface PendingTarget extends RevealTarget {
  /** ID で引き直して、予定があることと今の日時を確かめた後か */
  confirmed?: boolean;
}

/** 予定の要素が描画されて位置が落ち着くまで待つ時間の上限 */
const SETTLE_TIMEOUT_MS = 500;

interface Options {
  calendarRef: RefObject<CalendarRef | null>;
  /** FullCalendar を包む要素 */
  shellRef: RefObject<HTMLElement | null>;
  range: EventRange | null;
  eventsQuery: ReturnType<typeof useEventsQuery>;
  /** 最初の表示で開く予定 (URL の `event`)。カレンダーはその日付を含む期間で開いている前提 */
  initialTarget?: RevealTarget;
  /** 予定を ID で引き直す。もう無ければ null */
  lookup: (eventId: number) => Promise<RevealTarget | null>;
  /** 予定を画面に出せたとき。anchor は詳細のポップオーバーを寄せる位置 */
  onReveal: (eventId: number, anchor: PopoverAnchor) => void;
  /** 引き直しても予定が無かったとき (検索した・リンクを作った後に、ほかの人が消した) */
  onMissing: () => void;
  /** 引き直しに失敗したとき。予定が無いとは言えないので onMissing とは分ける */
  onLookupError: (error: unknown) => void;
}

/**
 * 予定の日付へカレンダーを移動し、その予定が描画されてから位置を知らせる (#488)。
 * 移動先の予定は後から読み込まれるので、datesSet → 取得 → 描画の順に待つ。
 * 分かっている日付に予定が無ければ ID で引き直し、日時が変わっていたら今の日付へ移る (#542)
 */
export function useRevealEvent({
  calendarRef,
  shellRef,
  range,
  eventsQuery,
  initialTarget,
  lookup,
  onReveal,
  onMissing,
  onLookupError,
}: Options) {
  const [target, setTarget] = useState<PendingTarget | null>(
    initialTarget ?? null,
  );
  const { data, isPlaceholderData, isFetching, isError, refetch } = eventsQuery;
  const callbacks = useRef({ lookup, onReveal, onMissing, onLookupError });
  useEffect(() => {
    callbacks.current = { lookup, onReveal, onMissing, onLookupError };
  });
  // 引き直しと取り直しは 1 回ずつ。待っている間に対象が変わったかの判定にも使う
  const targetRef = useRef<PendingTarget | null>(null);
  const retriedFor = useRef<PendingTarget | null>(null);
  useEffect(() => {
    targetRef.current = target;
  }, [target]);

  const moveTo = useCallback(
    (next: PendingTarget) => {
      setTarget(next);
      calendarRef.current?.getApi().gotoDate(parseApiDateTime(next.start_at));
    },
    [calendarRef],
  );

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
          callbacks.current.onReveal(event.id, trackingAnchor(anchor));
        },
      );
    }
    // 一覧を取得できていなければ、無いとは言えない。カレンダーの上の「再試行」で取れたら続ける
    if (isFetching || isError || retriedFor.current === target) return;
    retriedFor.current = target;
    if (!target.confirmed) {
      // 一覧のキャッシュが古い・日時が変わった・削除された、のどれか。ID で引いて今の日時を確かめる
      void callbacks.current.lookup(target.id).then(
        (current) => {
          if (targetRef.current !== target) return;
          if (current) {
            moveTo({
              id: target.id,
              start_at: current.start_at,
              confirmed: true,
            });
            return;
          }
          setTarget(null);
          callbacks.current.onMissing();
        },
        (error: unknown) => {
          if (targetRef.current !== target) return;
          setTarget(null);
          callbacks.current.onLookupError(error);
        },
      );
      return;
    }
    // 予定はあるのに一覧に無いのは、一覧のキャッシュが古いとき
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
    isError,
    refetch,
    moveTo,
  ]);

  // ツールバーの要素 (useMemo) の依存に入るので、参照を固定する
  const cancelReveal = useCallback(() => setTarget(null), []);

  return {
    // 同じ予定をもう一度選んだときも引き直せるように、毎回新しいオブジェクトにする
    reveal: (event: RevealTarget) =>
      moveTo({ id: event.id, start_at: event.start_at }),
    /** 待っている間に別の操作を始めたとき、後から詳細が割り込まないようにする */
    cancelReveal,
    /**
     * 待っている間に別の期間へ動いたら取りやめる。月表示の前後にはみ出した日 (info.start〜end) は数えない。
     * 数えると、隣の月へ動いた後に引き直しが終わったとき、予定の今の月へ勝手に飛んでしまう
     */
    handleDatesSet: ({ view }: DatesSetInfo) => {
      const next = {
        start: toApiDateTime(view.currentStart),
        end: toApiDateTime(view.currentEnd),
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

/**
 * 要素の今の位置に付いていく基準。開いた直後は案内や凡例が後から入って位置がずれることがある。
 * 予定の要素は再描画で差し替わることがあるので、外れたら最後に分かっていた位置を返す
 */
function trackingAnchor(el: HTMLElement): PopoverAnchor {
  let last = el.getBoundingClientRect();
  return {
    contextElement: el,
    getBoundingClientRect: () => {
      if (el.isConnected) last = el.getBoundingClientRect();
      return last;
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
