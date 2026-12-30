import { QueryClient } from "@tanstack/react-query";
import { expect, test, vi } from "vitest";
import { api } from "@/lib/api";
import { createApi } from "@/lib/api/endpoints";
import { invalidateEvents } from "./events";
import { queryKeys } from "./keys";

vi.mock("./admin-cache", () => ({ revalidateAdminPagesQuietly: vi.fn() }));

test("キーワードの記号や空白を壊さずに検索の URL を組み立てる", async () => {
  const request = vi.fn().mockResolvedValue({ events: [], truncated: false });
  await createApi(request).searchEvents("111", "100% 会議&q=#1", "past");
  const [path] = request.mock.calls[0] as [string];
  const url = new URL(path, "http://api.test");
  expect(url.pathname).toBe("/events/111/search");
  expect(Object.fromEntries(url.searchParams)).toEqual({
    q: "100% 会議&q=#1",
    scope: "past",
  });
});

test("予定を変更したら、そのサーバーの検索結果だけを範囲によらず無効化する", async () => {
  const client = new QueryClient();
  const future = queryKeys.eventSearch.query("111", "future", "会議");
  const past = queryKeys.eventSearch.query("111", "past", "会議");
  const other = queryKeys.eventSearch.query("222", "future", "会議");
  for (const key of [future, past, other]) {
    client.setQueryData(key, { events: [], truncated: false });
  }
  await invalidateEvents(
    client,
    { client: api.events, keys: queryKeys.events },
    "111",
    false,
  );
  expect(client.getQueryState(future)?.isInvalidated).toBe(true);
  expect(client.getQueryState(past)?.isInvalidated).toBe(true);
  expect(client.getQueryState(other)?.isInvalidated).toBe(false);
  client.clear();
});
