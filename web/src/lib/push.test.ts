import { afterEach, expect, it, vi } from "vitest";
import { ApiError, api } from "@/lib/api";
import {
  subscribeDevice,
  syncCurrentDevice,
  unsubscribeCurrentDevice,
} from "./push";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  api: {
    push: { removeCurrent: vi.fn(), subscribe: vi.fn(), setLocale: vi.fn() },
  },
}));
afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});

it("ログアウトする端末の購読をブラウザと API の両方で解除する", async () => {
  const unsubscribe = vi.fn().mockResolvedValue(true);
  vi.stubGlobal("navigator", {
    serviceWorker: {
      getRegistration: async () => ({
        pushManager: {
          getSubscription: async () => ({
            endpoint: "https://fcm.googleapis.com/test",
            unsubscribe,
          }),
        },
      }),
    },
  });
  await unsubscribeCurrentDevice();
  expect(unsubscribe).toHaveBeenCalledOnce();
  expect(api.push.removeCurrent).toHaveBeenCalledWith(
    "https://fcm.googleapis.com/test",
  );
});
it("セッションが期限切れでも端末側の購読は解除する", async () => {
  const unsubscribe = vi.fn().mockResolvedValue(true);
  vi.stubGlobal("navigator", {
    serviceWorker: {
      getRegistration: async () => ({
        pushManager: {
          getSubscription: async () => ({
            endpoint: "https://fcm.googleapis.com/test",
            unsubscribe,
          }),
        },
      }),
    },
  });
  vi.mocked(api.push.removeCurrent).mockRejectedValue(
    new ApiError(401, "unauthorized", "expired"),
  );
  await expect(unsubscribeCurrentDevice()).resolves.toBeUndefined();
  expect(unsubscribe).toHaveBeenCalledOnce();
});

it("API の解除が失敗しても endpoint を失わず次回に再試行する", async () => {
  const subscription = {
    endpoint: "https://fcm.googleapis.com/test",
    unsubscribe: vi.fn().mockResolvedValue(true),
  };
  vi.stubGlobal("navigator", {
    serviceWorker: {
      getRegistration: async () => ({
        pushManager: {
          getSubscription: async () =>
            subscription.unsubscribe.mock.calls.length ? null : subscription,
        },
      }),
    },
  });
  vi.mocked(api.push.removeCurrent)
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce(undefined);
  await expect(unsubscribeCurrentDevice()).rejects.toThrow("offline");
  expect(subscription.unsubscribe).not.toHaveBeenCalled();
  await unsubscribeCurrentDevice();
  expect(api.push.removeCurrent).toHaveBeenCalledTimes(2);
  expect(subscription.unsubscribe).toHaveBeenCalledOnce();
});

it("別アカウントの購読が残っていても再登録の操作で復旧する", async () => {
  const old = {
    endpoint: "https://fcm.googleapis.com/old",
    options: {},
    unsubscribe: vi.fn().mockResolvedValue(true),
    toJSON: () => ({
      endpoint: "https://fcm.googleapis.com/old",
      keys: { p256dh: "key", auth: "auth" },
    }),
  };
  const fresh = {
    unsubscribe: vi.fn(),
    toJSON: () => ({
      endpoint: "https://fcm.googleapis.com/new",
      keys: { p256dh: "key", auth: "auth" },
    }),
  };
  const subscribe = vi.fn().mockResolvedValue(fresh);
  vi.stubGlobal("Notification", {
    requestPermission: vi.fn().mockResolvedValue("granted"),
  });
  vi.stubGlobal("navigator", {
    serviceWorker: {
      getRegistration: async () => ({
        active: {},
        pushManager: {
          getSubscription: async () =>
            old.unsubscribe.mock.calls.length ? null : old,
          subscribe,
        },
      }),
    },
  });
  vi.mocked(api.push.subscribe)
    .mockRejectedValueOnce(new ApiError(409, "conflict", "owner"))
    .mockResolvedValueOnce(undefined);
  await expect(subscribeDevice("端末")).rejects.toThrow(
    "以前のアカウントの購読を解除しました",
  );
  expect(old.unsubscribe).toHaveBeenCalledOnce();
  await subscribeDevice("端末");
  expect(subscribe).toHaveBeenCalledOnce();
  expect(api.push.subscribe).toHaveBeenLastCalledWith(
    expect.objectContaining({ endpoint: "https://fcm.googleapis.com/new" }),
  );
  expect(fresh.unsubscribe).not.toHaveBeenCalled();
});

it.each([new Error("offline"), new ApiError(503, "unavailable", "retry")])(
  "登録結果が不明な場合は新規購読を保持して同じ endpoint で再試行する (%s)",
  async (error) => {
    let current: unknown = null;
    const subscription = {
      options: {},
      unsubscribe: vi.fn(),
      toJSON: () => ({
        endpoint: "https://fcm.googleapis.com/retained",
        keys: { p256dh: "key", auth: "auth" },
      }),
    };
    const subscribe = vi.fn().mockImplementation(async () => {
      current = subscription;
      return subscription;
    });
    vi.stubGlobal("Notification", {
      requestPermission: vi.fn().mockResolvedValue("granted"),
    });
    vi.stubGlobal("navigator", {
      serviceWorker: {
        getRegistration: async () => ({
          active: {},
          pushManager: { getSubscription: async () => current, subscribe },
        }),
      },
    });
    vi.mocked(api.push.subscribe)
      .mockRejectedValueOnce(error)
      .mockResolvedValueOnce(undefined);
    await expect(subscribeDevice("端末")).rejects.toBe(error);
    expect(subscription.unsubscribe).not.toHaveBeenCalled();
    await subscribeDevice("端末");
    expect(subscribe).toHaveBeenCalledOnce();
    expect(api.push.subscribe).toHaveBeenCalledTimes(2);
    expect(vi.mocked(api.push.subscribe).mock.calls[0]).toEqual(
      vi.mocked(api.push.subscribe).mock.calls[1],
    );
  },
);

/** この端末に購読がある状態。unsubscribe すると、ブラウザと同じく次から購読が無くなる */
function stubSubscribedDevice(navigator: object = {}) {
  let current: object | null = null;
  const unsubscribe = vi.fn().mockImplementation(async () => {
    current = null;
    return true;
  });
  const deviceSubscription = (endpoint: string) => ({
    endpoint,
    options: {},
    unsubscribe,
    toJSON: () => ({ endpoint, keys: { p256dh: "key", auth: "auth" } }),
  });
  current = deviceSubscription("https://fcm.googleapis.com/current");
  const subscribe = vi.fn().mockImplementation(async () => {
    current = deviceSubscription("https://fcm.googleapis.com/new");
    return current;
  });
  const requestPermission = vi.fn().mockResolvedValue("granted");
  vi.stubGlobal("Notification", { requestPermission });
  vi.stubGlobal("navigator", {
    ...navigator,
    serviceWorker: {
      getRegistration: async () => ({
        active: {},
        pushManager: { getSubscription: async () => current, subscribe },
      }),
    },
  });
  return { requestPermission, subscribe, unsubscribe };
}

it("本人の端末なら言語だけを更新し、購読を残して新規購読や通知許可を求めない", async () => {
  const device = stubSubscribedDevice();
  vi.mocked(api.push.setLocale).mockResolvedValue({ registered: true });
  await syncCurrentDevice("en");
  expect(api.push.setLocale).toHaveBeenCalledWith(
    "https://fcm.googleapis.com/current",
    "en",
  );
  expect(device.unsubscribe).not.toHaveBeenCalled();
  expect(device.requestPermission).not.toHaveBeenCalled();
  expect(device.subscribe).not.toHaveBeenCalled();
});
it("本人の登録でない端末は、ブラウザ側の購読だけを解除する (#531)", async () => {
  const device = stubSubscribedDevice();
  vi.mocked(api.push.setLocale).mockResolvedValue({ registered: false });
  await syncCurrentDevice("ja");
  expect(device.unsubscribe).toHaveBeenCalledOnce();
  expect(api.push.removeCurrent).not.toHaveBeenCalled();
  // 解除した後は、確かめる購読が無い
  await syncCurrentDevice("ja");
  expect(api.push.setLocale).toHaveBeenCalledOnce();
});
it.each([
  new Error("offline"),
  new ApiError(401, "unauthorized", "expired"),
  new ApiError(404, "unknown", "proxy"),
  new ApiError(503, "unavailable", "retry"),
])("本人の登録か確かめられなければ購読を残す (%s)", async (error) => {
  const device = stubSubscribedDevice();
  vi.mocked(api.push.setLocale).mockRejectedValue(error);
  await expect(syncCurrentDevice("ja")).rejects.toBe(error);
  expect(device.unsubscribe).not.toHaveBeenCalled();
});
it("登録の途中で確認が始まっても、登録中の購読を解除しない", async () => {
  // Web Locks の代わりに、受け取った順に 1 つずつ動かす
  let tail: Promise<unknown> = Promise.resolve();
  const device = stubSubscribedDevice({
    locks: {
      request: (_name: string, run: () => Promise<unknown>) => {
        const result = tail.then(run);
        tail = result.catch(() => {});
        return result;
      },
    },
  });
  let registered = false;
  let finish = () => {};
  vi.mocked(api.push.subscribe).mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = () => {
          registered = true;
          resolve(undefined);
        };
      }),
  );
  vi.mocked(api.push.setLocale).mockImplementation(async () => ({
    registered,
  }));
  const subscribing = subscribeDevice("端末");
  await vi.waitFor(() => expect(api.push.subscribe).toHaveBeenCalledOnce());
  const syncing = syncCurrentDevice("ja");
  await new Promise((resolve) => setTimeout(resolve));
  expect(api.push.setLocale).not.toHaveBeenCalled();
  finish();
  await Promise.all([subscribing, syncing]);
  expect(api.push.setLocale).toHaveBeenCalledOnce();
  expect(device.unsubscribe).not.toHaveBeenCalled();
});
it("購読のない端末では言語の更新を送らない", async () => {
  vi.stubGlobal("navigator", {
    serviceWorker: {
      getRegistration: async () => ({
        pushManager: { getSubscription: async () => null },
      }),
    },
  });
  await syncCurrentDevice("en");
  expect(api.push.setLocale).not.toHaveBeenCalled();
});
it("新規登録に Web の選択言語を保存する", async () => {
  vi.stubGlobal("Notification", { requestPermission: async () => "granted" });
  const subscription = {
    options: {},
    toJSON: () => ({
      endpoint: "https://fcm.googleapis.com/current",
      keys: { p256dh: "public", auth: "auth" },
    }),
  };
  vi.stubGlobal("navigator", {
    serviceWorker: {
      getRegistration: async () => ({
        active: {},
        pushManager: { getSubscription: async () => subscription },
      }),
    },
  });
  await subscribeDevice("My device", "en");
  expect(api.push.subscribe).toHaveBeenCalledWith({
    endpoint: "https://fcm.googleapis.com/current",
    p256dh: "public",
    auth: "auth",
    device_name: "My device",
    locale: "en",
  });
});
