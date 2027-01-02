import type { PollDetail, PollRemindStatus } from "@/lib/api/types";

/** 回答してほしい人の回答状況。答えていない候補が残る人 (`done` が false) を先に並べる */
export function pollInviteeStates(
  poll: Pick<PollDetail, "invitees" | "options">,
) {
  return poll.invitees
    .map((invitee) => ({
      ...invitee,
      done: invitee.answered >= poll.options.length,
    }))
    .sort((a, b) => Number(a.done) - Number(b.done));
}

/** 呼びかけの結果の案内。投稿できなかった理由は、利用者が直せるように書き分ける */
export const remindMessages: Record<PollRemindStatus, string> = {
  sent: "未回答の{count}人に Discord で呼びかけました。",
  not_configured:
    "日程調整の投稿先が未設定のため、呼びかけられません。サーバー設定で投稿先のチャンネルを選んでください。",
  closed: "回答の受付が終了しているため、呼びかけられません。",
  no_unanswered: "未回答の人はいません。",
  too_soon:
    "前の呼びかけから1時間たっていません。時間をおいて呼びかけてください。",
  forbidden:
    "投稿先のチャンネルに Bot が書き込めないため、呼びかけられませんでした。チャンネルの権限設定を確認してください。",
  channel_not_found:
    "投稿先のチャンネルが見つからないため、呼びかけられませんでした。サーバー設定で投稿先を選び直してください。",
  failed:
    "Discord に投稿できませんでした。時間をおいてもう一度お試しください。",
  unknown:
    "呼びかけを投稿できたか確認できませんでした。Discord のチャンネルを確認してください。",
};
