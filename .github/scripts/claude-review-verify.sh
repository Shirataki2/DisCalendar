#!/usr/bin/env bash
# Claude 自動レビュー実行後に、対象コミットのレビュー完了記録が実際に投稿されたか検証し、
# GitHub Actions の Step Summary に結果を明示する。
#
# - Claude 本体が起動されずに終わった場合 (ワークフローファイル変更 PR の OIDC 検証スキップなど) は
#   「スキップ (未実行)」として明示し、「レビュー完了」と誤認させない。
# - Claude 本体が実行されたにもかかわらず、対象コミットの完了マーカー付きサマリーコメントが
#   投稿されていない (またはスキップ文言が記録された) 場合はエラー終了する。
#
# 環境変数:
#   REPO                      対象リポジトリ (owner/repo)
#   PR_NUMBER                 対象 PR 番号
#   HEAD_SHA                  今回のレビュー対象コミット SHA (40桁)
#   REVIEW_MODE               full | incremental
#   LAST_REVIEWED_SHA         前回レビュー済みコミット SHA (初回は空)
#   COMPARE_STATUS            ahead | diverged | identical | unavailable | none
#   EXECUTION_OUTPUT_FILE     claude-execution-output.json のパス
#   GITHUB_STEP_SUMMARY       GitHub Actions の Step Summary ファイル (任意)
#   ISSUE_COMMENTS_JSON_FILE  テスト用: gh api issues/{pr}/comments の代替 JSON ファイル
#   REVIEW_COMMENTS_JSON_FILE テスト用: gh api pulls/{pr}/comments の代替 JSON ファイル
set -euo pipefail

: "${REPO:?REPO is required}"
: "${PR_NUMBER:?PR_NUMBER is required}"
: "${HEAD_SHA:?HEAD_SHA is required}"
: "${REVIEW_MODE:?REVIEW_MODE is required}"

head_short_sha="${HEAD_SHA:0:7}"
last_reviewed_sha="${LAST_REVIEWED_SHA:-}"
last_reviewed_short_sha="${last_reviewed_sha:0:7}"
compare_status="${COMPARE_STATUS:-none}"

append_summary() {
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    cat >> "$GITHUB_STEP_SUMMARY"
  fi
}

fetch_issue_comments_json() {
  if [ -n "${ISSUE_COMMENTS_JSON_FILE:-}" ]; then
    cat "$ISSUE_COMMENTS_JSON_FILE"
  else
    gh api --paginate "repos/${REPO}/issues/${PR_NUMBER}/comments"
  fi
}

fetch_review_comments_json() {
  if [ -n "${REVIEW_COMMENTS_JSON_FILE:-}" ]; then
    cat "$REVIEW_COMMENTS_JSON_FILE"
  else
    gh api --paginate "repos/${REPO}/pulls/${PR_NUMBER}/comments"
  fi
}

if [ "$REVIEW_MODE" = "incremental" ]; then
  if [ "$compare_status" = "ahead" ] || [ "$compare_status" = "diverged" ]; then
    mode_label="追加 push 差分レビュー (\`${last_reviewed_short_sha}..${head_short_sha}\`, compare=\`${compare_status}\`)"
  else
    mode_label="追加 push 再レビュー (前回 \`${last_reviewed_short_sha}\` と比較不可のため PR 全体を確認, compare=\`${compare_status}\`)"
  fi
else
  mode_label="初回レビュー (PR 全体)"
fi

# claude-code-action はワークフローファイル自体を変更する PR では OIDC 検証により
# Claude 本体を起動せずに終了する (execution-output ファイルが生成されない)。
# この場合を「レビュー完了」と誤認させないよう、未実行スキップとして明示する。
if [ -z "${EXECUTION_OUTPUT_FILE:-}" ] || [ ! -f "$EXECUTION_OUTPUT_FILE" ]; then
  echo "::notice::Claude の実行ログが生成されませんでした (ワークフローファイル変更 PR による検証スキップ等)。この実行ではレビューは行われていません。"
  append_summary <<EOF
### Claude Code Review: ⏭️ スキップ (Claude 未実行)

- **PR**: #${PR_NUMBER}
- **種別**: ${mode_label}
- **対象コミット**: \`${head_short_sha}\` (\`${HEAD_SHA}\`)
- **理由**: \`claude-code-action\` が Claude 本体を起動せずに終了しました (ワークフロー変更 PR の OIDC 検証スキップなど)。この実行では差分レビューは行われていません。
EOF
  exit 0
fi

issue_comments_json="$(fetch_issue_comments_json)"
review_comments_json="$(fetch_review_comments_json)"

marker="<!-- claude-code-review:head=${HEAD_SHA} -->"

# 対象コミットの明示的な完了マーカーのみを成功判定に使う。
# レビュー中に別ワークフロー (@claude 応答など) が投稿した無関係なコメントは対象外とする。
marked_summary_count="$(jq -s --arg marker "$marker" '
  (add // [])
  | map(select(.user.login == "claude[bot]" and ((.body // "") | contains($marker))))
  | length
' <<< "$issue_comments_json")"

inline_count="$(jq -s --arg head "$HEAD_SHA" '
  (add // [])
  | map(
      select(
        .user.login == "claude[bot]"
        and .in_reply_to_id == null
        and (.original_commit_id == $head)
      )
    )
  | length
' <<< "$review_comments_json")"

total_tool_calls="$(jq -r '
  if type == "array" then
    [.[] | select(.type == "assistant") | .message.content[]? | select(.type == "tool_use")] | length
  else
    0
  end
' "$EXECUTION_OUTPUT_FILE" 2>/dev/null || echo 0)"

diff_tool_calls="$(jq -r '
  if type == "array" then
    [
      .[]
      | select(.type == "assistant")
      | .message.content[]?
      | select(.type == "tool_use")
      | select(
          .name == "Read"
          or (
            .name == "Bash"
            and ((.input.command // "") | test("gh pr diff|/compare/|git diff|git show"))
          )
        )
    ] | length
  else
    0
  end
' "$EXECUTION_OUTPUT_FILE" 2>/dev/null || echo 0)"

looks_skipped="$(jq -r '
  if type == "array" then
    (
      [.[] | select(.type == "result") | (.result // "")]
      | join("\n")
      | test("already commented on this PR|No agents were run against the diff"; "i")
    )
  else
    false
  end
' "$EXECUTION_OUTPUT_FILE" 2>/dev/null || echo false)"

if [ "$marked_summary_count" -gt 0 ] && [ "$looks_skipped" != "true" ]; then
  if [ "$diff_tool_calls" -eq 0 ]; then
    echo "::warning::完了コメントは投稿されましたが、実行ログ上で差分・ファイル確認ツールの呼び出しが検出されませんでした。"
  fi

  append_summary <<EOF
### Claude Code Review: ✅ レビュー完了

- **PR**: #${PR_NUMBER}
- **種別**: ${mode_label}
- **対象コミット**: \`${head_short_sha}\` (\`${HEAD_SHA}\`)
- **投稿結果**: インラインコメント ${inline_count} 件 / 完了サマリーコメント ${marked_summary_count} 件
- **実行記録**: ツール呼び出し ${total_tool_calls} 回 (差分・ファイル確認 ${diff_tool_calls} 回) — 詳細は artifact \`claude-execution-output\` を参照
EOF
  exit 0
fi

echo "::error::未レビューのコミット ${head_short_sha} に対して Claude のレビュー完了記録が投稿されませんでした (スキップまたは途中終了の可能性があります)。artifact の claude-execution-output を確認してください。"
append_summary <<EOF
### Claude Code Review: ❌ レビュー未完了 (スキップまたは完了記録の欠落を検出)

- **PR**: #${PR_NUMBER}
- **種別**: ${mode_label}
- **対象コミット**: \`${head_short_sha}\` (\`${HEAD_SHA}\`)
- **投稿結果**: インラインコメント ${inline_count} 件 / 完了サマリーコメント ${marked_summary_count} 件
- **スキップ文言の検出**: \`${looks_skipped}\`
- **実行記録**: ツール呼び出し ${total_tool_calls} 回 (差分・ファイル確認 ${diff_tool_calls} 回) — 詳細は artifact \`claude-execution-output\` を参照
EOF
exit 1
