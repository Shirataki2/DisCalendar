import { createMcpHandler, McpServer } from "@modelcontextprotocol/server";
import { afterEach, expect, test, vi } from "vitest";
import { MCP_MAX_BODY_BYTES } from "./config";
import { BULK_MAX_EVENTS, registerWriteTools } from "./write-tools";

afterEach(() => vi.unstubAllGlobals());
const handler = createMcpHandler(() => {
  const server = new McpServer({ name: "test", version: "1" });
  registerWriteTools(
    server,
    new Request("http://localhost/mcp", {
      headers: { Authorization: "Bearer oauth-test", Cookie: "private-cookie" },
    }),
  );
  return server;
});
async function rpc(method: string, params: object) {
  const response = await handler.fetch(
    new Request("http://localhost/mcp", {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Accept: "application/json, text/event-stream",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method,
        params,
      }),
    }),
  );
  const body = await response.text();
  return JSON.parse(
    body.startsWith("event:") ? body.split("data: ")[1].trim() : body,
  );
}

function call(name: string, args: object) {
  return rpc("tools/call", { name, arguments: args });
}

test("公開する入力スキーマにも終日設定ごとの日時条件を含める", async () => {
  const response = await rpc("tools/list", {});
  for (const name of ["create_event", "update_event"]) {
    const tool = response.result.tools.find(
      (tool: { name: string }) => tool.name === name,
    );
    const branches = tool.inputSchema.properties.changes.anyOf;
    const allDay = branches.find(
      (branch: { properties: { is_all_day?: { const: boolean } } }) =>
        branch.properties.is_all_day?.const === true,
    );
    expect(allDay.properties.start_at.format).toBe("date");
    expect(allDay.required).toEqual(
      expect.arrayContaining(["is_all_day", "start_at", "end_at"]),
    );
    const timed = branches.find(
      (branch: { properties: { is_all_day?: { const: boolean } } }) =>
        branch.properties.is_all_day?.const === false,
    );
    expect(timed.properties.start_at.format).toBe("date-time");
    expect(timed.required).toEqual(
      expect.arrayContaining(["start_at", "end_at"]),
    );
  }
});

test("書き込みと照会はBearerのみを送り、副作用の結果を保持する", async () => {
  const data = { database: "succeeded", discord: "unknown", event_id: 1 };
  const fetcher = vi.fn(async () => Response.json(data));
  vi.stubGlobal("fetch", fetcher);
  const identity = { guild_id: "111", idempotency_key: "operation" };
  for (const [name, path, input] of [
    [
      "create_event",
      "create",
      {
        ...identity,
        changes: {
          name: "予定",
          color: "#123456",
          start_at: "2099-09-13T10:00:00+09:00",
          end_at: "2099-09-13T11:00:00+09:00",
        },
      },
    ],
    [
      "update_event",
      "update",
      {
        ...identity,
        event_id: 1,
        expected_version: "v",
        changes: { description: null },
      },
    ],
    [
      "delete_event",
      "delete",
      { ...identity, event_id: 1, expected_version: "v" },
    ],
    ["get_event_operation", "operation", identity],
  ] as const) {
    expect((await call(name, input)).result.structuredContent).toEqual(data);
    expect(fetcher).toHaveBeenLastCalledWith(
      expect.stringContaining(`/mcp/events/${path}`),
      expect.objectContaining({
        headers: {
          Authorization: "Bearer oauth-test",
          "Content-Type": "application/json",
        },
        body: JSON.stringify(input),
        cache: "no-store",
        redirect: "error",
      }),
    );
  }
});

test("版の省略・未知の引数・利用者偽装を拒否し、通信失敗を成功扱いしない", async () => {
  const fetcher = vi.fn(async () => {
    throw new Error("connection lost");
  });
  vi.stubGlobal("fetch", fetcher);
  const input = {
    guild_id: "111",
    idempotency_key: "key",
    event_id: 1,
    expected_version: "v",
    changes: {},
  };
  for (const invalid of [
    { ...input, expected_version: undefined },
    { ...input, confirm: true },
    { ...input, user_id: "other" },
    { ...input, guild_id: 111 },
    { ...input, changes: { start_at: "2099-09-13T00:00:00" } },
  ]) {
    const response = await call("update_event", invalid);
    expect(response.error ?? response.result?.isError).toBeTruthy();
  }
  expect(fetcher).not.toHaveBeenCalled();
  const response = await call("update_event", input);
  expect(response.result.isError).toBe(true);
  expect(response.result.content[0].text).toContain("同じキー");
});

test("競合の理由を構造化データで返す", async () => {
  const error = {
    error: "conflict",
    message: "operation expired; this key cannot be reused",
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json(error, { status: 409 })),
  );
  const response = await call("get_event_operation", {
    guild_id: "111",
    idempotency_key: "expired",
  });
  expect(response.result.isError).toBe(true);
  expect(response.result.structuredContent).toEqual({
    http_status: 409,
    ...error,
  });
});

/** 失敗時に AI へ返す文章 (理由と案内) */
async function failure(
  name: string,
  args: object,
  status: number,
  error: object,
) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => Response.json(error, { status })),
  );
  const { result } = await call(name, args);
  expect(result.isError).toBe(true);
  expect(result.structuredContent).toEqual({ http_status: status, ...error });
  return result.content.map((item: { text: string }) => item.text).join("\n");
}

const identity = { guild_id: "111", idempotency_key: "key" };
const timedEvent = {
  name: "予定",
  color: "#123456",
  start_at: "2099-09-13T10:00:00+09:00",
  end_at: "2099-09-13T11:00:00+09:00",
};
const target = { event_id: 1, expected_version: "v" };
const writes = [
  ["create_event", { ...identity, changes: timedEvent }],
  ["update_event", { ...identity, ...target, changes: { name: "変更" } }],
  ["delete_event", { ...identity, ...target }],
  ["create_events", { ...identity, events: [timedEvent] }],
  [
    "update_events",
    { ...identity, events: [{ ...target, changes: { name: "変更" } }] },
  ],
] as const;

test.each(writes)(
  "%s: 保存していないと確定した失敗では、照会ではなく直して送り直すよう案内する",
  async (name, input) => {
    for (const [status, error] of [
      [400, { error: "bad_request", message: "the role cannot be selected" }],
      [403, { error: "forbidden", message: "event editing is restricted" }],
    ] as const) {
      const text = await failure(name, input, status, error);
      expect(text).toContain(error.message);
      expect(text).toContain("何も保存していません");
      expect(text).toContain("同じキーで送り直");
      expect(text).not.toContain("get_event_operation");
    }
  },
);

test.each(writes)("%s: 5xxでは結果の照会を案内する", async (name, input) => {
  const text = await failure(name, input, 500, {
    error: "database_error",
    message: "database error",
  });
  expect(text).toContain("get_event_operation");
  expect(text).not.toContain("保存していません");
});

test("運営の照合待ちの予定では、やり直しを案内しない", async () => {
  const error = {
    error: "discord_unresolved",
    message: "Discord outcome is unknown",
  };
  const single = await failure("update_event", writes[1][1], 409, error);
  expect(single).toContain("運営の照合");
  expect(single).not.toContain("送り直");
  const bulk = await failure("update_events", writes[4][1], 409, error);
  expect(bulk).toContain("該当する予定を除いて");
});

test("照会そのものの失敗では、元の操作が保存されていないと断定しない", async () => {
  for (const status of [400, 401, 403, 404, 409, 503]) {
    const text = await failure("get_event_operation", identity, status, {
      error: "error",
      message: "reason",
    });
    expect(text).not.toContain("保存していません");
  }
});

test("本文がJSONでない4xxも、応答不明として扱わない", async () => {
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => new Response("denied", { status: 403 })),
  );
  const { result } = await call("create_event", writes[0][1]);
  expect(result.structuredContent).toEqual({ http_status: 403 });
  expect(result.content[1].text).toContain("何も保存していません");
});

test("文字数をRustと同じUnicode文字単位で検証し、キーはASCIIに限定する", async () => {
  const fetcher = vi.fn(async () =>
    Response.json({ database: "succeeded", discord: "not_required" }),
  );
  vi.stubGlobal("fetch", fetcher);
  const input = {
    guild_id: "111",
    idempotency_key: "key",
    changes: {
      name: "😀".repeat(32),
      description: "😀".repeat(1000),
      location: "😀".repeat(200),
      color: "#123456",
      start_at: "2099-09-13",
      end_at: "2099-09-13",
      is_all_day: true,
    },
  };
  expect((await call("create_event", input)).result.isError).toBeUndefined();
  expect(
    (
      await call("create_event", {
        ...input,
        changes: { ...input.changes, location: "Room: A" },
      })
    ).result.isError,
  ).toBeUndefined();
  fetcher.mockClear();
  for (const invalid of [
    { ...input, idempotency_key: "キー" },
    { ...input, changes: { ...input.changes, name: "😀".repeat(33) } },
    { ...input, changes: { ...input.changes, location: "😀".repeat(201) } },
    { ...input, changes: { ...input.changes, location: "javascript:x" } },
  ]) {
    const response = await call("create_event", invalid);
    expect(response.error ?? response.result?.isError).toBeTruthy();
  }
  expect(fetcher).not.toHaveBeenCalled();
});

test("終日フラグと日時形式を揃え、フラグ明示時は両日時を要求する", async () => {
  const fetcher = vi.fn(async () => Response.json({ database: "succeeded" }));
  vi.stubGlobal("fetch", fetcher);
  const identity = { guild_id: "111", idempotency_key: "dates" };
  const dates = { start_at: "2099-09-13", end_at: "2099-09-14" };
  const times = {
    start_at: "2099-09-13T10:00:00+09:00",
    end_at: "2099-09-13T11:00:00+09:00",
  };
  const required = { name: "予定", color: "#123456" };
  for (const changes of [
    dates,
    { is_all_day: false, ...dates },
    { is_all_day: true, ...times },
  ]) {
    const response = await call("create_event", {
      ...identity,
      changes: { ...required, ...changes },
    });
    expect(response.error ?? response.result?.isError).toBeTruthy();
  }
  for (const changes of [
    { is_all_day: true, ...times },
    { is_all_day: false, ...dates },
    { is_all_day: true, start_at: dates.start_at },
    { is_all_day: false, end_at: times.end_at },
  ]) {
    const response = await call("update_event", {
      ...identity,
      event_id: 1,
      expected_version: "v",
      changes,
    });
    expect(response.error ?? response.result?.isError).toBeTruthy();
  }
  expect(fetcher).not.toHaveBeenCalled();
  for (const changes of [
    times,
    { is_all_day: false, ...times },
    { is_all_day: true, ...dates },
  ]) {
    expect(
      (
        await call("create_event", {
          ...identity,
          changes: { ...required, ...changes },
        })
      ).result.isError,
    ).toBeUndefined();
  }
  for (const changes of [
    { start_at: dates.start_at },
    { end_at: times.end_at },
    { is_all_day: true, ...dates },
    { is_all_day: false, ...times },
  ]) {
    expect(
      (
        await call("update_event", {
          ...identity,
          event_id: 1,
          expected_version: "v",
          changes,
        })
      ).result.isError,
    ).toBeUndefined();
  }
});

test("一括操作は専用ルートへ全件を1回で渡し、件数とDiscord連携の指定を制限する", async () => {
  const data = { database: "succeeded", discord: "not_required", count: 2 };
  const fetcher = vi.fn(async () => Response.json(data));
  vi.stubGlobal("fetch", fetcher);
  const identity = { guild_id: "111", idempotency_key: "bulk" };
  const timed = {
    name: "予定",
    color: "#123456",
    start_at: "2099-09-13T10:00:00+09:00",
    end_at: "2099-09-13T11:00:00+09:00",
  };
  const allDay = {
    name: "終日",
    color: "#123456",
    is_all_day: true,
    start_at: "2099-09-13",
    end_at: "2099-09-14",
  };
  const change = {
    event_id: 1,
    expected_version: "v",
    changes: { description: null },
  };
  for (const [name, path, events] of [
    ["create_events", "create-many", [timed, allDay]],
    ["update_events", "update-many", [change, { ...change, event_id: 2 }]],
  ] as const) {
    const input = { ...identity, events };
    expect((await call(name, input)).result.structuredContent).toEqual(data);
    expect(fetcher).toHaveBeenLastCalledWith(
      expect.stringContaining(`/mcp/events/${path}`),
      expect.objectContaining({ body: JSON.stringify(input) }),
    );
  }
  fetcher.mockClear();
  for (const [name, events] of [
    ["create_events", []],
    ["create_events", Array(BULK_MAX_EVENTS + 1).fill(timed)],
    ["create_events", [timed, { ...timed, discord_scheduled_event: true }]],
    ["create_events", [timed, { ...timed, end_at: undefined }]],
    ["create_events", [{ ...timed, user_id: "other" }]],
    ["update_events", []],
    ["update_events", Array(BULK_MAX_EVENTS + 1).fill(change)],
    ["update_events", [{ ...change, expected_version: undefined }]],
    [
      "update_events",
      [{ ...change, changes: { discord_scheduled_event: null } }],
    ],
  ] as const) {
    const response = await call(name, { ...identity, events });
    expect(response.error ?? response.result?.isError).toBeTruthy();
  }
  expect(fetcher).not.toHaveBeenCalled();
});

test("一括操作の全件が文字数の上限いっぱいでも本文の上限に収まる", () => {
  const events = Array(BULK_MAX_EVENTS).fill({
    event_id: 2147483647,
    expected_version: `sha256-v1:${"x".repeat(43)}`,
    changes: {
      name: "名".repeat(32),
      description: "説".repeat(1000),
      location: "場".repeat(200),
      color: "#123456",
      is_all_day: false,
      start_at: "2099-09-13T10:00:00+09:00",
      end_at: "2099-09-13T11:00:00+09:00",
      notifications: Array(10).fill({ num: 100, unit: "minutes" }),
      notification_mentions: Array(10).fill({
        type: "user",
        id: "12345678901234567890",
      }),
    },
  });
  // 日本語を \uXXXX で送るクライアントもあるので、その大きさで確かめる
  const body = JSON.stringify({ events }).replace(
    /[^\x20-\x7e]/g,
    (char) => `\\u${char.charCodeAt(0).toString(16).padStart(4, "0")}`,
  );
  expect(body.length).toBeLessThan(MCP_MAX_BODY_BYTES);
});
