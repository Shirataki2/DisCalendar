#!/usr/bin/env bash
# Claude 自動レビューの実行前に対象コミットのレビュー済み状態を判定する。
#
# 使い方:
#   REPO=owner/repo PR_NUMBER=123 HEAD_SHA=<40桁SHA> \
#     .github/scripts/claude-review-state.sh
#
# 環境変数:
#   REPO                     対象リポジトリ (owner/repo)
#   PR_NUMBER                対象 PR 番号
#   HEAD_SHA                 対象 PR の最新コミット SHA (40桁)
#   GITHUB_OUTPUT            GitHub Actions の出力ファイル (未設定時は stdout)
#   GITHUB_STEP_SUMMARY      GitHub Actions の Step Summary ファイル (任意)
#   PR_JSON_FILE             テスト用: gh api pulls/{pr} の代替 JSON ファイル
#   ISSUE_COMMENTS_JSON_FILE テスト用: gh api issues/{pr}/comments の代替 JSON ファイル
#   REVIEW_COMMENTS_JSON_FILE テスト用: gh api pulls/{pr}/comments の代替 JSON ファイル
#   COMPARE_JSON_FILE        テスト用: gh api compare/... の代替 JSON ファイル
#   COMPARE_UNAVAILABLE      テスト用: 1 を指定すると compare API 失敗を模擬
set -euo pipefail

: "${REPO:?REPO is required}"
: "${PR_NUMBER:?PR_NUMBER is required}"
: "${HEAD_SHA:?HEAD_SHA is required}"

head_short_sha="${HEAD_SHA:0:7}"

write_output() {
  local key="$1"
  local value="$2"
  if [ -n "${GITHUB_OUTPUT:-}" ]; then
    printf '%s=%s\n' "$key" "$value" >> "$GITHUB_OUTPUT"
  else
    printf '%s=%s\n' "$key" "$value"
  fi
}

append_summary() {
  if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
    cat >> "$GITHUB_STEP_SUMMARY"
  fi
}

fetch_pr_json() {
  if [ -n "${PR_JSON_FILE:-}" ]; then
    cat "$PR_JSON_FILE"
  else
    gh api "repos/${REPO}/pulls/${PR_NUMBER}"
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

fetch_compare_json() {
  local base_sha="$1"
  local head_sha="$2"
  if [ "${COMPARE_UNAVAILABLE:-0}" = "1" ]; then
    return 1
  fi
  if [ -n "${COMPARE_JSON_FILE:-}" ]; then
    cat "$COMPARE_JSON_FILE"
  else
    gh api "repos/${REPO}/compare/${base_sha}...${head_sha}"
  fi
}

pr_json="$(fetch_pr_json)"
pr_state="$(jq -r '.state // ""' <<< "$pr_json")"
pr_draft="$(jq -r '.draft // false' <<< "$pr_json")"

if [ "$pr_state" != "open" ] || [ "$pr_draft" = "true" ]; then
  write_output "should_review" "false"
  write_output "skip_reason" "closed_or_draft"
  write_output "review_mode" "skip"
  write_output "head_sha" "$HEAD_SHA"
  write_output "head_short_sha" "$head_short_sha"
  write_output "last_reviewed_sha" ""
  write_output "last_reviewed_short_sha" ""
  write_output "compare_status" "none"
  write_output "review_started_at" ""

  echo "::notice::PR #${PR_NUMBER} は open かつ非 draft ではないため Claude のレビューをスキップしました (state=${pr_state}, draft=${pr_draft})"
  append_summary <<EOF
### Claude Code Review: ⏭️ スキップ (対象外の PR 状態)

- **PR**: #${PR_NUMBER}
- **対象コミット**: \`${head_short_sha}\` (\`${HEAD_SHA}\`)
- **理由**: PR がクローズまたはドラフトのためレビューを省略しました (\`state=${pr_state}\`, \`draft=${pr_draft}\`)。
EOF
  exit 0
fi

issue_comments_json="$(fetch_issue_comments_json)"
review_comments_json="$(fetch_review_comments_json)"

# 過去に Claude がレビュー完了したコミット SHA の一覧 ({sha, created_at, source}) を作る。
# - Issue コメント: 末尾の <!-- claude-code-review:head=<40桁SHA> --> マーカー
# - Review コメント: スレッド先頭 (in_reply_to_id == null) の original_commit_id
reviewed_from_issues="$(jq -s '
  (add // [])
  | map(select(.user.login == "claude[bot]"))
  | map(
      . as $c
      | [($c.body // "") | match("<!-- claude-code-review:head=(?<sha>[0-9a-f]{40}) -->"; "g")]
      | if length > 0 then
          {
            sha: (last.captures[0].string),
            created_at: ($c.created_at // ""),
            source: "issue_comment"
          }
        else
          empty
        end
    )
' <<< "$issue_comments_json")"

reviewed_from_inline="$(jq -s '
  (add // [])
  | map(
      select(
        .user.login == "claude[bot]"
        and .in_reply_to_id == null
        and ((.original_commit_id // "") | test("^[0-9a-f]{40}$"))
      )
      | {
          sha: .original_commit_id,
          created_at: (.created_at // ""),
          source: "inline_comment"
        }
    )
' <<< "$review_comments_json")"

reviewed_entries="$(jq -n \
  --argjson a "$reviewed_from_issues" \
  --argjson b "$reviewed_from_inline" \
  '($a + $b) | sort_by(.created_at)')"

already_reviewed="$(jq -r --arg head "$HEAD_SHA" \
  'any(.[]; .sha == $head)' <<< "$reviewed_entries")"

if [ "$already_reviewed" = "true" ]; then
  write_output "should_review" "false"
  write_output "skip_reason" "already_reviewed"
  write_output "review_mode" "skip"
  write_output "head_sha" "$HEAD_SHA"
  write_output "head_short_sha" "$head_short_sha"
  write_output "last_reviewed_sha" "$HEAD_SHA"
  write_output "last_reviewed_short_sha" "$head_short_sha"
  write_output "compare_status" "none"
  write_output "review_started_at" ""

  echo "::notice::コミット ${head_short_sha} はすでに Claude のレビュー済みのためスキップしました"
  append_summary <<EOF
### Claude Code Review: ⏭️ スキップ (既レビュー済みコミット)

- **PR**: #${PR_NUMBER}
- **対象コミット**: \`${head_short_sha}\` (\`${HEAD_SHA}\`)
- **理由**: このコミットに対する Claude のレビュー結果がすでに投稿されているため、重複コメントを避ける目的でスキップしました。
EOF
  exit 0
fi

last_reviewed_sha="$(jq -r 'if length > 0 then last.sha else "" end' <<< "$reviewed_entries")"
last_reviewed_short_sha="${last_reviewed_sha:0:7}"

if [ -n "$last_reviewed_sha" ]; then
  review_mode="incremental"
  if compare_json="$(fetch_compare_json "$last_reviewed_sha" "$HEAD_SHA" 2>/dev/null)"; then
    compare_status="$(jq -r '.status // "unavailable"' <<< "$compare_json")"
  else
    compare_status="unavailable"
  fi
else
  review_mode="full"
  compare_status="none"
fi

review_started_at="$(date -u +"%Y-%m-%dT%H:%M:%SZ")"

write_output "should_review" "true"
write_output "skip_reason" ""
write_output "review_mode" "$review_mode"
write_output "head_sha" "$HEAD_SHA"
write_output "head_short_sha" "$head_short_sha"
write_output "last_reviewed_sha" "$last_reviewed_sha"
write_output "last_reviewed_short_sha" "$last_reviewed_short_sha"
write_output "compare_status" "$compare_status"
write_output "review_started_at" "$review_started_at"
