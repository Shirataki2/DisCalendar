/// <reference lib="webworker" />

/** 通知の遷移先は自サイトのサーバーカレンダーと日程調整のページに限定する。 */
export function notificationUrl(value: unknown, origin: string): string {
  if (typeof value !== "string") return `${origin}/dashboard`;
  try {
    const url = new URL(value, origin);
    if (
      url.origin === origin &&
      ((/^\/dashboard\/\d+\/?$/.test(url.pathname) &&
        /^\d{4}-\d{2}-\d{2}$/.test(url.searchParams.get("date") ?? "")) ||
        /^\/dashboard\/\d+\/polls\/[1-9]\d{0,9}$/.test(url.pathname))
    )
      return url.href;
  } catch {
    /* 不正な通知でもサーバー一覧へ戻れるようにする */
  }
  return `${origin}/dashboard`;
}

export async function showPush(
  worker: ServiceWorkerGlobalScope,
  data: PushMessageData | null,
) {
  let payload: Record<string, unknown> = {};
  try {
    const value = data?.json();
    if (value && typeof value === "object") payload = value;
  } catch {
    /* 空の通知は共通文言で表示 */
  }
  await worker.registration.showNotification(
    typeof payload.title === "string" ? payload.title : "DisCalendar",
    {
      body:
        typeof payload.body === "string"
          ? payload.body
          : "予定のお知らせがあります。",
      icon: "/icons/icon-192.png",
      tag: typeof payload.tag === "string" ? payload.tag : undefined,
      data: { url: notificationUrl(payload.url, worker.location.origin) },
    },
  );
}

export async function openPush(
  worker: ServiceWorkerGlobalScope,
  notification: Notification,
) {
  notification.close();
  const url = notificationUrl(notification.data?.url, worker.location.origin);
  const clients = await worker.clients.matchAll({
    type: "window",
    includeUncontrolled: true,
  });
  // 同じ URL のタブを優先する (並べ替えは安定なので、それ以外は matchAll の順のまま)
  const tabs = clients
    .filter((client) => new URL(client.url).origin === worker.location.origin)
    .sort((a, b) => Number(b.url === url) - Number(a.url === url));
  for (const tab of tabs) {
    let navigated: WindowClient | null;
    try {
      navigated = await tab.navigate(url);
    } catch {
      // Service Worker の制御外のタブ (強制再読み込みした直後など) は移動できないので、次のタブを試す
      continue;
    }
    if (navigated) {
      await navigated.focus();
      return;
    }
    // null は移動したものの操作できないとき。ほかのタブまで動かさず、新しく開く
    break;
  }
  await worker.clients.openWindow(url);
}
