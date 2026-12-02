"use client";

/**
 * 端末ごとの個人設定 (表示設定 #96、すべての予定で隠したサーバー #163 など) を localStorage に
 * 読み書きし、変更を購読するための共通部分。
 * storage イベントは他のタブの変更でしか発火しないので、同じタブ内の変更
 * (設定ダイアログ → カレンダーなど) は emitStorageChange で自前のリスナーに伝える
 */

const listeners = new Set<() => void>();

/** 同じタブ内の購読者に変更を知らせる (writeStorage の後に呼ぶ) */
export function emitStorageChange(): void {
  for (const listener of listeners) listener();
}

/** useSyncExternalStore の subscribe に渡す */
export function subscribeStorage(listener: () => void): () => void {
  listeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("storage", listener);
  };
}

// localStorage はプライベートブラウジングや容量超過で例外になり得る。書けなかった値は
// メモリに持って readStorage で優先し、保存できない環境でも「このタブの間だけ効く設定」として使えるようにする
// (メモリに無ければ localStorage の値のままなので、snapshot が古い値に戻ることはない)
const unsaved = new Map<string, string>();

/** 保存値を読む。無い・読めないときは null。サーバーでは呼ばないこと */
export function readStorage(key: string): string | null {
  const pending = unsaved.get(key);
  if (pending !== undefined) return pending;
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** 保存する。保存できない環境ではこのタブの間だけメモリに持つ */
export function writeStorage(key: string, value: string): void {
  try {
    localStorage.setItem(key, value);
    unsaved.delete(key);
  } catch {
    unsaved.set(key, value);
  }
}
