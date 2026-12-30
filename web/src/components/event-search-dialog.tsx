"use client";

import { useEffect, useRef, useState } from "react";
import { useLanguage } from "@/components/language-provider";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { describeApiError } from "@/lib/api";
import {
  type ApiEvent,
  EVENT_SEARCH_KEYWORD_MAX_CHARS,
  type EventSearchScope,
} from "@/lib/api/types";
import { describeEventRange } from "@/lib/calendar-events";
import { useEventSearchQuery } from "@/lib/query/events";
import { cn } from "@/lib/utils";

const SCOPE_LABELS: Record<EventSearchScope, string> = {
  future: "未来",
  past: "過去",
  all: "すべて",
};
const SCOPES = Object.keys(SCOPE_LABELS) as EventSearchScope[];

/** 入力が止まってから検索するまでの時間 */
const SEARCH_DELAY_MS = 300;

interface Props {
  guildId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** 候補を選んだとき。ダイアログは自分で閉じる */
  onSelect: (event: ApiEvent) => void;
}

/**
 * サーバー内の全期間の予定をキーワードで探すダイアログ (#488)。
 * キーワードと範囲は閉じても覚えておき、別の候補を選び直せるようにする
 */
export function EventSearchDialog({
  guildId,
  open,
  onOpenChange,
  onSelect,
}: Props) {
  const { t } = useLanguage();
  const [keyword, setKeyword] = useState("");
  const [scope, setScope] = useState<EventSearchScope>("future");
  const inputRef = useRef<HTMLInputElement>(null);
  // 候補を選んで閉じるときは、続けて開く予定の詳細からフォーカスを奪わないよう、検索ボタンへ戻さない
  const selected = useRef(false);

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        selected.current = false;
        onOpenChange(next);
      }}
    >
      <DialogContent
        initialFocus={inputRef}
        finalFocus={() => !selected.current}
        // 候補の数で入力欄の位置が動かないよう、上端を固定する
        className="top-[8dvh] flex max-h-[84dvh] translate-y-0 flex-col sm:max-w-lg"
      >
        <DialogHeader>
          <DialogTitle>{t("予定を検索")}</DialogTitle>
          <DialogDescription>
            {t("このサーバーの予定を、タイトル・説明・場所から探します。")}
          </DialogDescription>
        </DialogHeader>
        <SearchBody
          guildId={guildId}
          keyword={keyword}
          onKeywordChange={setKeyword}
          scope={scope}
          onScopeChange={setScope}
          inputRef={inputRef}
          onSelect={(event) => {
            selected.current = true;
            onOpenChange(false);
            onSelect(event);
          }}
        />
      </DialogContent>
    </Dialog>
  );
}

/** ダイアログの中身。開いている間だけマウントされるので、閉じている間は検索しない */
function SearchBody({
  guildId,
  keyword,
  onKeywordChange,
  scope,
  onScopeChange,
  inputRef,
  onSelect,
}: {
  guildId: string;
  keyword: string;
  onKeywordChange: (keyword: string) => void;
  scope: EventSearchScope;
  onScopeChange: (scope: EventSearchScope) => void;
  inputRef: React.RefObject<HTMLInputElement | null>;
  onSelect: (event: ApiEvent) => void;
}) {
  const { t } = useLanguage();
  const trimmed = keyword.trim();
  const [searched, setSearched] = useState(trimmed);
  // 日本語入力の変換中は、確定前の読みで検索しない
  const [composing, setComposing] = useState(false);
  useEffect(() => {
    if (composing) return;
    const timer = setTimeout(() => setSearched(trimmed), SEARCH_DELAY_MS);
    return () => clearTimeout(timer);
  }, [trimmed, composing]);

  return (
    <>
      <form
        className="flex flex-col gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          setSearched(trimmed);
        }}
      >
        <Input
          ref={inputRef}
          type="search"
          enterKeyHint="search"
          autoComplete="off"
          aria-label={t("キーワード")}
          placeholder={t("キーワードを入力")}
          maxLength={EVENT_SEARCH_KEYWORD_MAX_CHARS}
          value={keyword}
          onChange={(event) => onKeywordChange(event.target.value)}
          onCompositionStart={() => setComposing(true)}
          onCompositionEnd={() => setComposing(false)}
          onFocus={(event) => event.currentTarget.select()}
        />
        <fieldset className="flex flex-wrap items-center gap-x-4">
          <legend className="sr-only">{t("検索する範囲")}</legend>
          {SCOPES.map((value) => (
            <label key={value} className="flex min-h-11 items-center gap-2">
              <input
                type="radio"
                name="event-search-scope"
                checked={scope === value}
                onChange={() => onScopeChange(value)}
              />
              {t(SCOPE_LABELS[value])}
            </label>
          ))}
        </fieldset>
      </form>
      {trimmed && searched && (
        <SearchResults
          guildId={guildId}
          keyword={searched}
          scope={scope}
          onSelect={onSelect}
        />
      )}
    </>
  );
}

function SearchResults({
  guildId,
  keyword,
  scope,
  onSelect,
}: {
  guildId: string;
  keyword: string;
  scope: EventSearchScope;
  onSelect: (event: ApiEvent) => void;
}) {
  const { t, language } = useLanguage();
  const search = useEventSearchQuery(guildId, keyword, scope);

  if (search.isPending) {
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("検索中…")}
      </p>
    );
  }
  if (search.isError) {
    return (
      <div role="alert" className="flex flex-col items-start gap-2 text-sm">
        <p className="text-destructive">
          {t("予定を検索できませんでした:")}{" "}
          {describeApiError(search.error, language)}
        </p>
        <Button
          type="button"
          variant="outline"
          size="sm"
          onClick={() => void search.refetch()}
        >
          {t("再試行")}
        </Button>
      </div>
    );
  }

  const { events, truncated } = search.data;
  return (
    <>
      <p role="status" className="text-sm text-muted-foreground">
        {events.length === 0
          ? t(
              "一致する予定はありません。キーワードや範囲を変えてお試しください。",
            )
          : truncated
            ? t(
                "一致する予定が多いため、先頭の {count} 件だけを表示しています。キーワードを絞り込んでください。",
                { count: events.length },
              )
            : t("{count} 件見つかりました", { count: events.length })}
      </p>
      {events.length > 0 && (
        <ul
          aria-label={t("検索結果")}
          className={cn(
            // 選択中の枠線が切れないよう、スクロールの内側に余白を取る
            "-mx-1 min-h-0 overflow-y-auto p-1",
            // 前のキーワード・範囲の結果を出している間
            search.isPlaceholderData && "opacity-60",
          )}
        >
          {events.map((event) => (
            <li key={event.id}>
              <button
                type="button"
                onClick={() => onSelect(event)}
                className="flex min-h-11 w-full items-start gap-2.5 rounded-lg px-2 py-2 text-left outline-none hover:bg-foreground/10 focus-visible:ring-3 focus-visible:ring-ring/50"
              >
                <span
                  aria-hidden
                  className="mt-1 size-3 shrink-0 rounded-full"
                  style={{ backgroundColor: event.color }}
                />
                <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                  <span className="break-words font-medium">{event.name}</span>
                  <span className="text-xs text-muted-foreground tabular-nums">
                    {describeEventRange(event, language)}
                  </span>
                  {event.location && (
                    <span className="truncate text-xs text-muted-foreground">
                      {event.location}
                    </span>
                  )}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}
