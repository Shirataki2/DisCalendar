"use client";

import {
  Loader2Icon,
  PencilIcon,
  PlusIcon,
  SquareIcon,
  Trash2Icon,
} from "lucide-react";
import { type FormEvent, useId, useState } from "react";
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
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Textarea } from "@/components/ui/textarea";
import { formatDateTime } from "@/lib/admin-format";
import {
  ANNOUNCEMENT_KIND_LABELS,
  type AnnouncementStatus,
  announcementStatus,
  isAllowedAnnouncementLink,
  isoToJstInput,
  jstInputToIso,
} from "@/lib/announcements";
import { describeApiError } from "@/lib/api";
import {
  ADMIN_ANNOUNCEMENTS_LIMIT,
  type AdminAnnouncement,
  ANNOUNCEMENT_BODY_MAX_CHARS,
  ANNOUNCEMENT_LINK_URL_MAX_CHARS,
  type AnnouncementInput,
  type AnnouncementKind,
} from "@/lib/api/types";
import { charLength } from "@/lib/char-count";
import {
  useAdminAnnouncements,
  useCreateAnnouncement,
  useDeleteAnnouncement,
  useEndAnnouncement,
  useUpdateAnnouncement,
} from "@/lib/query/admin-announcements";

// 管理コンソールの利用者向けのお知らせ (#502)。作成・編集・終了・削除はすべて api 側で監査ログに残る。
// 期間は JST で入力・表示する (ブラウザのタイムゾーンに関係なく)

const STATUS_SECTIONS: { status: AnnouncementStatus; label: string }[] = [
  { status: "active", label: "公開中" },
  { status: "scheduled", label: "予約中" },
  { status: "ended", label: "終了済み" },
];

const KIND_BADGE: Record<AnnouncementKind, string> = {
  info: "bg-sky-500/20 text-sky-200",
  maintenance: "bg-amber-500/20 text-amber-200",
  incident: "bg-red-500/20 text-red-200",
};

const selectClass =
  "h-9 w-full rounded-md border border-white/15 bg-neutral-900 px-2 text-sm";

export function AdminAnnouncements() {
  const query = useAdminAnnouncements();
  const [editing, setEditing] = useState<AdminAnnouncement | "new" | null>(
    null,
  );
  const now = Date.now();

  return (
    <div className="flex flex-col gap-8">
      <div>
        <Button type="button" size="sm" onClick={() => setEditing("new")}>
          <PlusIcon data-icon="inline-start" />
          新しいお知らせ
        </Button>
      </div>
      {query.isPending ? (
        <p className="flex items-center gap-2 text-sm text-neutral-400">
          <Loader2Icon className="size-4 animate-spin" aria-hidden />
          読み込み中
        </p>
      ) : query.isError ? (
        <p className="rounded-md bg-red-900/40 px-3 py-2 text-sm text-red-200">
          お知らせを取得できませんでした: {describeApiError(query.error)}
        </p>
      ) : (
        STATUS_SECTIONS.map(({ status, label }) => {
          const items = query.data.filter(
            (item) => announcementStatus(item, now) === status,
          );
          return (
            <section key={status} aria-labelledby={`announcements-${status}`}>
              <h2
                id={`announcements-${status}`}
                className="mb-2 text-sm font-semibold text-neutral-300"
              >
                {label} ({items.length})
              </h2>
              {items.length === 0 ? (
                <p className="rounded-lg border border-white/10 px-3 py-6 text-center text-sm text-neutral-500">
                  {label}のお知らせはありません
                </p>
              ) : (
                <ul className="flex flex-col gap-2">
                  {items.map((item) => (
                    <AnnouncementRow
                      key={item.id}
                      announcement={item}
                      status={status}
                      onEdit={() => setEditing(item)}
                    />
                  ))}
                </ul>
              )}
            </section>
          );
        })
      )}
      {query.data && query.data.length >= ADMIN_ANNOUNCEMENTS_LIMIT && (
        <p className="text-xs text-neutral-500">
          表示開始の新しい順に {ADMIN_ANNOUNCEMENTS_LIMIT} 件まで表示しています
        </p>
      )}
      <Dialog
        open={editing !== null}
        onOpenChange={(open) => !open && setEditing(null)}
      >
        <DialogContent
          lang="ja"
          className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-xl"
        >
          <DialogHeader>
            <DialogTitle>
              {editing === "new" ? "お知らせを作成" : "お知らせを編集"}
            </DialogTitle>
            <DialogDescription>
              期間は日本時間 (JST)
              で入力します。表示開始を過ぎていれば保存した時点で公開されます
              (新しく開いた画面には最大 1 分ほど、開いたままの画面には最大 5
              分ほどで反映されます)。
            </DialogDescription>
          </DialogHeader>
          {editing !== null && (
            <AnnouncementForm
              // 編集対象が変わったら入力を作り直す
              key={editing === "new" ? "new" : editing.id}
              announcement={editing === "new" ? null : editing}
              onDone={() => setEditing(null)}
            />
          )}
        </DialogContent>
      </Dialog>
    </div>
  );
}

function AnnouncementRow({
  announcement,
  status,
  onEdit,
}: {
  announcement: AdminAnnouncement;
  status: AnnouncementStatus;
  onEdit: () => void;
}) {
  const end = useEndAnnouncement();
  const remove = useDeleteAnnouncement();
  const [confirm, setConfirm] = useState<"end" | "delete" | null>(null);
  const error = end.error ?? remove.error;
  const pending = end.isPending || remove.isPending;

  const run = () => {
    const action = confirm;
    setConfirm(null);
    if (action === "end") end.mutate(announcement.id);
    if (action === "delete") remove.mutate(announcement.id);
  };

  return (
    <li className="rounded-lg border border-white/10 p-3 text-sm">
      <div className="flex flex-wrap items-start gap-3">
        <div className="min-w-0 flex-1">
          <div className="mb-1 flex flex-wrap items-center gap-2 text-xs">
            <span
              className={`rounded px-1.5 py-0.5 font-semibold ${KIND_BADGE[announcement.kind]}`}
            >
              {ANNOUNCEMENT_KIND_LABELS[announcement.kind]}
            </span>
            {!announcement.dismissible && (
              <span className="rounded bg-white/10 px-1.5 py-0.5 text-neutral-300">
                閉じられない
              </span>
            )}
            <span className="text-neutral-500">
              #{announcement.id} / 版 {announcement.revision}
            </span>
          </div>
          <p className="break-words whitespace-pre-wrap">{announcement.body}</p>
          {announcement.body_en && (
            <p
              lang="en"
              className="mt-1 break-words whitespace-pre-wrap text-neutral-400"
            >
              {announcement.body_en}
            </p>
          )}
          {announcement.link_url && (
            <p className="mt-1 break-all text-xs text-neutral-400">
              リンク: {announcement.link_url}
            </p>
          )}
          <p className="mt-1 text-xs text-neutral-400">
            {formatDateTime(announcement.starts_at)} 〜{" "}
            {announcement.ends_at
              ? formatDateTime(announcement.ends_at)
              : "終了日時なし"}
            <span className="ml-2 text-neutral-500">
              (作成: {announcement.created_by} / 更新:{" "}
              {formatDateTime(announcement.updated_at)})
            </span>
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={onEdit}
            disabled={pending}
          >
            <PencilIcon data-icon="inline-start" />
            編集
          </Button>
          {status !== "ended" && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => setConfirm("end")}
              disabled={pending}
            >
              {end.isPending ? (
                <Loader2Icon
                  data-icon="inline-start"
                  className="animate-spin"
                />
              ) : (
                <SquareIcon data-icon="inline-start" />
              )}
              {status === "active" ? "今すぐ終了" : "取りやめる"}
            </Button>
          )}
          <Button
            type="button"
            variant="destructive"
            size="sm"
            onClick={() => setConfirm("delete")}
            disabled={pending}
          >
            {remove.isPending ? (
              <Loader2Icon data-icon="inline-start" className="animate-spin" />
            ) : (
              <Trash2Icon data-icon="inline-start" />
            )}
            削除
          </Button>
        </div>
      </div>
      {error && (
        <p className="mt-2 rounded-md bg-red-900/40 px-2 py-1 text-xs text-red-200">
          操作できませんでした: {describeApiError(error)}
        </p>
      )}
      <AlertDialog
        open={confirm !== null}
        onOpenChange={(open) => !open && setConfirm(null)}
      >
        <AlertDialogContent lang="ja">
          <AlertDialogHeader>
            <AlertDialogTitle>
              {confirm === "delete"
                ? "お知らせを削除しますか？"
                : "お知らせの表示を終了しますか？"}
            </AlertDialogTitle>
            <AlertDialogDescription>
              {confirm === "delete"
                ? "削除すると一覧から消えます (内容は監査ログに残ります)。終了済みとして残したい場合は「今すぐ終了」を使ってください。"
                : "終了日時を現在時刻にして、利用者の画面から取り下げます (開いたままの画面から消えるまで最大 5 分ほどかかります)。"}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>キャンセル</AlertDialogCancel>
            <AlertDialogAction
              variant={confirm === "delete" ? "destructive" : "default"}
              onClick={run}
            >
              {confirm === "delete" ? "削除" : "終了"}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </li>
  );
}

/** 現在時刻 (JST、分単位) を入力欄の初期値にする */
function nowJstInput(): string {
  return isoToJstInput(new Date().toISOString());
}

/** 入力を検証して api に送る形にする。誤りがあればメッセージを返す */
function buildAnnouncementInput(form: {
  kind: AnnouncementKind;
  body: string;
  bodyEn: string;
  linkUrl: string;
  startsAt: string;
  endsAt: string;
  dismissible: boolean;
  reshow: boolean;
}): { input: AnnouncementInput } | { error: string } {
  const body = form.body.trim();
  const bodyEn = form.bodyEn.trim();
  const linkUrl = form.linkUrl.trim();
  if (!body) return { error: "本文を入力してください" };
  if (
    charLength(body) > ANNOUNCEMENT_BODY_MAX_CHARS ||
    charLength(bodyEn) > ANNOUNCEMENT_BODY_MAX_CHARS
  ) {
    return {
      error: `本文は ${ANNOUNCEMENT_BODY_MAX_CHARS} 文字以内にしてください`,
    };
  }
  if (linkUrl) {
    if (charLength(linkUrl) > ANNOUNCEMENT_LINK_URL_MAX_CHARS) {
      return {
        error: `リンク先は ${ANNOUNCEMENT_LINK_URL_MAX_CHARS} 文字以内にしてください`,
      };
    }
    if (!isAllowedAnnouncementLink(linkUrl)) {
      return {
        error:
          "リンク先は http(s):// から始まる URL か、/ から始まるサイト内のパスにしてください",
      };
    }
  }
  const startsAt = jstInputToIso(form.startsAt);
  if (!startsAt) return { error: "表示開始の日時を入力してください" };
  let endsAt: string | null = null;
  if (form.endsAt) {
    endsAt = jstInputToIso(form.endsAt);
    if (!endsAt) return { error: "表示終了の日時が正しくありません" };
    // 同じ時刻は許す (予約中に取りやめたお知らせは開始 = 終了の空の期間になり、そのまま編集できるように)
    if (Date.parse(endsAt) < Date.parse(startsAt)) {
      return { error: "表示終了は表示開始以降にしてください" };
    }
  }
  return {
    input: {
      kind: form.kind,
      body,
      body_en: bodyEn || null,
      link_url: linkUrl || null,
      starts_at: startsAt,
      ends_at: endsAt,
      dismissible: form.dismissible,
      reshow: form.reshow,
    },
  };
}

function AnnouncementForm({
  announcement,
  onDone,
}: {
  announcement: AdminAnnouncement | null;
  onDone: () => void;
}) {
  const id = useId();
  const create = useCreateAnnouncement();
  const update = useUpdateAnnouncement();
  const [kind, setKind] = useState<AnnouncementKind>(
    announcement?.kind ?? "maintenance",
  );
  const [body, setBody] = useState(announcement?.body ?? "");
  const [bodyEn, setBodyEn] = useState(announcement?.body_en ?? "");
  const [linkUrl, setLinkUrl] = useState(announcement?.link_url ?? "");
  const [startsAt, setStartsAt] = useState(
    announcement ? isoToJstInput(announcement.starts_at) : nowJstInput(),
  );
  const [endsAt, setEndsAt] = useState(
    announcement?.ends_at ? isoToJstInput(announcement.ends_at) : "",
  );
  const [dismissible, setDismissible] = useState(
    announcement?.dismissible ?? true,
  );
  const [reshow, setReshow] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const pending = create.isPending || update.isPending;

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    const result = buildAnnouncementInput({
      kind,
      body,
      bodyEn,
      linkUrl,
      startsAt,
      endsAt,
      dismissible,
      reshow,
    });
    if ("error" in result) {
      setError(result.error);
      return;
    }
    setError(null);
    try {
      if (announcement) {
        await update.mutateAsync({ id: announcement.id, input: result.input });
      } else {
        await create.mutateAsync(result.input);
      }
      onDone();
    } catch (err) {
      setError(describeApiError(err));
    }
  };

  return (
    <form onSubmit={submit} className="flex flex-col gap-4 text-sm">
      <div className="flex flex-col gap-1">
        <label htmlFor={`${id}-kind`} className="text-xs text-neutral-400">
          種類 (バナーの色が変わります)
        </label>
        <select
          id={`${id}-kind`}
          value={kind}
          onChange={(e) => setKind(e.target.value as AnnouncementKind)}
          className={selectClass}
        >
          {(Object.keys(ANNOUNCEMENT_KIND_LABELS) as AnnouncementKind[]).map(
            (value) => (
              <option key={value} value={value}>
                {ANNOUNCEMENT_KIND_LABELS[value]}
              </option>
            ),
          )}
        </select>
      </div>
      <div className="flex flex-col gap-1">
        <label htmlFor={`${id}-body`} className="text-xs text-neutral-400">
          本文 (日本語、必須)
        </label>
        <Textarea
          id={`${id}-body`}
          value={body}
          onChange={(e) => setBody(e.target.value)}
          rows={3}
          required
        />
        <CharCount value={body} />
      </div>
      <div className="flex flex-col gap-1">
        <label htmlFor={`${id}-body-en`} className="text-xs text-neutral-400">
          本文 (英語、任意。空なら英語表示でも日本語の本文を出します)
        </label>
        <Textarea
          id={`${id}-body-en`}
          lang="en"
          value={bodyEn}
          onChange={(e) => setBodyEn(e.target.value)}
          rows={3}
        />
        <CharCount value={bodyEn} />
      </div>
      <div className="flex flex-col gap-1">
        <label htmlFor={`${id}-link`} className="text-xs text-neutral-400">
          リンク先 (任意。「詳しく見る」で開く https://... か /docs
          のようなサイト内のパス)
        </label>
        <Input
          id={`${id}-link`}
          value={linkUrl}
          onChange={(e) => setLinkUrl(e.target.value)}
          placeholder="https://discord.gg/..."
        />
      </div>
      <div className="grid gap-4 sm:grid-cols-2">
        <div className="flex flex-col gap-1">
          <label htmlFor={`${id}-start`} className="text-xs text-neutral-400">
            表示開始 (JST)
          </label>
          <Input
            id={`${id}-start`}
            type="datetime-local"
            value={startsAt}
            onChange={(e) => setStartsAt(e.target.value)}
            required
          />
        </div>
        <div className="flex flex-col gap-1">
          <label htmlFor={`${id}-end`} className="text-xs text-neutral-400">
            表示終了 (JST、空なら終了するまで表示)
          </label>
          <Input
            id={`${id}-end`}
            type="datetime-local"
            value={endsAt}
            onChange={(e) => setEndsAt(e.target.value)}
          />
        </div>
      </div>
      <label
        htmlFor={`${id}-dismissible`}
        className="flex items-center gap-2 text-neutral-200"
      >
        <Checkbox
          id={`${id}-dismissible`}
          checked={dismissible}
          onCheckedChange={(checked) => setDismissible(checked)}
        />
        利用者が閉じられるようにする (障害の告知などで出し続けたいときは外す)
      </label>
      {announcement && (
        <label
          htmlFor={`${id}-reshow`}
          className="flex items-center gap-2 text-neutral-200"
        >
          <Checkbox
            id={`${id}-reshow`}
            checked={reshow}
            onCheckedChange={(checked) => setReshow(checked)}
          />
          閉じた人にももう一度表示する
          (内容を大きく変えたとき。誤字の修正なら不要)
        </label>
      )}
      {error && (
        <p
          role="alert"
          className="rounded-md bg-red-900/40 px-2 py-1 text-xs text-red-200"
        >
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" onClick={onDone}>
          キャンセル
        </Button>
        <Button type="submit" disabled={pending}>
          {pending && (
            <Loader2Icon data-icon="inline-start" className="animate-spin" />
          )}
          {announcement ? "保存" : "作成"}
        </Button>
      </div>
    </form>
  );
}

function CharCount({ value }: { value: string }) {
  const count = charLength(value.trim());
  return (
    <span
      className={`self-end text-xs tabular-nums ${count > ANNOUNCEMENT_BODY_MAX_CHARS ? "text-red-300" : "text-neutral-500"}`}
    >
      {count} / {ANNOUNCEMENT_BODY_MAX_CHARS}
    </span>
  );
}
