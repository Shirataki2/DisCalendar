import { afterEach, expect, test, vi } from "vitest";
import { ApiError, api } from "@/lib/api";
import { createApi } from "@/lib/api/endpoints";
import type { ApiEvent } from "@/lib/api/types";
import { findEvent } from "./events";

vi.mock("./admin-cache", () => ({ revalidateAdminPagesQuietly: vi.fn() }));

afterEach(() => vi.restoreAllMocks());

test("予定 1 件の取得は、サーバーと予定の ID の組で問い合わせる", async () => {
  const request = vi.fn().mockResolvedValue({});
  await createApi(request).event("782502586817314816", 42);
  expect(request.mock.calls[0][0]).toBe("/events/782502586817314816/42");
});

test("予定が無い (404) ときだけ null にし、ほかの失敗は区別できるように投げる", async () => {
  const event = { id: 42, start_at: "2026-08-23T10:00:00" } as ApiEvent;
  const request = vi.spyOn(api, "event");
  request.mockResolvedValueOnce(event);
  await expect(findEvent("111", 42)).resolves.toBe(event);
  request.mockRejectedValueOnce(
    new ApiError(404, "not_found", "event not found"),
  );
  await expect(findEvent("111", 42)).resolves.toBeNull();
  for (const error of [
    new ApiError(403, "forbidden", "not a member"),
    new ApiError(502, "discord_error", "unavailable"),
    // api に届かなかったときの 404 (本文なし) は「予定が無い」とは限らない
    new ApiError(404, "unknown", "API request failed with status 404"),
    new TypeError("fetch failed"),
  ]) {
    request.mockRejectedValueOnce(error);
    await expect(findEvent("111", 42)).rejects.toBe(error);
  }
});
