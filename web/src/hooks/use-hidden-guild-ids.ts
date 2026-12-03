"use client";

import { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
import {
  emitStorageChange,
  readStorage,
  subscribeStorage,
  writeStorage,
} from "@/hooks/local-storage-store";
import {
  HIDDEN_GUILDS_STORAGE_KEY,
  parseHiddenGuildIds,
  pruneHiddenGuildIds,
  serializeHiddenGuildIds,
} from "@/lib/hidden-guilds";

function snapshot(): string | null {
  return readStorage(HIDDEN_GUILDS_STORAGE_KEY);
}

function serverSnapshot(): null {
  return null;
}

function save(ids: readonly string[]): void {
  writeStorage(HIDDEN_GUILDS_STORAGE_KEY, serializeHiddenGuildIds(ids));
  emitStorageChange();
}

/**
 * 「すべての予定」で凡例から隠したサーバー (#163)。端末ごとに localStorage に記憶し、
 * 保存できない環境では開いている間だけ効く (local-storage-store のフォールバック)。
 * サーバーと hydration 直後は「何も隠していない」になり、マウント後に保存値へ切り替わる。
 *
 * `guildIds` は現在の一覧 (Bot 参加済みのサーバー)。一覧に無い保存済みの ID は表示に使わず、
 * マウント時 (一覧が変わったときも) に保存から外す
 */
export function useHiddenGuildIds(guildIds: readonly string[]): {
  hiddenGuildIds: ReadonlySet<string>;
  toggleGuild: (guildId: string) => void;
  showAll: () => void;
} {
  const raw = useSyncExternalStore(subscribeStorage, snapshot, serverSnapshot);
  const hiddenGuildIds = useMemo(
    () => new Set(pruneHiddenGuildIds(parseHiddenGuildIds(raw), guildIds)),
    [raw, guildIds],
  );

  // 一覧に無い ID (Bot が退出した・自分が抜けたサーバー) の掃除。変わらないときは書かない
  useEffect(() => {
    const saved = parseHiddenGuildIds(snapshot());
    const pruned = pruneHiddenGuildIds(saved, guildIds);
    if (pruned.length !== saved.length) save(pruned);
  }, [guildIds]);

  const toggleGuild = useCallback(
    (guildId: string) => {
      const current = pruneHiddenGuildIds(
        parseHiddenGuildIds(snapshot()),
        guildIds,
      );
      save(
        current.includes(guildId)
          ? current.filter((id) => id !== guildId)
          : [...current, guildId],
      );
    },
    [guildIds],
  );

  const showAll = useCallback(() => save([]), []);

  return { hiddenGuildIds, toggleGuild, showAll };
}
