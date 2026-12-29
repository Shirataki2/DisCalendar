import { betterAuth } from "better-auth";
import { memoryAdapter } from "better-auth/adapters/memory";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// Discord の OAuth の往復を、本番と同じ設定 (lib/auth.ts) とメモリ上の DB で通す。Discord の応答だけ差し替える
const ORIGIN = "http://localhost:3000";
const DISCORD_ID = "222222222222222222";
type Row = Record<string, unknown>;

let profile: Row;
let db: Record<"user" | "session" | "account" | "verification", Row[]>;

beforeEach(() => {
  vi.stubEnv("DISCORD_CLIENT_ID", "test-client");
  vi.stubEnv("DISCORD_CLIENT_SECRET", "test-secret");
  vi.resetModules();
  db = { user: [], session: [], account: [], verification: [] };
  profile = {
    id: DISCORD_ID,
    username: "phone-only",
    global_name: "電話番号だけの人",
    avatar: null,
    discriminator: "0",
    email: null,
    verified: false,
  };
  vi.stubGlobal("fetch", async (input: RequestInfo | URL) => {
    const url = decodeURIComponent(
      input instanceof Request ? input.url : String(input),
    );
    if (url === "https://discord.com/api/oauth2/token")
      return Response.json({
        access_token: "access",
        refresh_token: "refresh",
        token_type: "Bearer",
        expires_in: 3600,
        scope: "identify email guilds",
      });
    if (url === "https://discord.com/api/users/@me")
      return Response.json(profile);
    throw new Error(`想定外の通信: ${url}`);
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

async function createAuth() {
  const { baseAuthOptions } = await import("./auth");
  return betterAuth({
    ...baseAuthOptions,
    database: memoryAdapter(db),
    baseURL: ORIGIN,
    secret: "test-secret-test-secret-test-secret",
    logger: { disabled: true },
  });
}

type Auth = Awaited<ReturnType<typeof createAuth>>;

async function startSignIn(auth: Auth) {
  const res = await auth.handler(
    new Request(`${ORIGIN}/api/auth/sign-in/social`, {
      method: "POST",
      headers: { "content-type": "application/json", origin: ORIGIN },
      body: JSON.stringify({
        provider: "discord",
        callbackURL: "/dashboard/123",
        errorCallbackURL: "/login?returnTo=%2Fdashboard%2F123",
      }),
    }),
  );
  expect(res.status).toBe(200);
  const { url } = (await res.json()) as { url: string };
  return {
    state: new URL(url).searchParams.get("state") as string,
    cookie: res.headers
      .getSetCookie()
      .map((c) => c.split(";")[0])
      .join("; "),
  };
}

async function callback(auth: Auth, query: string, cookie = "") {
  const res = await auth.handler(
    new Request(`${ORIGIN}/api/auth/callback/discord?${query}`, {
      headers: { cookie },
    }),
  );
  return {
    location: res.headers.get("location"),
    cookies: res.headers.getSetCookie().join("\n"),
  };
}

async function signIn(auth: Auth) {
  const { state, cookie } = await startSignIn(auth);
  return callback(auth, `code=ok&state=${state}`, cookie);
}

describe("Discord ログイン", () => {
  it("メールアドレスのないアカウントでもログインでき、2 回目も同じ利用者になる", async () => {
    const auth = await createAuth();
    for (let i = 0; i < 2; i++) {
      const result = await signIn(auth);
      expect(result.location).toBe("/dashboard/123");
      expect(result.cookies).toContain("better-auth.session_token=");
    }
    expect(db.user).toHaveLength(1);
    expect(db.user[0]).toMatchObject({
      email: `${DISCORD_ID}@discord.invalid`,
      emailVerified: false,
    });
    expect(db.account).toHaveLength(1);
  });

  it("あとからメールアドレスを登録しても同じ利用者としてログインできる", async () => {
    const auth = await createAuth();
    await signIn(auth);
    profile = { ...profile, email: "later@example.test", verified: true };
    expect((await signIn(auth)).location).toBe("/dashboard/123");
    expect(db.user).toHaveLength(1);
  });

  it("メールアドレスがあればその値を保存する", async () => {
    profile = { ...profile, email: "user@example.test", verified: true };
    await signIn(await createAuth());
    expect(db.user[0]).toMatchObject({
      email: "user@example.test",
      emailVerified: true,
    });
  });

  it("認可をキャンセルすると、戻り先を保ったままログイン画面に理由を渡す", async () => {
    const auth = await createAuth();
    const { state, cookie } = await startSignIn(auth);
    const result = await callback(
      auth,
      `error=access_denied&state=${state}`,
      cookie,
    );
    expect(result.location).toBe(
      "/login?returnTo=%2Fdashboard%2F123&error=access_denied",
    );
  });

  it("state を確認できないときもログイン画面に理由を渡す", async () => {
    const result = await callback(await createAuth(), "code=ok&state=missing");
    expect(result.location).toBe("/login?error=state_mismatch");
  });
});
