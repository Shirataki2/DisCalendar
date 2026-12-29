import { expect, test } from "@playwright/test";
import { BETTER_AUTH_SECRET, DATABASE_URL, WEB_URL } from "./env";
import { E2E_GUILDS, E2E_USER } from "./fixtures";
import { createExtraSession, sessionCookie } from "./seed";

// ログインとサーバー選択。セッションは global-setup.ts が DB に作った cookie で、Discord OAuth は通さない

test.describe("未ログイン", () => {
  // storageState を空にしてログインしていない状態にする
  test.use({ storageState: { cookies: [], origins: [] } });

  test("/dashboard はログイン画面へリダイレクトされる", async ({ page }) => {
    await page.goto("/dashboard");
    await expect(page).toHaveURL(/\/login$/);
    await expect(
      page.getByRole("button", { name: "Discordでログイン" }),
    ).toBeVisible();
  });

  test("通知のカレンダーへログイン後に戻る", async ({ page, context }) => {
    const destination = `/dashboard/${E2E_GUILDS.admin.id}`;
    // 戻り先ヘッダは閲覧者が送った値ではなく、実際のリクエストパスで上書きされる。
    await page.setExtraHTTPHeaders({
      "x-discalendar-return-to": "/dashboard/999",
    });
    await page.goto(destination);
    await expect(page).toHaveURL(
      `/login?returnTo=${encodeURIComponent(destination)}`,
    );

    const token = await createExtraSession(DATABASE_URL);
    await page.route("**/api/auth/sign-in/social", async (route) => {
      expect(route.request().postDataJSON().callbackURL).toBe(destination);
      // Discord OAuth の完了を模擬し、セッション作成後に指定されたカレンダーへ戻す。
      await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
      await route.fulfill({
        json: { redirect: true, url: `${WEB_URL}${destination}` },
      });
    });
    await page.getByRole("button", { name: "Discordでログイン" }).click();
    await expect(page).toHaveURL(destination);
    await expect(page.getByRole("table")).toBeVisible();
    await expect(page.getByText(E2E_GUILDS.admin.name)).toBeVisible();
  });

  test("ログインの戻り先に外部 URL を指定できない", async ({ page }) => {
    await page.goto("/login?returnTo=https%3A%2F%2Fexample.com");
    await page.route("**/api/auth/sign-in/social", (route) =>
      route.fulfill({ json: { redirect: false } }),
    );
    const request = page.waitForRequest("**/api/auth/sign-in/social");
    await page.getByRole("button", { name: "Discordでログイン" }).click();
    expect((await request).postDataJSON().callbackURL).toBe("/dashboard");
  });

  test("ログインに失敗すると理由が出て、戻り先を保ったままやり直せる", async ({
    page,
  }) => {
    const returnTo = `/dashboard/${E2E_GUILDS.admin.id}`;
    const login = `/login?returnTo=${encodeURIComponent(returnTo)}`;
    await page.goto(`${login}&error=state_mismatch`);
    const alert = page
      .getByRole("alert")
      .filter({ hasText: "ログインできませんでした" });
    await expect(alert).toContainText("もう一度お試しください");
    await expect(alert).toContainText("state_mismatch");

    await page.route("**/api/auth/sign-in/social", (route) =>
      route.fulfill({ json: { redirect: false } }),
    );
    const request = page.waitForRequest("**/api/auth/sign-in/social");
    await page.getByRole("button", { name: "Discordでログイン" }).click();
    expect((await request).postDataJSON()).toMatchObject({
      callbackURL: returnTo,
      errorCallbackURL: login,
    });
  });

  test("state を確認できない認可の戻りはログイン画面に理由を出す", async ({
    page,
  }) => {
    await page.goto("/api/auth/callback/discord?code=x&state=missing");
    await expect(page).toHaveURL(/\/login\?error=state_mismatch$/);
    await expect(page.getByText("ログインできませんでした")).toBeVisible();
  });

  test("ログイン画面からトップページや使い方へ移動できる", async ({ page }) => {
    await page.goto("/login");
    const header = page.getByRole("banner");
    // 自分自身を指すことになるので、ヘッダ右端の「ログイン」は出さない
    await expect(header.getByRole("link", { name: "ログイン" })).toHaveCount(0);
    await expect(
      page.getByRole("contentinfo").getByRole("link", { name: "使い方" }),
    ).toBeVisible();

    await header.getByRole("link", { name: "DisCalendar ホーム" }).click();
    await expect(page).toHaveURL("/");
  });
});

test.describe("ログイン済み", () => {
  test("認可の戻りが二重に届いてもエラーにせずサーバー一覧へ進む", async ({
    page,
  }) => {
    await page.goto("/login?error=state_mismatch");
    await expect(page).toHaveURL(/\/dashboard$/);
  });

  test("サーバー選択に Bot 参加済みのサーバーと招待できるサーバーが出る", async ({
    page,
  }) => {
    await page.goto("/dashboard");
    await expect(
      page.getByRole("heading", { name: "サーバーを選択" }),
    ).toBeVisible();
    // ヘッダにユーザー名
    await expect(page.getByText(E2E_USER.name)).toBeVisible();

    // Bot 参加済み → カレンダーへのリンク
    const admin = page.getByRole("link", { name: E2E_GUILDS.admin.name });
    await expect(admin).toHaveAttribute(
      "href",
      `/dashboard/${E2E_GUILDS.admin.id}`,
    );
    await expect(
      page.getByRole("link", { name: E2E_GUILDS.member.name }),
    ).toHaveAttribute("href", `/dashboard/${E2E_GUILDS.member.id}`);

    // 管理権限があって Bot 未参加 → 招待リンク (Discord の Bot 追加画面)
    await expect(
      page.getByRole("heading", { name: "Bot を招待できるサーバー" }),
    ).toBeVisible();
    const invitable = page.getByRole("link", {
      name: new RegExp(E2E_GUILDS.invitable.name),
    });
    await expect(invitable).toHaveAttribute(
      "href",
      new RegExp(
        `^https://discord\\.com/oauth2/authorize\\?.*guild_id=${E2E_GUILDS.invitable.id}`,
      ),
    );
    await expect(invitable).toHaveAttribute("target", "_blank");
  });

  test("サーバーを選ぶとそのカレンダーが開く", async ({ page }) => {
    await page.goto("/dashboard");
    await page.getByRole("link", { name: E2E_GUILDS.admin.name }).click();
    await expect(page).toHaveURL(`/dashboard/${E2E_GUILDS.admin.id}`);
    await expect(page.getByText(E2E_GUILDS.admin.name)).toBeVisible();
    // FullCalendar の月表示と「新規作成」
    await expect(page.getByRole("table")).toBeVisible();
    await expect(page.getByRole("tab", { name: "月" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByRole("button", { name: "新規作成" })).toBeEnabled();
  });

  test("ログアウトするとトップページに戻り、セッションが無効になる", async ({
    browser,
  }) => {
    // 共有のセッション (storageState) を消さないよう、このテスト専用のセッションでログインする
    const token = await createExtraSession(DATABASE_URL);
    const context = await browser.newContext({
      storageState: { cookies: [], origins: [] },
    });
    await context.addCookies([sessionCookie(token, BETTER_AUTH_SECRET)]);
    const page = await context.newPage();

    await page.goto("/dashboard");
    await expect(
      page.getByRole("heading", { name: "サーバーを選択" }),
    ).toBeVisible();
    // ログアウトはヘッダ右端のアカウントメニュー (アバター) のドロップダウンから
    await page.getByRole("button", { name: "アカウントメニュー" }).click();
    await page.getByRole("menuitem", { name: "ログアウト" }).click();
    // ログアウト後はトップページ (LP) に戻り、ヘッダの導線もログイン前のものになる
    await expect(page).toHaveURL("/");
    await expect(
      page.getByRole("banner").getByRole("link", { name: "ログイン" }),
    ).toBeVisible();
    // cookie が消えた / セッションが無効になったので開き直しても入れない
    await page.goto("/dashboard");
    await expect(page).toHaveURL(/\/login$/);
    await context.close();
  });
});
