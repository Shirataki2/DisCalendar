"use client";

import { useQueryClient } from "@tanstack/react-query";
import { Loader2Icon } from "lucide-react";
import { useCallback, useRef, useState } from "react";
import { EventDeleteDialog } from "@/components/event-delete-dialog";
import {
  type EventDialogState,
  EventFormDialog,
} from "@/components/event-form-dialog";
import type { PopoverAnchor } from "@/components/event-popover";
import type { JoinedGuildSummary } from "@/components/joined-events-calendar";
import { useLanguage } from "@/components/language-provider";
import {
  Popover,
  PopoverContent,
  PopoverDescription,
  PopoverTitle,
} from "@/components/ui/popover";
import { ApiError, api, describeApiError } from "@/lib/api";
import type {
  ApiEvent,
  ApiEventInput,
  ChangeScope,
  RecurrenceRule,
} from "@/lib/api/types";
import type { EventFormValues } from "@/lib/event-form";
import {
  useCreateEvent,
  useDeleteEvent,
  useUpdateEvent,
} from "@/lib/query/events";
import {
  useMyPermissionsQuery,
  useRefreshMyPermissions,
} from "@/lib/query/guild";
import { queryKeys } from "@/lib/query/keys";

interface PickerProps {
  /** 寄せる先 (「新規作成」ボタン、またはカレンダーで押した位置) */
  anchor: PopoverAnchor;
  /** カレンダーの日付や時間帯から始めたときの日時 */
  range?: string;
  /** 予定を作成できるサーバー (権限を確認できた分) */
  guilds: readonly JoinedGuildSummary[];
  colors: ReadonlyMap<string, string>;
  /** 凡例で隠しているサーバー。作成しても見えないので、選ぶ前に分かるようにする */
  hiddenGuildIds: ReadonlySet<string>;
  /** 選んだあと、設定を読み込んでいるサーバー */
  loadingGuildId: string | null;
  /** まだ権限を確認できていないサーバーがあるか */
  isChecking: boolean;
  /** 選んだサーバーの設定を読み込めなかったときのエラー */
  error: unknown;
  onSelect: (guild: JoinedGuildSummary) => void;
  onClose: () => void;
}

/**
 * 横断カレンダー (#490) で、予定の保存先のサーバーを選ぶポップオーバー。
 * 選ぶと呼び出し側がそのサーバーの設定を読み込み、終わったら作成ダイアログに切り替える
 */
export function CreateDestinationPicker({
  anchor,
  range,
  guilds,
  colors,
  hiddenGuildIds,
  loadingGuildId,
  isChecking,
  error,
  onSelect,
  onClose,
}: PickerProps) {
  const { t, language } = useLanguage();
  return (
    <Popover
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <PopoverContent
        backdrop
        anchor={anchor}
        align="start"
        sideOffset={8}
        className="w-80 max-w-[calc(100vw-1rem)]"
      >
        <PopoverTitle>{t("保存先のサーバーを選択")}</PopoverTitle>
        {range && <PopoverDescription>{range}</PopoverDescription>}
        <ul className="-mx-1 flex max-h-[min(16rem,var(--available-height))] flex-col overflow-y-auto">
          {guilds.map((guild) => {
            const loading = loadingGuildId === guild.id;
            return (
              <li key={guild.id}>
                <button
                  type="button"
                  disabled={loadingGuildId !== null}
                  aria-busy={loading || undefined}
                  onClick={() => onSelect(guild)}
                  className="flex min-h-11 w-full items-center gap-2 rounded-md px-2 py-1.5 text-left outline-none hover:bg-foreground/10 focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring disabled:pointer-events-none disabled:opacity-60"
                >
                  <span
                    aria-hidden
                    className="size-3 shrink-0 rounded-full"
                    style={{ backgroundColor: colors.get(guild.id) }}
                  />
                  {guild.iconUrl && (
                    // biome-ignore lint/performance/noImgElement: Discord CDN のアイコンは最適化不要
                    <img
                      src={guild.iconUrl}
                      alt=""
                      className="size-5 shrink-0 rounded-full"
                    />
                  )}
                  <span className="min-w-0 flex-1 truncate" title={guild.name}>
                    {guild.name}
                  </span>
                  {hiddenGuildIds.has(guild.id) && (
                    <span className="shrink-0 text-xs text-muted-foreground">
                      {t("非表示中")}
                    </span>
                  )}
                  {loading && (
                    <Loader2Icon
                      className="size-4 shrink-0 animate-spin"
                      aria-hidden
                    />
                  )}
                </button>
              </li>
            );
          })}
        </ul>
        {isChecking && (
          <p className="text-xs text-muted-foreground">
            {t("ほかのサーバーの権限を確認しています…")}
          </p>
        )}
        {!!error && (
          <p role="alert" className="text-xs text-destructive">
            {t("保存先のサーバーの設定を取得できませんでした:")}{" "}
            {describeApiError(error, language)}
          </p>
        )}
      </PopoverContent>
    </Popover>
  );
}

interface DialogProps {
  /** 保存先のサーバー */
  guild: JoinedGuildSummary;
  /** フォームの初期値 (保存先のサーバーの既定の事前通知を反映済み) */
  values: EventFormValues;
  /** ダイアログを閉じたときに、作成した予定が残っていれば呼ぶ */
  onCreated: (event: ApiEvent) => void;
  /** ダイアログを閉じたあとに分かった失敗 (作成した予定の削除) */
  onError: (error: unknown) => void;
}

/**
 * 横断カレンダー (#490) の作成ダイアログ。保存先のサーバー 1 つに束ねてあり、呼び出し側は作成を始めるたびに
 * `key` を変えてマウントし直す (フォームの初期値はマウント時に決まるので、前のサーバーの値を残さない)。
 * 権限・メンション先のロール・開催場所のチャンネルは、どれもこのサーバーの ID で取得する
 */
export function JoinedEventCreateDialog({
  guild,
  values,
  onCreated,
  onError,
}: DialogProps) {
  const guildId = guild.id;
  const queryClient = useQueryClient();
  const [dialog, setDialog] = useState<EventDialogState | null>({
    mode: "create",
    values,
  });
  const [deleteTarget, setDeleteTarget] = useState<ApiEvent | null>(null);
  const [deleteScope, setDeleteScope] = useState<ChangeScope>("this");
  // このダイアログで作成した予定。閉じたときに呼び出し側へ知らせる (削除したら知らせない)
  const created = useRef<ApiEvent | null>(null);
  // ダイアログを閉じたか。保存の応答より先に閉じられたときは、応答が返った時点で知らせる
  const closed = useRef(false);
  const createEvent = useCreateEvent(guildId);
  const updateEvent = useUpdateEvent(guildId);
  const deleteEvent = useDeleteEvent(guildId);
  const permissionsQuery = useMyPermissionsQuery(guildId);
  const refreshPermissions = useRefreshMyPermissions(guildId);
  // 取得に失敗したときは、直前に成功した「権限あり」を使い続けない (サーバーのカレンダーと同じ、#122)
  const permissions = permissionsQuery.isError
    ? undefined
    : permissionsQuery.data;

  const previewRecurrence = useCallback(
    (start: string, rule: RecurrenceRule, signal: AbortSignal) =>
      api.events.preview(guildId, start, rule, signal),
    [guildId],
  );

  const close = () => {
    setDialog(null);
    closed.current = true;
    if (created.current) onCreated(created.current);
    created.current = null;
  };

  // ダイアログからの保存。失敗したら reject してダイアログ側でエラー表示する
  const submit = async (input: ApiEventInput) => {
    try {
      const saved =
        dialog?.mode === "edit"
          ? await updateEvent.mutateAsync({ id: dialog.event.id, input })
          : await createEvent.mutateAsync(input);
      // 応答の前に閉じられていたら、閉じたときには知らせられていないのでここで知らせる
      if (closed.current) onCreated(saved);
      else created.current = saved;
      // 添付だけが失敗しても、押し直しで二重に作らず同じ予定を更新する (サーバーのカレンダーと同じ)
      setDialog((current) =>
        current === dialog ? { mode: "edit", event: saved } : current,
      );
      return saved;
    } catch (error) {
      // 開いている間に編集できなくなっていたら (ロールの変更・restricted への切替)、権限を取り直して
      // 保存先の候補から外す。作成できるかどうかは api が決めていて、ここでは表示を合わせるだけ
      if (error instanceof ApiError && error.status === 403) {
        void queryClient.invalidateQueries({
          queryKey: queryKeys.guild.myPermissions(guildId),
        });
      }
      throw error;
    }
  };

  // 添付の送信に失敗して編集に切り替わったダイアログの「削除」。作成した予定をその場で取り消せるようにする
  const openDelete = (event: ApiEvent) => {
    setDeleteScope("this");
    setDeleteTarget(event);
  };

  const confirmDelete = async () => {
    if (!deleteTarget) return;
    const target = deleteTarget;
    setDeleteTarget(null);
    setDialog(null);
    closed.current = true;
    created.current = null;
    try {
      await deleteEvent.mutateAsync({
        id: target.id,
        scope: deleteScope,
        expected_series_version: target.recurrence?.version,
      });
    } catch (error) {
      onError(error);
      // 消せなかった予定は残っているので、作成したときと同じように知らせる
      onCreated(target);
    }
  };

  return (
    <>
      <EventFormDialog
        previewRecurrence={previewRecurrence}
        guildName={guild.name}
        mentionGuildId={guildId}
        state={dialog}
        onClose={close}
        onSubmit={submit}
        onDelete={openDelete}
        // 権限を取得できていない間は無効 (disabled + 案内) 側に倒す
        discordSync={{
          botCreateEvents: permissions?.bot_create_events ?? false,
          canCreateEvents: permissions?.create_events ?? false,
          onRefresh: () => refreshPermissions.mutateAsync(),
        }}
      />
      <EventDeleteDialog
        target={deleteTarget}
        scope={deleteScope}
        onScopeChange={setDeleteScope}
        keepsTrash
        onConfirm={confirmDelete}
        onCancel={() => setDeleteTarget(null)}
      />
    </>
  );
}
