"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { BellRingIcon } from "lucide-react";
import { useLanguage } from "@/components/language-provider";
import { LocalizedDate } from "@/components/localized-date";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardFooter,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { api, describeApiError } from "@/lib/api";
import type { PollDetail } from "@/lib/api/types";
import { pollInviteeStates, remindMessages } from "@/lib/poll-invitees";
import { useMemberProfilesQuery } from "@/lib/query/guild";
import { queryKeys } from "@/lib/query/keys";
import { cn } from "@/lib/utils";

/** 回答してほしい人の回答状況と、未回答の人への呼びかけ (#545) */
export function PollInviteesCard({
  poll,
  canRemind,
}: {
  poll: PollDetail;
  /** 呼びかけのボタンを出すか (受付中で、予定の編集権限がある) */
  canRemind: boolean;
}) {
  const { t, language } = useLanguage();
  const client = useQueryClient();
  const profiles = useMemberProfilesQuery(
    poll.guild_id,
    poll.invitees.map((i) => i.user_id),
    true,
  );
  const remind = useMutation({
    mutationFn: () => api.polls.remind(poll.guild_id, poll.id),
    onSettled: () =>
      client.invalidateQueries({
        queryKey: queryKeys.polls.detail(poll.guild_id, poll.id),
      }),
  });
  if (poll.invitees.length === 0) return null;
  const invitees = pollInviteeStates(poll);
  const unanswered = invitees.filter((i) => !i.done).length;
  return (
    <Card role="region" aria-labelledby="poll-invitees-title">
      <CardHeader>
        <CardTitle>
          <h2 id="poll-invitees-title" className="font-semibold">
            {t("回答してほしい人")}
          </h2>
        </CardTitle>
        <CardDescription className="tabular-nums">
          {unanswered
            ? t("{total}人中{count}人が未回答です。", {
                total: invitees.length,
                count: unanswered,
              })
            : t("全員が回答しました。")}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <ul className="divide-y divide-border text-sm">
          {invitees.map((invitee) => {
            const member = profiles.data?.find(
              (p) => p.user_id === invitee.user_id,
            );
            return (
              <li
                key={invitee.user_id}
                className="flex items-center justify-between gap-2 py-2"
              >
                <span className="flex min-w-0 items-center gap-2">
                  {member?.avatar_url && (
                    // biome-ignore lint/performance/noImgElement: Discord CDN のアバターを直接表示する
                    <img
                      src={member.avatar_url}
                      alt=""
                      className="size-6 shrink-0 rounded-full"
                    />
                  )}
                  <span className="min-w-0 break-words">
                    {member?.display_name ?? invitee.user_id}
                    {invitee.user_id === poll.current_user_id && t("（自分）")}
                  </span>
                </span>
                <Badge
                  variant={invitee.done ? "secondary" : "outline"}
                  className="shrink-0 tabular-nums"
                >
                  {invitee.done
                    ? t("回答済み")
                    : invitee.answered === 0
                      ? t("未回答")
                      : t("{total}件中{count}件に回答", {
                          total: poll.options.length,
                          count: invitee.answered,
                        })}
                </Badge>
              </li>
            );
          })}
        </ul>
      </CardContent>
      {canRemind && (unanswered > 0 || remind.data || remind.isError) && (
        <CardFooter className="flex-col items-start gap-2">
          {unanswered > 0 && (
            <Button
              variant="outline"
              className="min-h-11"
              disabled={remind.isPending || poll.next_reminder_at !== null}
              onClick={() => {
                if (
                  window.confirm(
                    t("未回答の{count}人に Discord で呼びかけますか？", {
                      count: unanswered,
                    }),
                  )
                )
                  remind.mutate();
              }}
            >
              <BellRingIcon />
              {remind.isPending
                ? t("呼びかけています…")
                : t("未回答の人に呼びかける")}
            </Button>
          )}
          {unanswered > 0 && poll.next_reminder_at && (
            <p className="text-sm text-muted-foreground">
              {t("呼びかけは1時間に1回までです。次に呼びかけられる時刻: ")}
              <LocalizedDate value={poll.next_reminder_at} />
            </p>
          )}
          {(remind.data || remind.isError) && (
            <p
              role={remind.data?.status === "sent" ? "status" : "alert"}
              className={cn(
                "text-sm",
                remind.data?.status !== "sent" && "text-destructive",
              )}
            >
              {remind.data
                ? t(remindMessages[remind.data.status], {
                    count: remind.data.count,
                  })
                : describeApiError(remind.error, language)}
            </p>
          )}
        </CardFooter>
      )}
    </Card>
  );
}
