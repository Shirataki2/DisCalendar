/**
 * 同時に動かす数を絞って非同期処理を流す。上限に達していれば空くまで待ち、空いた枠は待っている順に渡す。
 * 返り値の関数に処理を渡すと、その処理の結果 (失敗も) をそのまま返す
 */
export function createLimiter(
  max: number,
): <T>(task: () => Promise<T>) => Promise<T> {
  let active = 0;
  const waiting: (() => void)[] = [];
  return async (task) => {
    if (active < max) active += 1;
    else await new Promise<void>((resolve) => waiting.push(resolve));
    try {
      return await task();
    } finally {
      // 待っている処理があれば枠をそのまま渡す。いったん減らしてから渡すと、
      // 渡した先が動き出す前に来た別の呼び出しが割り込んで上限を超える
      const next = waiting.shift();
      if (next) next();
      else active -= 1;
    }
  };
}
