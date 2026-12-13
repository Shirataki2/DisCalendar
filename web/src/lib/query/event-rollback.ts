import type { QueryClient, QueryKey } from "@tanstack/react-query";
import type { ApiEvent } from "@/lib/api/types";

/**
 * 楽観的更新を 1 件の予定の単位で戻すための記録 (#463)。
 *
 * 一覧全体のスナップショットを丸ごと戻すと、保存待ちの間に動かした別の予定
 * (保存に成功したものを含む) まで元の位置に戻ってしまう。そこで、対象の予定が
 * 一覧のどこにあり、楽観的更新で何に書き換えたかだけを覚えておき、失敗時はその予定だけを戻す
 */
export type EventRollback = {
  key: QueryKey;
  /** 楽観的更新の前の予定 */
  before: ApiEvent;
  /** 一覧の中の位置 (削除を戻すときに同じ場所へ入れ直す) */
  index: number;
  /** 楽観的更新で書き込んだ予定。削除なら undefined */
  after: ApiEvent | undefined;
}[];

/**
 * `listsKey` に当たる一覧のうち、予定 `id` を含むものに `apply` を適用し、戻すための記録を返す。
 * `apply` は対象の予定を受け取り、書き換えた予定 (削除なら undefined) を返す
 */
export function applyOptimisticEvent(
  queryClient: QueryClient,
  listsKey: QueryKey,
  id: number,
  apply: (event: ApiEvent) => ApiEvent | undefined,
): EventRollback {
  const rollback: EventRollback = [];
  for (const [key, events] of queryClient.getQueriesData<ApiEvent[]>({
    queryKey: listsKey,
  })) {
    const index = events?.findIndex((event) => event.id === id) ?? -1;
    if (!events || index < 0) continue;
    const before = events[index];
    const after = apply(before);
    const next =
      after === undefined
        ? events.filter((event) => event.id !== id)
        : events.map((event) => (event.id === id ? after : event));
    // 構造共有 (structural sharing) で別のオブジェクトに置き換わることがあるので、
    // 戻すときの比較にはキャッシュに実際に入った方を使う
    const stored = queryClient
      .setQueryData<ApiEvent[]>(key, next)
      ?.find((event) => event.id === id);
    rollback.push({ key, before, index, after: stored });
  }
  return rollback;
}

/**
 * {@link applyOptimisticEvent} の書き換えを、対象の予定だけ元に戻す。
 *
 * 一覧のほかの予定には触れない。対象の予定も、書き込んだあとに別の更新
 * (同じ予定の続けての移動や、保存成功・再取得で入ったサーバーの値) で置き換わっていたら、
 * そちらの方が新しいので戻さない
 */
export function rollbackOptimisticEvent(
  queryClient: QueryClient,
  rollback: EventRollback | undefined,
) {
  for (const { key, before, index, after } of rollback ?? []) {
    queryClient.setQueryData<ApiEvent[]>(key, (events) => {
      if (!events) return events;
      const current = events.findIndex((event) => event.id === before.id);
      if (after === undefined) {
        // 削除を戻す。再取得などで既に入っていれば何もしない
        if (current >= 0) return events;
        const next = [...events];
        next.splice(Math.min(index, next.length), 0, before);
        return next;
      }
      if (current < 0 || events[current] !== after) return events;
      return events.map((event) => (event === after ? before : event));
    });
  }
}
