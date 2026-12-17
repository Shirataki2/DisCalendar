import { describe, expect, it } from "vitest";
import type { PublicAnnouncement } from "@/lib/api/types";
import {
  announcementBody,
  announcementStatus,
  DISMISSED_MAX,
  dismissAnnouncement,
  isAllowedAnnouncementLink,
  isoToJstInput,
  jstInputToIso,
  nextAnnouncementChange,
  readDismissed,
  visibleAnnouncements,
} from "./announcements";

/** テスト用の最小限の Storage (Vitest は node 環境なので localStorage が無い) */
function memoryStorage(initial: Record<string, string> = {}): Storage {
  const data = new Map(Object.entries(initial));
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (key) => data.get(key) ?? null,
    key: (index) => [...data.keys()][index] ?? null,
    removeItem: (key) => {
      data.delete(key);
    },
    setItem: (key, value) => {
      data.set(key, value);
    },
  };
}

function throwingStorage(): Storage {
  const fail = () => {
    throw new Error("blocked");
  };
  return {
    length: 0,
    clear: fail,
    getItem: fail,
    key: fail,
    removeItem: fail,
    setItem: fail,
  };
}

const NOW = Date.parse("2026-12-20T03:00:00+09:00");

function announcement(
  overrides: Partial<PublicAnnouncement> = {},
): PublicAnnouncement {
  return {
    id: 1,
    kind: "maintenance",
    body: "メンテナンスのお知らせ",
    body_en: null,
    link_url: null,
    starts_at: "2026-12-19T15:00:00Z",
    ends_at: "2026-12-19T19:00:00Z",
    dismissible: true,
    revision: 1,
    ...overrides,
  };
}

describe("閉じた記録", () => {
  it("id と revision の組で記録し、revision が変われば出し直す", () => {
    const storage = memoryStorage();
    const first = announcement();
    expect(visibleAnnouncements([first], readDismissed(storage), NOW)).toEqual([
      first,
    ]);

    dismissAnnouncement(first, [], storage);
    expect(readDismissed(storage)).toEqual(["1:1"]);
    expect(visibleAnnouncements([first], readDismissed(storage), NOW)).toEqual(
      [],
    );

    const reshown = announcement({ revision: 2 });
    expect(
      visibleAnnouncements([reshown], readDismissed(storage), NOW),
    ).toEqual([reshown]);
  });

  it("閉じられないお知らせは記録があっても出す", () => {
    const pinned = announcement({ dismissible: false });
    expect(visibleAnnouncements([pinned], ["1:1"], NOW)).toEqual([pinned]);
  });

  it("同じものを二度閉じても重複させず、古い記録から捨てる", () => {
    const storage = memoryStorage();
    for (let id = 1; id <= DISMISSED_MAX + 5; id++) {
      dismissAnnouncement(announcement({ id }), [], storage);
    }
    dismissAnnouncement(announcement({ id: DISMISSED_MAX + 5 }), [], storage);
    const keys = readDismissed(storage);
    expect(keys).toHaveLength(DISMISSED_MAX);
    expect(keys[0]).toBe("6:1");
    expect(keys.at(-1)).toBe(`${DISMISSED_MAX + 5}:1`);
  });

  it("保存できない環境でも、続けて閉じたものを画面の記録に積む", () => {
    const storage = throwingStorage();
    const afterFirst = dismissAnnouncement(
      announcement({ id: 1 }),
      [],
      storage,
    );
    const afterSecond = dismissAnnouncement(
      announcement({ id: 2 }),
      afterFirst,
      storage,
    );
    expect(afterSecond).toEqual(["1:1", "2:1"]);
    expect(
      visibleAnnouncements(
        [announcement({ id: 1 }), announcement({ id: 2 })],
        afterSecond,
        NOW,
      ),
    ).toEqual([]);
  });

  it("保存済みの記録と画面の記録を重複なく合わせる", () => {
    const storage = memoryStorage({
      "discalendar-dismissed-announcements": '["1:1"]',
    });
    expect(
      dismissAnnouncement(announcement({ id: 3 }), ["1:1", "2:1"], storage),
    ).toEqual(["1:1", "2:1", "3:1"]);
    expect(readDismissed(storage)).toEqual(["1:1", "2:1", "3:1"]);
  });

  it("壊れた保存値や保存できない環境でも例外にしない", () => {
    expect(
      readDismissed(
        memoryStorage({ "discalendar-dismissed-announcements": "{" }),
      ),
    ).toEqual([]);
    expect(
      readDismissed(
        memoryStorage({
          "discalendar-dismissed-announcements": '["1:1", 2, null]',
        }),
      ),
    ).toEqual(["1:1"]);
    expect(readDismissed(throwingStorage())).toEqual([]);
    expect(dismissAnnouncement(announcement(), [], throwingStorage())).toEqual([
      "1:1",
    ]);
    expect(readDismissed(undefined)).toEqual([]);
  });
});

describe("表示期間", () => {
  it("開始前と終了後は出さない (api のキャッシュ中に終わったものも含む)", () => {
    const list = [
      announcement({ id: 1 }),
      announcement({ id: 2, starts_at: "2026-12-19T19:00:00Z" }),
      announcement({ id: 3, ends_at: "2026-12-19T18:00:00Z" }),
      announcement({ id: 4, ends_at: null }),
    ];
    expect(visibleAnnouncements(list, [], NOW).map((a) => a.id)).toEqual([
      1, 4,
    ]);
  });

  it("次に表示の有無が変わる時刻 (最も近い未来の開始・終了日時) を返す", () => {
    expect(
      nextAnnouncementChange(
        [
          announcement({ ends_at: "2026-12-19T20:00:00Z" }),
          announcement({ ends_at: "2026-12-19T18:30:00Z" }),
          announcement({ ends_at: null }),
          // 過去の時刻は対象外
          announcement({ ends_at: "2026-12-19T17:00:00Z" }),
        ],
        NOW,
      ),
    ).toBe(Date.parse("2026-12-19T18:30:00Z"));
    expect(
      nextAnnouncementChange(
        [announcement({ starts_at: "2026-12-19T18:10:00Z", ends_at: null })],
        NOW,
      ),
    ).toBe(Date.parse("2026-12-19T18:10:00Z"));
    expect(
      nextAnnouncementChange([announcement({ ends_at: null })], NOW),
    ).toBeNull();
  });

  it("管理コンソールでは予約中・公開中・終了済みに分ける", () => {
    expect(
      announcementStatus(
        announcement({ starts_at: "2026-12-19T19:00:00Z" }),
        NOW,
      ),
    ).toBe("scheduled");
    expect(announcementStatus(announcement(), NOW)).toBe("active");
    expect(announcementStatus(announcement({ ends_at: null }), NOW)).toBe(
      "active",
    );
    expect(
      announcementStatus(
        announcement({ ends_at: "2026-12-19T18:00:00Z" }),
        NOW,
      ),
    ).toBe("ended");
    // 予約中に終了した (開始 = 終了) ものは終了済み
    expect(
      announcementStatus(
        announcement({
          starts_at: "2026-12-19T17:00:00Z",
          ends_at: "2026-12-19T17:00:00Z",
        }),
        NOW,
      ),
    ).toBe("ended");
  });
});

describe("本文の言語", () => {
  it("英語表示では英語の本文を、無ければ日本語の本文を出す", () => {
    const withEnglish = announcement({ body_en: "Maintenance notice" });
    expect(announcementBody(withEnglish, "en")).toEqual({
      text: "Maintenance notice",
      lang: "en",
    });
    expect(announcementBody(withEnglish, "ja")).toEqual({
      text: "メンテナンスのお知らせ",
      lang: "ja",
    });
    expect(announcementBody(announcement(), "en")).toEqual({
      text: "メンテナンスのお知らせ",
      lang: "ja",
    });
  });
});

describe("リンク先", () => {
  it("http(s) の URL とサイト内のパスだけを許す (api と同じ条件)", () => {
    for (const ok of [
      "https://discalendar.app/docs",
      "http://example.com",
      "/docs/maintenance?from=banner#top",
      "/",
    ]) {
      expect(isAllowedAnnouncementLink(ok)).toBe(true);
    }
    for (const ng of [
      "javascript:alert(1)",
      "data:text/html,hi",
      "//evil.example.com",
      "/\\evil.example.com",
      "mailto:support@example.com",
      "https://",
      "docs",
      "https://example.com/a b",
    ]) {
      expect(isAllowedAnnouncementLink(ng)).toBe(false);
    }
  });
});

describe("JST の入力", () => {
  it("ブラウザのタイムゾーンに関係なく JST の壁時計で変換する", () => {
    expect(isoToJstInput("2026-12-19T18:00:00Z")).toBe("2026-12-20T03:00");
    expect(isoToJstInput("2026-12-31T15:30:00.000Z")).toBe("2027-01-01T00:30");
    expect(isoToJstInput("invalid")).toBe("");
    expect(jstInputToIso("2026-12-20T03:00")).toBe("2026-12-20T03:00:00+09:00");
    expect(jstInputToIso("2026-12-20T03:00:15")).toBe(
      "2026-12-20T03:00:15+09:00",
    );
    expect(jstInputToIso("")).toBeNull();
    expect(jstInputToIso("2026-12-20")).toBeNull();
    // 往復で同じ時刻に戻る
    const iso = jstInputToIso(isoToJstInput("2026-12-19T18:00:00Z")) ?? "";
    expect(new Date(iso).toISOString()).toBe("2026-12-19T18:00:00.000Z");
  });
});
