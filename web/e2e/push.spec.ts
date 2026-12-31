import { expect, type Page, test } from "@playwright/test";
import { BETTER_AUTH_SECRET, DATABASE_URL, WEB_URL } from "./env";
import { E2E_GUILDS } from "./fixtures";
import { createAdminSession, createExtraSession, sessionCookie } from "./seed";

// 通知 API が無効な headless shell を避け、通常の Chromium の headless を使う。
test.use({ channel: "chromium" });

/**
 * プッシュサービスだけを代替する。購読は実物と同じく、再読み込みやログインし直した後もブラウザに残る。
 * endpoint はテストごとに分ける (1 つの endpoint は 1 人しか登録できない)
 */
async function fakePushService(page: Page, endpoint: string) {
  await page.addInitScript((endpoint) => {
    const KEY = "e2e-push-subscription";
    const current = () => {
      const saved = localStorage.getItem(KEY);
      if (!saved) return null;
      const json = JSON.parse(saved);
      return {
        endpoint: json.endpoint,
        options: {},
        toJSON: () => json,
        unsubscribe: async () => {
          localStorage.removeItem(KEY);
          return true;
        },
      } as unknown as PushSubscription;
    };
    PushManager.prototype.getSubscription = async () => current();
    PushManager.prototype.subscribe = async () => {
      const keys = await crypto.subtle.generateKey(
        { name: "ECDH", namedCurve: "P-256" },
        true,
        ["deriveBits"],
      );
      const publicKey = new Uint8Array(
        await crypto.subtle.exportKey("raw", keys.publicKey),
      );
      const encode = (bytes: Uint8Array) =>
        btoa(String.fromCharCode(...bytes))
          .replace(/\+/g, "-")
          .replace(/\//g, "_")
          .replace(/=+$/, "");
      localStorage.setItem(
        KEY,
        JSON.stringify({
          endpoint,
          keys: {
            p256dh: encode(publicKey),
            auth: encode(crypto.getRandomValues(new Uint8Array(16))),
          },
        }),
      );
      return current() as PushSubscription;
    };
  }, endpoint);
}

/** dev では Service Worker を自動登録しないため、テストからだけ実際の SW を登録する */
async function registerServiceWorker(page: Page) {
  await page.evaluate(async () => {
    await navigator.serviceWorker.register("/serwist/sw.js", { scope: "/" });
    await navigator.serviceWorker.ready;
  });
}

async function openPushSettings(page: Page) {
  await page.getByRole("button", { name: "アカウントメニュー" }).click();
  await page.getByRole("menuitem", { name: "プッシュ通知" }).click();
  return page.getByRole("dialog", { name: "プッシュ通知" });
}

// 通知の許可・Service Worker・購読 API は実物を使う。
test("通知範囲と端末の登録・再読込・解除", async ({ page, context }) => {
  await context.grantPermissions(["notifications"]);
  await fakePushService(page, "https://fcm.googleapis.com/fcm/send/e2e-device");
  // 途中で失敗して再試行したときも、同じ設定 (初めて使うときと同じ値) から始める
  const reset = await page.request.put("/local/api/users/@me/push-settings", {
    data: { scope: "off", personal: true },
  });
  expect(reset.status()).toBe(204);
  await page.goto(`/dashboard/${E2E_GUILDS.admin.id}`);
  await expect(page.getByRole("table")).toBeVisible();
  await context.grantPermissions(["notifications"], {
    origin: new URL(page.url()).origin,
  });
  expect(await page.evaluate(() => Notification.permission)).toBe("granted");
  await registerServiceWorker(page);
  const dialog = await openPushSettings(page);
  const personal = dialog.getByRole("checkbox", { name: "自分宛てのお知らせ" });
  const register = dialog.getByRole("button", { name: "この端末で受け取る" });
  // 予定の通知と自分宛てのお知らせは別々に選べる。両方オフの間だけ、端末を登録できない
  await expect(personal).toBeChecked();
  await expect(register).toBeEnabled();
  await expect(
    dialog.getByText("自分宛てのお知らせだけが届きます"),
  ).toBeVisible();
  await personal.click();
  await expect(personal).not.toBeChecked();
  await expect(register).toBeDisabled();
  await dialog.getByRole("radio", { name: "自分が作った予定だけ" }).click();
  await expect(
    dialog.getByRole("radio", { name: "自分が作った予定だけ" }),
  ).toBeChecked();
  await expect(personal).not.toBeChecked();
  await expect(register).toBeEnabled();
  await dialog.getByLabel("端末名").fill("E2E の端末");
  await register.click();
  await expect(
    dialog.getByRole("button", { name: "E2E の端末の登録を解除" }),
  ).toBeVisible();
  await page.screenshot({
    path: "/tmp/issue176-push-registered.png",
    animations: "disabled",
  });
  await page.reload();
  await openPushSettings(page);
  await expect(
    dialog.getByRole("radio", { name: "自分が作った予定だけ" }),
  ).toBeChecked();
  // 端末を登録しても、先にオフにした自分宛てのお知らせはオンに戻らない
  await expect(personal).not.toBeChecked();
  await dialog.getByRole("button", { name: "E2E の端末の登録を解除" }).click();
  await expect(dialog.getByText("登録された端末はありません。")).toBeVisible();
  await dialog.getByRole("radio", { name: "オフ", exact: true }).click();
  await expect(
    dialog.getByRole("radio", { name: "オフ", exact: true }),
  ).toBeChecked();
  await personal.click();
  await expect(personal).toBeChecked();
  await page.screenshot({
    path: "/tmp/issue176-push-settings.png",
    animations: "disabled",
  });
});

test("ログアウトせずに別のアカウントで入り直すと、前の人の購読を解除する", async ({
  page,
  context,
  playwright,
}) => {
  const endpoint = "https://fcm.googleapis.com/fcm/send/e2e-shared-device";
  await context.grantPermissions(["notifications"]);
  await fakePushService(page, endpoint);
  // dev は開くたびに Service Worker の登録を消すので、本番と同じく残す
  await page.addInitScript(() => {
    ServiceWorkerRegistration.prototype.unregister = async () => false;
  });
  /** ログアウトせずにセッションだけを入れ替える (Discord OAuth は通せない)。戻り値はこの端末の確認結果 */
  const logInAgain = async (token: string) => {
    await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
    const synced = page.waitForResponse(
      (response) =>
        response.url().endsWith("/users/@me/push-subscriptions") &&
        response.request().method() === "PUT",
    );
    await page.goto("/dashboard");
    return (await synced).json();
  };
  const subscribedEndpoint = () =>
    page.evaluate(async () => {
      const registration = await navigator.serviceWorker.getRegistration();
      const subscription = await registration?.pushManager.getSubscription();
      return subscription?.endpoint ?? null;
    });
  // ブラウザのログインを入れ替えた後も、前の人 (E2E_USER) として登録済みの端末を見る
  const owner = await playwright.request.newContext({
    baseURL: WEB_URL,
    storageState: await context.storageState(),
  });
  try {
    const reset = await owner.put("/local/api/users/@me/push-settings", {
      data: { scope: "off", personal: true },
    });
    expect(reset.status()).toBe(204);
    const deviceNames = async () => {
      const response = await owner.get(
        "/local/api/users/@me/push-subscriptions",
      );
      const { subscriptions } = await response.json();
      return subscriptions.map(
        (device: { device_name: string }) => device.device_name,
      );
    };

    await page.goto("/dashboard");
    await context.grantPermissions(["notifications"], {
      origin: new URL(page.url()).origin,
    });
    await registerServiceWorker(page);
    let dialog = await openPushSettings(page);
    await dialog.getByLabel("端末名").fill("共用 PC");
    await dialog.getByRole("button", { name: "この端末で受け取る" }).click();
    await expect(
      dialog.getByRole("button", { name: "共用 PCの登録を解除" }),
    ).toBeVisible();

    // 同じ人が入り直しただけなら、登録は残る
    expect(await logInAgain(await createExtraSession(DATABASE_URL))).toEqual({
      registered: true,
    });
    expect(await subscribedEndpoint()).toBe(endpoint);
    expect(await deviceNames()).toContain("共用 PC");

    // 別の人には、前の人の登録があったことを知らせずに購読だけを解除する
    expect(await logInAgain(await createAdminSession(DATABASE_URL))).toEqual({
      registered: false,
    });
    await expect.poll(subscribedEndpoint).toBeNull();
    // 前の人の登録は、別の人の操作では消えない
    expect(await deviceNames()).toContain("共用 PC");
    dialog = await openPushSettings(page);
    await expect(
      dialog.getByText("登録された端末はありません。"),
    ).toBeVisible();
  } finally {
    await owner.delete("/local/api/users/@me/push-subscriptions", {
      data: { endpoint },
    });
    await owner.dispose();
  }
});

test("ドロワーから通知設定を開けて、通知リンクの該当日を表示する", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(`/dashboard/${E2E_GUILDS.admin.id}?date=2027-02-03`);
  await expect(page.getByRole("table")).toBeVisible();
  await expect(page.getByText("2027年2月", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "メニュー", exact: true }).click();
  await page.getByRole("button", { name: "プッシュ通知", exact: true }).click();
  await expect(
    page.getByRole("dialog", { name: "プッシュ通知" }),
  ).toBeVisible();
  await expect(page.getByText(/iPhone \/ iPad では/)).toBeVisible();
  await page.screenshot({
    path: "/tmp/issue176-push-mobile.png",
    animations: "disabled",
  });
});

test("購読 API は未ログインのアクセスを拒否する", async ({
  playwright,
  baseURL,
}) => {
  const client = await playwright.request.newContext({
    baseURL,
    storageState: { cookies: [], origins: [] },
  });
  try {
    for (const [method, url, data] of [
      ["GET", "/local/api/users/@me/push-subscriptions", undefined],
      [
        "POST",
        "/local/api/users/@me/push-subscriptions",
        {
          endpoint: "https://fcm.googleapis.com/test",
          p256dh: "test",
          auth: "test",
          device_name: "端末",
        },
      ],
      [
        "PUT",
        "/local/api/users/@me/push-subscriptions",
        { endpoint: "https://fcm.googleapis.com/test", locale: "ja" },
      ],
      ["PUT", "/local/api/users/@me/push-settings", { scope: "all" }],
      ["PUT", "/local/api/users/@me/push-settings", { personal: true }],
      ["DELETE", "/local/api/users/@me/push-subscriptions/1", undefined],
      [
        "DELETE",
        "/local/api/users/@me/push-subscriptions",
        { endpoint: "https://fcm.googleapis.com/test" },
      ],
    ] as const) {
      const response = await client.fetch(url, { method, data });
      expect(response.status()).toBe(401);
    }
  } finally {
    await client.dispose();
  }
});
