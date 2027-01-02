"use client";

import { useQuery } from "@tanstack/react-query";
import { PlusIcon, XIcon } from "lucide-react";
import { useEffect, useState } from "react";
import { useLanguage } from "@/components/language-provider";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { api, describeApiError } from "@/lib/api";
import { type MemberCandidate, POLL_INVITEES_MAX } from "@/lib/api/types";
import { useMemberProfilesQuery } from "@/lib/query/guild";
import { queryKeys } from "@/lib/query/keys";

const SEARCH_DELAY_MS = 300;

/** 日程調整で回答してほしい人を、名前で探して選ぶ (#545)。`keyword` は保存時に入力の残りを確かめるため親が持つ */
export function PollInviteesField({
  guildId,
  editing,
  value,
  onChange,
  keyword,
  onKeywordChange,
}: {
  guildId: string;
  /** 作成済みの日程調整の編集か。投稿済みの投票メッセージでは通知されないので、案内を変える */
  editing: boolean;
  value: string[];
  onChange: (value: string[]) => void;
  keyword: string;
  onKeywordChange: (value: string) => void;
}) {
  const { t, language } = useLanguage();
  const trimmed = keyword.trim();
  const [searched, setSearched] = useState("");
  // 日本語入力の変換中は、確定前の読みで検索しない
  const [composing, setComposing] = useState(false);
  useEffect(() => {
    if (composing) return;
    const timer = setTimeout(() => setSearched(trimmed), SEARCH_DELAY_MS);
    return () => clearTimeout(timer);
  }, [trimmed, composing]);
  const search = useQuery({
    queryKey: queryKeys.guild.memberSearch(guildId, searched),
    queryFn: ({ signal }) =>
      api.guilds.searchMembers(guildId, searched, signal),
    enabled: searched !== "" && searched === trimmed,
    staleTime: 60_000,
    retry: false,
  });
  // 前から指定していた人の名前だけを取得する。この画面で選んだ人の名前は検索結果で分かっている
  const [initial] = useState(value);
  const profiles = useMemberProfilesQuery(guildId, initial, true);
  const [picked, setPicked] = useState<Record<string, string>>({});
  const nameOf = (id: string) =>
    picked[id] ??
    profiles.data?.find((p) => p.user_id === id)?.display_name ??
    id;
  const full = value.length >= POLL_INVITEES_MAX;
  const candidates = (search.data ?? []).filter(
    (c) => !value.includes(c.user_id),
  );
  const add = (candidate: MemberCandidate) => {
    setPicked({ ...picked, [candidate.user_id]: candidate.display_name });
    onChange([...value, candidate.user_id]);
    onKeywordChange("");
  };
  return (
    <section aria-labelledby="poll-invitees-heading" className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <h3 id="poll-invitees-heading" className="text-sm font-medium">
          {t("回答してほしい人（任意）")}
        </h3>
        <span className="text-xs text-muted-foreground">
          {value.length} / {POLL_INVITEES_MAX}
        </span>
      </div>
      <p id="poll-invitees-help" className="text-xs text-muted-foreground">
        {t(
          editing
            ? "投稿済みの投票メッセージでは、追加した人に通知されません。保存した後に「未回答の人に呼びかける」で知らせてください。"
            : "Discord の投票メッセージでメンションします。指定していない人も回答できます。",
        )}
      </p>
      {value.length > 0 && (
        <ul className="flex flex-wrap gap-2">
          {value.map((id) => (
            <li
              key={id}
              className="flex min-w-0 items-center gap-1 rounded-full border bg-muted py-0.5 pr-0.5 pl-3 text-sm"
            >
              <span className="min-w-0 break-all">{nameOf(id)}</span>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                className="rounded-full"
                aria-label={t("{name}を外す", { name: nameOf(id) })}
                onClick={() => onChange(value.filter((other) => other !== id))}
              >
                <XIcon />
              </Button>
            </li>
          ))}
        </ul>
      )}
      <Input
        aria-label={t("メンバーの名前かユーザーID")}
        aria-describedby="poll-invitees-help"
        placeholder={t("名前で検索して追加")}
        maxLength={32}
        autoComplete="off"
        value={keyword}
        disabled={full}
        onChange={(event) => onKeywordChange(event.target.value)}
        onCompositionStart={() => setComposing(true)}
        onCompositionEnd={() => setComposing(false)}
        onKeyDown={(event) => {
          // 名前を探している途中の Enter で日程調整を保存しない
          if (event.key === "Enter") event.preventDefault();
        }}
      />
      {trimmed !== "" && !full && (
        <div aria-live="polite" className="text-sm">
          {search.isError ? (
            <p className="text-destructive">
              {describeApiError(search.error, language)}
            </p>
          ) : searched !== trimmed || search.isPending ? (
            <p className="text-muted-foreground">
              {t(composing ? "変換を確定すると検索します。" : "検索中…")}
            </p>
          ) : candidates.length === 0 ? (
            <p className="text-muted-foreground">
              {t("追加できるメンバーが見つかりません。")}
            </p>
          ) : (
            <ul
              aria-label={t("メンバーの候補")}
              className="max-h-48 overflow-y-auto rounded-md border p-1"
            >
              {candidates.map((candidate) => (
                <li key={candidate.user_id}>
                  <Button
                    type="button"
                    variant="ghost"
                    className="h-auto min-h-11 w-full justify-start gap-2 whitespace-normal text-left"
                    onClick={() => add(candidate)}
                  >
                    <PlusIcon />
                    <span className="min-w-0 break-all">
                      {candidate.display_name}{" "}
                      <span className="text-xs text-muted-foreground">
                        @{candidate.username}
                      </span>
                    </span>
                  </Button>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </section>
  );
}
