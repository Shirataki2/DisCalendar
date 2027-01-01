import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { DOC_PAGES } from "./docs";

// 使い方ページの本文 (src/content/docs) の見出しとリンクの検査。MDX は描画せず、ソースの書き方だけを見る
const dirs = {
  ja: fileURLToPath(new URL("../content/docs/", import.meta.url)),
  en: fileURLToPath(new URL("../content/docs/en/", import.meta.url)),
};
const languages = ["ja", "en"] as const;
const slugs = DOC_PAGES.map((page) => page.slug);

const read = (language: (typeof languages)[number], slug: string) =>
  readFileSync(`${dirs[language]}${slug}.mdx`, "utf8");
const headingIds = (source: string) =>
  [...source.matchAll(/<H[2-4] id="([^"]+)">/g)].map((match) => match[1]);

describe("使い方ページの見出し", () => {
  it("検査の対象に漏れがない", () => {
    for (const language of languages) {
      const files = readdirSync(dirs[language])
        .filter((file) => file.endsWith(".mdx"))
        .map((file) => file.replace(/\.mdx$/, ""));
      expect(files.sort()).toEqual([...slugs].sort());
    }
  });

  it.each(slugs)("%s: 装飾の当たらない小文字の見出しタグを使わない", (slug) => {
    for (const language of languages) {
      expect(read(language, slug)).not.toMatch(/<h[1-6][\s>]/);
    }
  });

  it.each(slugs)("%s: 見出しの id が日英で揃い、重複しない", (slug) => {
    const ids = headingIds(read("ja", slug));
    expect(headingIds(read("en", slug))).toEqual(ids);
    expect(new Set(ids).size).toBe(ids.length);
  });

  it.each(slugs)("%s: #id 付きリンクの先に見出しがある", (slug) => {
    for (const language of languages) {
      const links = read(language, slug).matchAll(
        /\]\((?:\/docs\/([a-z-]+))?#([^)]+)\)/g,
      );
      for (const [link, target = slug, id] of links) {
        expect(headingIds(read(language, target)), link).toContain(id);
      }
    }
  });
});
