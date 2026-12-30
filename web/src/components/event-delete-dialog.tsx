"use client";

import type { ReactNode } from "react";
import { useLanguage } from "@/components/language-provider";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { useLastValue } from "@/hooks/use-last-value";
import type { ApiEvent, ChangeScope } from "@/lib/api/types";

interface Props {
  /** 削除する予定。null なら閉じている */
  target: ApiEvent | null;
  /** 繰り返し予定のどこまでを消すか (繰り返しでない予定では使わない) */
  scope: ChangeScope;
  onScopeChange: (scope: ChangeScope) => void;
  /** 削除した予定がゴミ箱 (#159) に残るか。残るなら戻し方を案内する */
  keepsTrash?: boolean;
  /** ダイアログの中に出す案内 (練習用カレンダーの操作ガイド) */
  children?: ReactNode;
  onConfirm: () => void;
  onCancel: () => void;
}

/**
 * 予定の削除の確認。サーバーのカレンダー (EventCalendar) と、横断カレンダーで作成した直後の予定 (#490) で共用する。
 * 繰り返し予定では「この回のみ」「この回以降」を選ばせる
 */
export function EventDeleteDialog({
  target,
  scope,
  onScopeChange,
  keepsTrash,
  children,
  onConfirm,
  onCancel,
}: Props) {
  const { t } = useLanguage();
  // 確認ダイアログを閉じるアニメーションの間も名前を出しておく
  const shown = useLastValue(target);
  const name = shown?.name ?? "";
  return (
    <AlertDialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open) onCancel();
      }}
    >
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{t("予定を削除しますか？")}</AlertDialogTitle>
          <AlertDialogDescription>
            {target?.recurrence && scope === "future"
              ? t("「{name}」を削除します。この操作は取り消せません。", {
                  name,
                })
              : keepsTrash
                ? t(
                    "「{name}」を削除します。削除してから 30 日間は、サーバー設定の「削除した予定」から元に戻せます。",
                    { name },
                  )
                : t("「{name}」を削除します。", { name })}
          </AlertDialogDescription>
        </AlertDialogHeader>
        {target?.recurrence && (
          <fieldset className="space-y-2">
            <legend>{t("削除する予定")}</legend>
            {(["this", "future"] as const).map((option) => (
              <label key={option} className="flex min-h-11 items-center gap-2">
                <input
                  type="radio"
                  name="delete-scope"
                  checked={scope === option}
                  onChange={() => onScopeChange(option)}
                />
                {option === "this" ? t("この回のみ") : t("この回以降")}
              </label>
            ))}
            {scope === "future" && (
              <p className="text-sm text-destructive">
                {t(
                  "元の開催日がこの回以降の予定を、個別編集済みの回と添付ファイルも含めて削除します。",
                )}
              </p>
            )}
          </fieldset>
        )}
        {target && children && <div>{children}</div>}
        <AlertDialogFooter>
          <AlertDialogCancel>{t("キャンセル")}</AlertDialogCancel>
          <AlertDialogAction variant="destructive" onClick={onConfirm}>
            {t("削除")}
          </AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
