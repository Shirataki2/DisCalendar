import { QueryClient } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import type { ApiEvent } from "@/lib/api/types";
import {
  applyOptimisticEvent,
  rollbackOptimisticEvent,
} from "./event-rollback";

const listsKey = ["guild", "1", "events"];
const monthKey = [...listsKey, "2026-12"];
const weekKey = [...listsKey, "2026-12-14"];

function event(id: number, start_at: string): ApiEvent {
  return {
    id,
    guild_id: "1",
    name: `予定 ${id}`,
    description: null,
    location: null,
    notifications: [],
    color: "#000000",
    is_all_day: false,
    start_at,
    end_at: start_at,
    created_at: "2026-12-01T00:00:00",
    created_by: null,
    updated_by: null,
    updated_at: null,
    discord_scheduled_event_id: null,
  };
}

function setup() {
  const queryClient = new QueryClient();
  queryClient.setQueryData(monthKey, [
    event(1, "2026-12-14T10:00:00"),
    event(2, "2026-12-15T10:00:00"),
    event(3, "2026-12-16T10:00:00"),
  ]);
  queryClient.setQueryData(weekKey, [event(1, "2026-12-14T10:00:00")]);
  return queryClient;
}

const startOf = (queryClient: QueryClient, key: unknown[], id: number) =>
  queryClient.getQueryData<ApiEvent[]>(key)?.find((event) => event.id === id)
    ?.start_at;

const move = (start_at: string) => (target: ApiEvent) => ({
  ...target,
  start_at,
});

describe("rollbackOptimisticEvent", () => {
  it("失敗した予定だけを戻し、別の予定の移動はそのまま残す", () => {
    const queryClient = setup();
    const a = applyOptimisticEvent(
      queryClient,
      listsKey,
      1,
      move("2026-12-20T10:00:00"),
    );
    applyOptimisticEvent(queryClient, listsKey, 2, move("2026-12-21T10:00:00"));

    rollbackOptimisticEvent(queryClient, a);

    expect(startOf(queryClient, monthKey, 1)).toBe("2026-12-14T10:00:00");
    expect(startOf(queryClient, weekKey, 1)).toBe("2026-12-14T10:00:00");
    expect(startOf(queryClient, monthKey, 2)).toBe("2026-12-21T10:00:00");
  });

  it("保存成功などで置き換わった後なら、その予定も戻さない", () => {
    const queryClient = setup();
    const a = applyOptimisticEvent(
      queryClient,
      listsKey,
      1,
      move("2026-12-20T10:00:00"),
    );
    // 同じ予定を続けて動かした
    applyOptimisticEvent(queryClient, listsKey, 1, move("2026-12-22T10:00:00"));

    rollbackOptimisticEvent(queryClient, a);

    expect(startOf(queryClient, monthKey, 1)).toBe("2026-12-22T10:00:00");
  });

  it("前にある予定が消えて位置がずれても、失敗した移動は戻す", () => {
    const queryClient = setup();
    const b = applyOptimisticEvent(
      queryClient,
      listsKey,
      2,
      move("2026-12-21T10:00:00"),
    );
    // 予定 B の保存待ちの間に、一覧で B より前にある予定 A を削除した
    applyOptimisticEvent(queryClient, listsKey, 1, () => undefined);

    rollbackOptimisticEvent(queryClient, b);

    expect(startOf(queryClient, monthKey, 2)).toBe("2026-12-15T10:00:00");
    expect(
      queryClient.getQueryData<ApiEvent[]>(monthKey)?.map((e) => e.id),
    ).toEqual([2, 3]);
  });

  it("削除の失敗では、消した予定を元の位置に戻す", () => {
    const queryClient = setup();
    const removed = applyOptimisticEvent(
      queryClient,
      listsKey,
      2,
      () => undefined,
    );
    expect(
      queryClient.getQueryData<ApiEvent[]>(monthKey)?.map((e) => e.id),
    ).toEqual([1, 3]);
    applyOptimisticEvent(queryClient, listsKey, 3, move("2026-12-23T10:00:00"));

    rollbackOptimisticEvent(queryClient, removed);

    expect(
      queryClient.getQueryData<ApiEvent[]>(monthKey)?.map((e) => e.id),
    ).toEqual([1, 2, 3]);
    expect(startOf(queryClient, monthKey, 3)).toBe("2026-12-23T10:00:00");
    // 予定 2 を含んでいなかった一覧には入れない
    expect(
      queryClient.getQueryData<ApiEvent[]>(weekKey)?.map((e) => e.id),
    ).toEqual([1]);
  });

  it("再取得で既に戻っている削除は二重に入れない", () => {
    const queryClient = setup();
    const removed = applyOptimisticEvent(
      queryClient,
      listsKey,
      2,
      () => undefined,
    );
    queryClient.setQueryData(monthKey, [
      event(1, "2026-12-14T10:00:00"),
      event(2, "2026-12-15T10:00:00"),
    ]);

    rollbackOptimisticEvent(queryClient, removed);

    expect(
      queryClient.getQueryData<ApiEvent[]>(monthKey)?.map((e) => e.id),
    ).toEqual([1, 2]);
  });
});
