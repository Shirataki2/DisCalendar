import { expect, test } from "vitest";
import { createLimiter } from "./concurrency";

/** 外から完了させられる処理 */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** 待っている処理が動き出すまで進める (マイクロタスクを消化する) */
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

test("同時に動かす数を上限までに絞り、空いた順に次を始める", async () => {
  const limit = createLimiter(2);
  const tasks = [1, 2, 3, 4].map(() => deferred<void>());
  const started: number[] = [];
  let running = 0;
  let peak = 0;
  const results = tasks.map((task, index) =>
    limit(async () => {
      started.push(index);
      running += 1;
      peak = Math.max(peak, running);
      await task.promise;
      running -= 1;
      return index;
    }),
  );

  await settle();
  expect(started).toEqual([0, 1]);

  tasks[1].resolve();
  await settle();
  expect(started).toEqual([0, 1, 2]);

  tasks[0].resolve();
  tasks[2].resolve();
  await settle();
  expect(started).toEqual([0, 1, 2, 3]);

  tasks[3].resolve();
  expect(await Promise.all(results)).toEqual([0, 1, 2, 3]);
  expect(peak).toBe(2);
});

test("空いた枠を待っている処理へ渡す間に来た呼び出しは、上限を超えて割り込まない", async () => {
  const limit = createLimiter(1);
  const first = deferred<void>();
  const second = deferred<void>();
  let running = 0;
  let peak = 0;
  const run = (gate: Promise<void>) =>
    limit(async () => {
      running += 1;
      peak = Math.max(peak, running);
      await gate;
      running -= 1;
    });

  const a = run(first.promise);
  const b = run(second.promise);
  // 1 件目が終わった直後 (2 件目が動き出す前) に 3 件目を頼む
  first.resolve();
  const c = a.then(() => run(Promise.resolve()));
  await settle();
  expect(peak).toBe(1);

  second.resolve();
  await Promise.all([a, b, c]);
  expect(peak).toBe(1);
});

test("失敗した処理も枠を返し、失敗はそのまま呼び出し元へ伝える", async () => {
  const limit = createLimiter(1);
  const failed = limit(() => Promise.reject(new Error("boom")));
  const next = limit(() => Promise.resolve("ok"));
  await expect(failed).rejects.toThrow("boom");
  await expect(next).resolves.toBe("ok");
});
