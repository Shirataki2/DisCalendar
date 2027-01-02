import { describe, expect, it } from "vitest";
import {
  describeNotification,
  formatElapsed,
  notificationEventPath,
  notificationPollPath,
  unreadBadge,
} from "./user-notifications";

describe("describeNotification", () => {
  const params = {
    poll_title: "合宿の日程",
    event_name: "合宿の日程",
    start_at: "2099-10-01T20:00:00",
    end_at: "2099-10-01T21:00:00",
    is_all_day: false,
  };

  const event = { id: 7, start_at: "2099-10-01T20:00:00" };
  const confirmed = { kind: "poll_confirmed", params, event, poll: null };

  it("日程調整の確定を、日時付きで日英それぞれの文にする", () => {
    expect(describeNotification(confirmed, "ja")).toEqual({
      title: "「合宿の日程」の日時が決まりました",
      details: ["2099/10/01 20:00 - 21:00"],
    });
    expect(describeNotification(confirmed, "en").title).toBe(
      "A time was chosen for “合宿の日程”",
    );
    expect(
      describeNotification({ ...confirmed, event: null }, "ja").missing,
    ).toBe("この予定は削除されています");
  });

  it("確定のときに予定名を変えていれば、予定名も出す", () => {
    expect(
      describeNotification(
        {
          ...confirmed,
          params: { ...params, event_name: "秋合宿", is_all_day: true },
        },
        "ja",
      ).details,
    ).toEqual(["秋合宿", "2099/10/01"]);
  });

  it("締切を過ぎた日程調整は、いまの状態に合わせて次にすることを出す", () => {
    const passed = (poll: { id: number; confirmed: boolean } | null) => ({
      kind: "poll_deadline_passed",
      params: { poll_title: "合宿の日程" },
      event: null,
      poll,
    });
    const title = "「合宿の日程」の回答が締め切られました";
    expect(
      describeNotification(passed({ id: 42, confirmed: false }), "ja"),
    ).toEqual({ title, details: ["日時を確定してください"] });
    expect(
      describeNotification(passed({ id: 42, confirmed: true }), "ja"),
    ).toEqual({ title, details: ["日時は確定済みです"] });
    expect(describeNotification(passed(null), "ja")).toEqual({
      title,
      details: [],
      missing: "この日程調整は削除されています",
    });
    expect(
      describeNotification(passed({ id: 42, confirmed: false }), "en"),
    ).toEqual({
      title: "Voting has closed for “合宿の日程”",
      details: ["Choose a time to confirm"],
    });
  });

  it("知らない種類でも表示を壊さない", () => {
    expect(
      describeNotification(
        { kind: "future_kind", params: {}, event: null, poll: null },
        "ja",
      ),
    ).toEqual({ title: "新しいお知らせがあります", details: [] });
  });
});

describe("formatElapsed", () => {
  const now = Date.parse("2026-12-31T12:00:00Z");

  it.each([
    ["2026-12-31T12:00:30Z", "たった今", "Just now"],
    ["2026-12-31T11:59:01Z", "たった今", "Just now"],
    ["2026-12-31T11:59:00Z", "1 分前", "1 minute ago"],
    ["2026-12-31T11:00:01Z", "59 分前", "59 minutes ago"],
    ["2026-12-31T11:00:00Z", "1 時間前", "1 hour ago"],
    ["2026-12-30T12:00:01Z", "23 時間前", "23 hours ago"],
    ["2026-12-30T12:00:00Z", "1 日前", "1 day ago"],
    ["2026-10-03T12:00:00Z", "89 日前", "89 days ago"],
  ])("%s は「%s」", (createdAt, ja, en) => {
    expect(formatElapsed(createdAt, now, "ja")).toBe(ja);
    expect(formatElapsed(createdAt, now, "en")).toBe(en);
  });
});

it("未読が 100 件以上のバッジは 99+ にする", () => {
  expect([1, 99, 100, 1234].map(unreadBadge)).toEqual([
    "1",
    "99",
    "99+",
    "99+",
  ]);
});

it("日程調整はそのページを開く", () => {
  expect(notificationPollPath("200000000000000001", 42)).toBe(
    "/dashboard/200000000000000001/polls/42",
  );
});

it("予定は現在の開始日で開く", () => {
  expect(
    notificationEventPath("200000000000000001", {
      id: 7,
      start_at: "2099-11-05T09:30:00",
    }),
  ).toBe("/dashboard/200000000000000001?date=2099-11-05&event=7");
});
