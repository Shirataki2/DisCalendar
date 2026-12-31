import { afterEach, describe, expect, it } from "vitest";
import {
  type ExportableEvent,
  eventIcsPath,
  eventPagePath,
  googleCalendarUrl,
  isMobileUserAgent,
  jstToInstant,
  MAX_CALENDAR_URL_LENGTH,
  outlookCalendarUrl,
  sharedEventIcsPath,
  sharePagePath,
} from "./add-to-calendar";

const GUILD = "123456789012345678";
const TOKEN =
  "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
const LINK = `https://discalendar.app/dashboard/${GUILD}?date=2026-08-22&event=42`;
const SHARE_LINK = `https://discalendar.app/share/${TOKEN}`;
/** 説明 (HTML として渡す) の中でのリンク。& は &amp; になり、表示では & に戻る */
const LINK_IN_BODY = LINK.replace(/&/g, "&amp;");

const timed: ExportableEvent = {
  name: "週次定例",
  description: "議題を持ち寄る",
  location: "会議室 A",
  is_all_day: false,
  start_at: "2026-08-22T10:00:00",
  end_at: "2026-08-22T12:00:00",
};

const allDay = (start: string, end: string): ExportableEvent => ({
  name: "合宿",
  description: null,
  location: null,
  is_all_day: true,
  start_at: `${start}T00:00:00`,
  end_at: `${end}T00:00:00`,
});

/** クエリを復号して読む (値の中身の検証用。エンコードそのものは URL の文字列で確かめる) */
const paramsOf = (url: string) => new URL(url).searchParams;

const originalTz = process.env.TZ;
afterEach(() => {
  if (originalTz === undefined) delete process.env.TZ;
  else process.env.TZ = originalTz;
});

describe("jstToInstant", () => {
  it("タイムゾーンなしの日時を JST (+09:00) として読む", () => {
    expect(jstToInstant("2026-08-22T10:00:00").toISOString()).toBe(
      "2026-08-22T01:00:00.000Z",
    );
    // JST の未明は UTC では前日 (年もまたぐ)
    expect(jstToInstant("2026-01-01T00:30:00").toISOString()).toBe(
      "2025-12-31T15:30:00.000Z",
    );
    // 秒が無い形・小数秒付きも読める
    expect(jstToInstant("2026-08-22T10:00").toISOString()).toBe(
      "2026-08-22T01:00:00.000Z",
    );
    expect(jstToInstant("2026-08-22T10:00:00.123456").toISOString()).toBe(
      "2026-08-22T01:00:00.000Z",
    );
  });

  it("日時でない値は例外にする", () => {
    expect(() => jstToInstant("2026-08-22")).toThrow();
    expect(() => jstToInstant("")).toThrow();
  });
});

describe("googleCalendarUrl", () => {
  it("予定作成画面の URL を、時刻を UTC にして組み立てる", () => {
    const url = googleCalendarUrl(timed, LINK);
    expect(
      url.startsWith(
        "https://calendar.google.com/calendar/render?action=TEMPLATE&",
      ),
    ).toBe(true);
    // 開始・終了の両方に Z が付く (片方だけだと UTC として読まれない)
    expect(url).toContain("&dates=20260822T010000Z%2F20260822T030000Z&");
    const params = paramsOf(url);
    expect(params.get("text")).toBe("週次定例");
    expect(params.get("location")).toBe("会議室 A");
    expect(params.get("details")).toBe(
      `議題を持ち寄る<br><br>DisCalendar: ${LINK_IN_BODY}`,
    );
  });

  it("日をまたぐ予定は、開始も終了もその瞬間のまま渡す", () => {
    const url = googleCalendarUrl(
      {
        ...timed,
        start_at: "2026-08-22T23:00:00",
        end_at: "2026-08-23T02:00:00",
      },
      LINK,
    );
    expect(paramsOf(url).get("dates")).toBe(
      "20260822T140000Z/20260822T170000Z",
    );
  });

  it("JST の未明に始まる予定は UTC では前日になる", () => {
    const url = googleCalendarUrl(
      {
        ...timed,
        start_at: "2027-01-01T00:30:00",
        end_at: "2027-01-01T08:59:59",
      },
      LINK,
    );
    expect(paramsOf(url).get("dates")).toBe(
      "20261231T153000Z/20261231T235959Z",
    );
  });

  it("終了が開始以前の予定は長さ 0 にする", () => {
    const same = googleCalendarUrl(
      { ...timed, end_at: "2026-08-22T10:00:00" },
      LINK,
    );
    expect(paramsOf(same).get("dates")).toBe(
      "20260822T010000Z/20260822T010000Z",
    );
    const reversed = googleCalendarUrl(
      { ...timed, end_at: "2026-08-22T09:00:00" },
      LINK,
    );
    expect(paramsOf(reversed).get("dates")).toBe(
      "20260822T010000Z/20260822T010000Z",
    );
  });

  it("終日予定は日付だけで渡し、終了日は最終日の翌日 (排他的) にする", () => {
    // 1 日だけ
    expect(
      paramsOf(googleCalendarUrl(allDay("2026-08-22", "2026-08-22"), LINK)).get(
        "dates",
      ),
    ).toBe("20260822/20260823");
    // 月と年をまたぐ 3 日間
    expect(
      paramsOf(googleCalendarUrl(allDay("2026-12-30", "2027-01-01"), LINK)).get(
        "dates",
      ),
    ).toBe("20261230/20270102");
    // うるう日が最終日
    expect(
      paramsOf(googleCalendarUrl(allDay("2028-02-28", "2028-02-29"), LINK)).get(
        "dates",
      ),
    ).toBe("20280228/20280301");
    // 終了日が開始日より前でも 1 日分にする
    expect(
      paramsOf(googleCalendarUrl(allDay("2026-08-22", "2026-08-20"), LINK)).get(
        "dates",
      ),
    ).toBe("20260822/20260823");
  });

  it("説明と場所が無ければ、予定へのリンクだけを説明に入れ、場所は付けない", () => {
    const url = googleCalendarUrl(
      { ...timed, description: null, location: null },
      SHARE_LINK,
    );
    const params = paramsOf(url);
    expect(params.get("details")).toBe(`DisCalendar: ${SHARE_LINK}`);
    expect(params.has("location")).toBe(false);
    // 空白だけの説明・場所も無いものとして扱う
    const blank = paramsOf(
      googleCalendarUrl(
        { ...timed, description: " \n ", location: "  " },
        SHARE_LINK,
      ),
    );
    expect(blank.get("details")).toBe(`DisCalendar: ${SHARE_LINK}`);
    expect(blank.has("location")).toBe(false);
  });

  it("記号をエンコードし、区切りとして読まれないようにする", () => {
    const name = 'A&B <c> #1 + 100% "q" ?=/';
    const url = googleCalendarUrl(
      { ...timed, name, location: "https://example.com/a?b=1&c=2#top" },
      LINK,
    );
    const params = paramsOf(url);
    expect(params.get("text")).toBe(name);
    expect(params.get("location")).toBe("https://example.com/a?b=1&c=2#top");
    // クエリの区切り (& と #) は値の中に生のまま残らない
    const query = url.slice(url.indexOf("?") + 1);
    expect(query).not.toContain("#");
    expect(query.split("&").map((pair) => pair.split("=")[0])).toEqual([
      "action",
      "text",
      "dates",
      "details",
      "location",
    ]);
    // 空白は + ではなく %20 (+ を空白として読まないサービスがある)。値の + は %2B
    expect(url).toContain("A%26B%20%3Cc%3E%20%231%20%2B%20100%25");
    expect(url).not.toMatch(/[ +]/);
  });

  it("説明は HTML として読まれるので、記号をエスケープし改行を <br> にする", () => {
    const url = googleCalendarUrl(
      {
        ...timed,
        description:
          "資料: <https://example.com/doc>\r\nA & B\n\n<script>alert(1)</script>",
      },
      LINK,
    );
    expect(paramsOf(url).get("details")).toBe(
      "資料: &lt;https://example.com/doc&gt;<br>A &amp; B<br><br>" +
        `&lt;script&gt;alert(1)&lt;/script&gt;<br><br>DisCalendar: ${LINK_IN_BODY}`,
    );
  });
});

describe("outlookCalendarUrl", () => {
  it("Outlook.com の予定作成画面の URL を、時刻を UTC にして組み立てる", () => {
    const url = outlookCalendarUrl(timed, LINK);
    expect(
      url.startsWith(
        "https://outlook.live.com/calendar/0/deeplink/compose?path=%2Fcalendar%2Faction%2Fcompose&rru=addevent&",
      ),
    ).toBe(true);
    expect(url).toContain(
      "&startdt=2026-08-22T01%3A00%3A00Z&enddt=2026-08-22T03%3A00%3A00Z&",
    );
    const params = paramsOf(url);
    expect(params.has("allday")).toBe(false);
    expect(params.get("subject")).toBe("週次定例");
    expect(params.get("location")).toBe("会議室 A");
    expect(params.get("body")).toBe(
      `議題を持ち寄る<br><br>DisCalendar: ${LINK_IN_BODY}`,
    );
  });

  it("終日予定は allday=true と日付で渡す。終了日は PC では排他的、スマートフォンでは最終日", () => {
    const event = allDay("2026-12-30", "2027-01-01");
    const desktop = paramsOf(outlookCalendarUrl(event, LINK));
    expect(desktop.get("allday")).toBe("true");
    expect(desktop.get("startdt")).toBe("2026-12-30");
    expect(desktop.get("enddt")).toBe("2027-01-02");
    const mobile = paramsOf(outlookCalendarUrl(event, LINK, { mobile: true }));
    expect(mobile.get("allday")).toBe("true");
    expect(mobile.get("startdt")).toBe("2026-12-30");
    expect(mobile.get("enddt")).toBe("2027-01-01");
    // 1 日だけの予定
    const oneDay = allDay("2026-08-22", "2026-08-22");
    expect(paramsOf(outlookCalendarUrl(oneDay, LINK)).get("enddt")).toBe(
      "2026-08-23",
    );
    expect(
      paramsOf(outlookCalendarUrl(oneDay, LINK, { mobile: true })).get("enddt"),
    ).toBe("2026-08-22");
  });

  it("時刻指定の予定は端末の種類で変わらない", () => {
    expect(outlookCalendarUrl(timed, LINK, { mobile: true })).toBe(
      outlookCalendarUrl(timed, LINK),
    );
  });
});

describe("端末のタイムゾーン", () => {
  // 日本以外の端末で開いても同じ URL になる (端末のローカル時刻として読むと、ここで結果が変わる)
  const zones = [
    "Asia/Tokyo",
    "UTC",
    "America/New_York",
    "Pacific/Kiritimati", // UTC+14
    "Pacific/Pago_Pago", // UTC-11
    "Asia/Kolkata", // UTC+5:30
  ];
  const events = [
    timed,
    {
      ...timed,
      start_at: "2026-03-08T16:00:00",
      end_at: "2026-03-08T16:30:00",
    }, // 米国の夏時間の切り替え時刻
    allDay("2026-08-22", "2026-08-22"),
    allDay("2026-12-30", "2027-01-01"),
    allDay("2026-03-08", "2026-03-09"),
  ];
  const build = () =>
    events.flatMap((event) => [
      googleCalendarUrl(event, LINK),
      outlookCalendarUrl(event, LINK),
      outlookCalendarUrl(event, LINK, { mobile: true }),
    ]);

  it("どのタイムゾーンでも同じ URL になる", () => {
    process.env.TZ = "Asia/Tokyo";
    const expected = build();
    const offsets = new Set<number>();
    for (const zone of zones) {
      process.env.TZ = zone;
      // TZ の切り替えが効いていることを確かめる (効いていなければ、この検証は意味を持たない)
      offsets.add(new Date(2026, 7, 22, 10).getTime());
      expect(build(), zone).toEqual(expected);
    }
    expect(offsets.size).toBe(zones.length);
  });
});

describe("URL の長さ", () => {
  const detailsOf = (url: string) =>
    paramsOf(url).get("details") ?? paramsOf(url).get("body") ?? "";

  it("長い説明は上限に収まるまで切り詰め、予定へのリンクは残す", () => {
    const long = { ...timed, description: "あ".repeat(1000) };
    for (const url of [
      googleCalendarUrl(long, LINK),
      outlookCalendarUrl(long, LINK),
    ]) {
      expect(url.length).toBeLessThanOrEqual(MAX_CALENDAR_URL_LENGTH);
      // 上限いっぱいまで使う (日本語 1 文字は 9 文字ぶん)
      expect(url.length).toBeGreaterThan(MAX_CALENDAR_URL_LENGTH - 9);
      const details = detailsOf(url);
      expect(details).toMatch(/^あ+…<br><br>DisCalendar: /);
      expect(details.endsWith(LINK_IN_BODY)).toBe(true);
      const params = paramsOf(url);
      expect(params.get("text") ?? params.get("subject")).toBe("週次定例");
      expect(params.get("location")).toBe("会議室 A");
    }
  });

  it("上限に収まる説明は切らない", () => {
    const description = "あ".repeat(300);
    const url = googleCalendarUrl({ ...timed, description }, LINK);
    expect(url.length).toBeLessThanOrEqual(MAX_CALENDAR_URL_LENGTH);
    expect(detailsOf(url)).toBe(
      `${description}<br><br>DisCalendar: ${LINK_IN_BODY}`,
    );
  });

  it("絵文字 (サロゲートペア) の途中では切らない", () => {
    const url = googleCalendarUrl(
      { ...timed, description: "😀".repeat(1000) },
      LINK,
    );
    expect(url.length).toBeLessThanOrEqual(MAX_CALENDAR_URL_LENGTH);
    expect(detailsOf(url)).toMatch(/^(?:😀)+…<br><br>DisCalendar: /u);
  });

  it("エスケープで伸びる記号や改行ばかりの説明でも収まる", () => {
    for (const description of ["<&>".repeat(333), "a\n".repeat(500)]) {
      const url = outlookCalendarUrl({ ...timed, description }, LINK);
      expect(url.length).toBeLessThanOrEqual(MAX_CALENDAR_URL_LENGTH);
      expect(detailsOf(url).endsWith(`DisCalendar: ${LINK_IN_BODY}`)).toBe(
        true,
      );
    }
  });

  it("タイトル・場所・リンクが最大でも、説明を切れば収まる", () => {
    const url = googleCalendarUrl(
      {
        ...timed,
        name: "😀".repeat(32),
        description: "😀".repeat(1000),
        location: "😀".repeat(200),
      },
      SHARE_LINK,
    );
    expect(url.length).toBeLessThanOrEqual(MAX_CALENDAR_URL_LENGTH);
    const params = paramsOf(url);
    expect(params.get("text")).toBe("😀".repeat(32));
    expect(params.get("location")).toBe("😀".repeat(200));
    expect(detailsOf(url)).toMatch(/^(?:😀)+…<br><br>DisCalendar: /u);
    expect(detailsOf(url).endsWith(SHARE_LINK)).toBe(true);
  });

  it("場所だけで上限を超えるときは、説明を落として場所を切り詰める", () => {
    // 場所は 200 文字までなので通常は起きない。上限を超えるデータが来ても URL を壊さないための保険
    const url = googleCalendarUrl(
      { ...timed, description: "説明", location: "あ".repeat(600) },
      LINK,
    );
    expect(url.length).toBeLessThanOrEqual(MAX_CALENDAR_URL_LENGTH);
    const params = paramsOf(url);
    expect(params.get("location")).toMatch(/^あ+…$/);
    expect(params.get("details")).toBe(`DisCalendar: ${LINK_IN_BODY}`);
  });
});

describe("isMobileUserAgent", () => {
  it("Android と iOS / iPadOS をスマートフォン・タブレットとして扱う", () => {
    expect(
      isMobileUserAgent(
        "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Mobile/15E148 Safari/604.1",
        5,
      ),
    ).toBe(true);
    expect(
      isMobileUserAgent(
        "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36",
        5,
      ),
    ).toBe(true);
    // iPadOS の Safari は Mac の UA を名乗る。タッチの点数で見分ける
    const mac =
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.5 Safari/605.1.15";
    expect(isMobileUserAgent(mac, 5)).toBe(true);
    expect(isMobileUserAgent(mac, 0)).toBe(false);
    expect(isMobileUserAgent(mac)).toBe(false);
  });

  it("PC のブラウザは対象にしない (タッチ対応の Windows も含む)", () => {
    const windows =
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    expect(isMobileUserAgent(windows, 0)).toBe(false);
    expect(isMobileUserAgent(windows, 10)).toBe(false);
    expect(
      isMobileUserAgent(
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
      ),
    ).toBe(false);
  });
});

describe("パス", () => {
  it("ICS は api のプレフィックス配下を指す", () => {
    expect(eventIcsPath(GUILD, 42)).toBe(`/local/api/events/${GUILD}/42/ics`);
    expect(sharedEventIcsPath(TOKEN)).toBe(`/local/api/share/${TOKEN}/ics`);
  });

  it("予定へのリンクは、その予定の日付と ID を付けたカレンダー画面", () => {
    expect(
      eventPagePath({
        guild_id: GUILD,
        id: 42,
        start_at: "2026-08-22T23:30:00",
      }),
    ).toBe(`/dashboard/${GUILD}?date=2026-08-22&event=42`);
    expect(sharePagePath(TOKEN)).toBe(`/share/${TOKEN}`);
  });
});
