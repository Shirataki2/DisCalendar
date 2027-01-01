import { expect, type Page, test } from "@playwright/test";

// 使い方ページの id 付き見出し (#555)。公開ページなのでログインの有無は問わない

/** 見出しが固定ヘッダのすぐ下に見えている (隠れても、離れてもいない) */
async function expectBelowHeader(page: Page, id: string) {
  await expect(async () => {
    const gap = await page.evaluate((target) => {
      const heading = document.getElementById(target);
      const header = document.querySelector("header");
      if (!heading || !header) return null;
      return (
        heading.getBoundingClientRect().top -
        header.getBoundingClientRect().bottom
      );
    }, id);
    expect(gap).not.toBeNull();
    expect(gap).toBeGreaterThanOrEqual(0);
    expect(gap).toBeLessThanOrEqual(40);
  }).toPass();
}

for (const language of ["ja", "en"] as const) {
  for (const width of [390, 1280]) {
    test.describe(`使い方ページの見出しへのリンク (${language}, ${width}px)`, () => {
      test.beforeEach(async ({ page }) => {
        await page.addInitScript(
          (value) => localStorage.setItem("discalendar-language", value),
          language,
        );
        await page.setViewportSize({ width, height: 844 });
      });

      test("#id 付きの URL を直接開くと、その見出しが見える", async ({
        page,
      }) => {
        await page.goto("/docs/calendar#discord-event");
        await expect(
          page.locator(`article > div[lang=${language}]`),
        ).toBeVisible();
        await expectBelowHeader(page, "discord-event");
        // ほかの見出しと同じ装飾が当たっている
        await expect(page.locator("#discord-event")).toHaveCSS(
          "font-size",
          "18px",
        );
      });

      test("ページ内のリンクは同じタブで開き、別のページから戻れる", async ({
        page,
        context,
      }) => {
        await page.goto("/docs/edit");
        const content = page.locator(`article > div[lang=${language}]`);
        // 2 度目は URL が変わらないが、同じように移動する
        for (let count = 0; count < 2; count++) {
          await content.locator('a[href="#restore"]').first().click();
          await expect(page).toHaveURL(/\/docs\/edit#restore$/);
          await expectBelowHeader(page, "restore");
        }
        expect(context.pages()).toHaveLength(1);

        await content
          .locator('a[href="/docs/calendar#discord-cover"]')
          .first()
          .click();
        await expect(page).toHaveURL(/\/docs\/calendar#discord-cover$/);
        await expectBelowHeader(page, "discord-cover");

        await page.goBack();
        await expect(page).toHaveURL(/\/docs\/edit#restore$/);
        await expect(page.locator("#restore")).toBeVisible();
      });
    });
  }
}
