import { describe, expect, it, vi } from "vitest";
import { notificationUrl, openPush, showPush } from "./push-worker";

const origin = "https://discalendar.app";
const url = `${origin}/dashboard/123?date=2026-09-07`;
function fixture(tabs: unknown[] = []) {
  const showNotification = vi.fn().mockResolvedValue(undefined);
  const openWindow = vi.fn().mockResolvedValue(null);
  const worker = {
    location: { origin },
    registration: { showNotification },
    clients: { matchAll: vi.fn().mockResolvedValue(tabs), openWindow },
  } as unknown as ServiceWorkerGlobalScope;
  return { worker, showNotification, openWindow };
}
describe("プッシュ通知", () => {
  it("タイトル・日時・サーバーを表示し、不正なペイロードも表示する", async () => {
    const { worker, showNotification } = fixture();
    await showPush(worker, {
      json: () => ({
        title: "定例会",
        body: "サーバー\n09/07 20:00 (JST)",
        url,
        tag: "event-1",
      }),
    } as PushMessageData);
    expect(showNotification).toHaveBeenCalledWith(
      "定例会",
      expect.objectContaining({
        body: "サーバー\n09/07 20:00 (JST)",
        data: { url },
        tag: "event-1",
      }),
    );
    await showPush(worker, {
      json: () => {
        throw new Error();
      },
    } as unknown as PushMessageData);
    expect(showNotification).toHaveBeenLastCalledWith(
      "DisCalendar",
      expect.objectContaining({ data: { url: `${origin}/dashboard` } }),
    );
  });
  it("外部 URL と、カレンダー・日程調整以外には遷移しない", () => {
    for (const bad of [
      "https://evil.example/dashboard/123?date=2026-09-07",
      "javascript:alert(1)",
      "/admin",
      "https://evil.example/dashboard/123/polls/42",
      "/dashboard/123/polls",
      "/dashboard/123/polls/0",
      "/dashboard/123/polls/42/edit",
      null,
    ])
      expect(notificationUrl(bad, origin)).toBe(`${origin}/dashboard`);
    expect(notificationUrl(url, origin)).toBe(url);
  });
  it("自分宛てのお知らせでは、該当日に加えて予定の詳細を開く", async () => {
    const event = "/dashboard/123?date=2026-09-07&event=45";
    const { worker, showNotification, openWindow } = fixture();
    await showPush(worker, {
      json: () => ({
        title: "「定例会」の日時が決まりました",
        body: "サーバー\n2026/09/07 20:00 JST",
        url: event,
        tag: "notification-9",
      }),
    } as PushMessageData);
    const [title, options] = showNotification.mock.calls[0];
    expect(title).toBe("「定例会」の日時が決まりました");
    expect(options.tag).toBe("notification-9");
    await openPush(worker, {
      data: options.data,
      close: vi.fn(),
    } as unknown as Notification);
    expect(openWindow).toHaveBeenCalledWith(`${origin}${event}`);
  });
  it("締切のお知らせでは、日程調整のページを開く", async () => {
    const poll = "/dashboard/123/polls/42";
    const { worker, showNotification, openWindow } = fixture();
    await showPush(worker, {
      json: () => ({ title: "「合宿」の回答が締め切られました", url: poll }),
    } as PushMessageData);
    await openPush(worker, {
      data: showNotification.mock.calls[0][1].data,
      close: vi.fn(),
    } as unknown as Notification);
    expect(openWindow).toHaveBeenCalledWith(`${origin}${poll}`);
  });
  it.each([`${origin}/dashboard`, url])(
    "開いているタブ %s を該当日に移動して前面に出す",
    async (tabUrl) => {
      const focus = vi.fn();
      const navigate = vi.fn().mockResolvedValue({ focus });
      const { worker, openWindow } = fixture([{ url: tabUrl, navigate }]);
      const close = vi.fn();
      await openPush(worker, {
        data: { url },
        close,
      } as unknown as Notification);
      expect(navigate).toHaveBeenCalledWith(url);
      expect(focus).toHaveBeenCalledOnce();
      expect(close).toHaveBeenCalledOnce();
      expect(openWindow).not.toHaveBeenCalled();
    },
  );
  // Service Worker の制御外のタブ (強制再読み込みした直後など) への navigate は TypeError になる
  const uncontrolled = (tabUrl: string) => ({
    url: tabUrl,
    navigate: vi.fn().mockRejectedValue(new TypeError()),
  });
  it("開いているタブを移動できなければ新しく開く", async () => {
    const tabs = [uncontrolled(url), uncontrolled(`${origin}/dashboard`)];
    const { worker, openWindow } = fixture(tabs);
    await openPush(worker, {
      data: { url },
      close: vi.fn(),
    } as unknown as Notification);
    expect(openWindow).toHaveBeenCalledExactlyOnceWith(url);
  });
  it("移動できないタブがあっても、移動できるタブがあればそちらを使う", async () => {
    const focus = vi.fn();
    const navigate = vi.fn().mockResolvedValue({ focus });
    const { worker, openWindow } = fixture([
      uncontrolled(url),
      { url: `${origin}/dashboard`, navigate },
    ]);
    await openPush(worker, {
      data: { url },
      close: vi.fn(),
    } as unknown as Notification);
    expect(navigate).toHaveBeenCalledExactlyOnceWith(url);
    expect(focus).toHaveBeenCalledOnce();
    expect(openWindow).not.toHaveBeenCalled();
  });
  it("同じ URL のタブを優先し、ほかのタブと別サイトのタブは動かさない", async () => {
    const tab = (tabUrl: string) => ({
      url: tabUrl,
      navigate: vi.fn().mockResolvedValue({ focus: vi.fn() }),
    });
    const external = tab("https://evil.example/");
    const other = tab(`${origin}/dashboard`);
    const same = tab(url);
    const { worker, openWindow } = fixture([external, other, same]);
    await openPush(worker, {
      data: { url },
      close: vi.fn(),
    } as unknown as Notification);
    expect(same.navigate).toHaveBeenCalledExactlyOnceWith(url);
    expect(other.navigate).not.toHaveBeenCalled();
    expect(external.navigate).not.toHaveBeenCalled();
    expect(openWindow).not.toHaveBeenCalled();
  });
  it("移動先を前面に出せないときは、ほかのタブを動かさず新しく開く", async () => {
    // 移動後のページが別オリジンだと navigate は null を返す
    const moved = {
      url: `${origin}/dashboard`,
      navigate: vi.fn().mockResolvedValue(null),
    };
    const other = { url: `${origin}/dashboard/9`, navigate: vi.fn() };
    const { worker, openWindow } = fixture([moved, other]);
    await openPush(worker, {
      data: { url },
      close: vi.fn(),
    } as unknown as Notification);
    expect(other.navigate).not.toHaveBeenCalled();
    expect(openWindow).toHaveBeenCalledExactlyOnceWith(url);
  });
  it("タブがなければ開く", async () => {
    const { worker, openWindow } = fixture();
    await openPush(worker, {
      data: { url },
      close: vi.fn(),
    } as unknown as Notification);
    expect(openWindow).toHaveBeenCalledWith(url);
  });
});
