"use client";

import { useHiddenGuildIds } from "@/hooks/use-hidden-guild-ids";

/** 参照を固定した空の一覧 (useHiddenGuildIds の掃除 effect の依存に入る) */
const NO_GUILDS: readonly string[] = [];

/**
 * Bot 参加済みのサーバーが 1 つも無いとき、「すべての予定」で隠したサーバーの記憶 (#163) を消す。
 * カレンダー (と掃除するフック) を描かない案内画面に置く。何も描画しない
 */
export function ForgetHiddenGuilds() {
  useHiddenGuildIds(NO_GUILDS);
  return null;
}
