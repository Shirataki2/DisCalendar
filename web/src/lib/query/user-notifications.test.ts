import type { InfiniteData } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import type { UserNotification, UserNotificationPage } from "@/lib/api/types";
import { markRead } from "./user-notifications";

const BEFORE = "2026-12-01T00:00:00Z";
const NOW = "2026-12-31T00:00:00Z";

function notification(
  id: number,
  read_at: string | null = null,
): UserNotification {
  return {
    id,
    kind: "poll_confirmed",
    guild_id: "200000000000000001",
    guild_name: "サーバー",
    params: {},
    event: null,
    poll: null,
    created_at: BEFORE,
    read_at,
  };
}

/** 新しい順に 2 ページ。4 だけ既読 */
const data: InfiniteData<UserNotificationPage> = {
  pages: [
    { notifications: [notification(9), notification(7)], has_more: true },
    {
      notifications: [notification(4, BEFORE), notification(2)],
      has_more: false,
    },
  ],
  pageParams: [null, 7],
};

function readAt(result: InfiniteData<UserNotificationPage>) {
  return Object.fromEntries(
    result.pages.flatMap((page) =>
      page.notifications.map(({ id, read_at }) => [id, read_at]),
    ),
  );
}

describe("markRead", () => {
  it("指定した ID だけを既読にする", () => {
    expect(readAt(markRead(data, { ids: [7] }, NOW))).toEqual({
      9: null,
      7: NOW,
      4: BEFORE,
      2: null,
    });
  });

  it("up_to より新しいものは未読のまま残し、既読の日時は上書きしない", () => {
    expect(readAt(markRead(data, { up_to: 7 }, NOW))).toEqual({
      9: null,
      7: NOW,
      4: BEFORE,
      2: NOW,
    });
  });
});
