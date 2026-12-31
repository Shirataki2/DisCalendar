"use client";

import {
  createContext,
  type RefObject,
  useContext,
  useEffect,
  useEffectEvent,
} from "react";
import type { RevealTarget } from "@/hooks/use-reveal-event";

/** いま開いているサーバーのカレンダーと、その中の予定を開く関数 */
export interface CalendarEventOpener {
  guildId: string;
  open: (event: RevealTarget) => void;
}

/**
 * カレンダーの外 (ヘッダーの 🔔、#526) から、表示中のカレンダーの予定を開くための受け渡し。
 * カレンダーは URL の `event` を最初の表示でしか読まないので、同じサーバーへのリンクでは詳細が開かない。
 * 入れ物は DashboardShell が持つ。ダッシュボードの外 (管理コンソール・練習用) では null
 */
export const CalendarEventOpenerContext =
  createContext<RefObject<CalendarEventOpener | null> | null>(null);

/** カレンダー側。表示している間だけ、予定を開く関数を登録する */
export function useRegisterCalendarEventOpener(
  guildId: string,
  enabled: boolean,
  onOpen: (event: RevealTarget) => void,
): void {
  const openerRef = useContext(CalendarEventOpenerContext);
  const open = useEffectEvent(onOpen);
  useEffect(() => {
    if (!openerRef || !enabled) return;
    const opener: CalendarEventOpener = {
      guildId,
      open: (event) => open(event),
    };
    openerRef.current = opener;
    return () => {
      if (openerRef.current === opener) openerRef.current = null;
    };
  }, [openerRef, guildId, enabled]);
}
