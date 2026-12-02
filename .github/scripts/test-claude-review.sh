#!/usr/bin/env bash
# .github/scripts/claude-review-state.sh と claude-review-verify.sh のテスト。
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
state_script="$root/.github/scripts/claude-review-state.sh"
verify_script="$root/.github/scripts/claude-review-verify.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

sha1="1111111111111111111111111111111111111111"
sha2="2222222222222222222222222222222222222222"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

assert_eq() {
  local actual="$1"
  local expected="$2"
  local msg="$3"
  if [ "$actual" != "$expected" ]; then
    fail "${msg}: expected='${expected}' actual='${actual}'"
  fi
}

assert_contains() {
  local haystack="$1"
  local needle="$2"
  local msg="$3"
  if [[ "$haystack" != *"$needle"* ]]; then
    fail "${msg}: expected to contain '${needle}', got:\n${haystack}"
  fi
}

get_output() {
  local file="$1"
  local key="$2"
  awk -F= -v k="$key" '$1 == k { sub(/^[^=]*=/, ""); print; exit }' "$file"
}

cat > "$tmp/pr-open.json" <<'EOF'
{"state":"open","draft":false}
EOF

cat > "$tmp/pr-draft.json" <<'EOF'
{"state":"open","draft":true}
EOF

cat > "$tmp/empty.json" <<'EOF'
[]
EOF

cat > "$tmp/compare-ahead.json" <<'EOF'
{"status":"ahead","ahead_by":1}
EOF

# 1. 初回レビュー (コメント無し)
out="$tmp/out1.txt"
sum="$tmp/sum1.md"
: > "$out"
: > "$sum"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha1" \
  GITHUB_OUTPUT="$out" GITHUB_STEP_SUMMARY="$sum" \
  PR_JSON_FILE="$tmp/pr-open.json" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/empty.json" \
  bash "$state_script"
assert_eq "$(get_output "$out" should_review)" "true" "case1 should_review"
assert_eq "$(get_output "$out" review_mode)" "full" "case1 review_mode"
assert_eq "$(get_output "$out" last_reviewed_sha)" "" "case1 last_reviewed_sha"

# 2. 初回レビュー済み (完了マーカー付き) + 追加 push (sha2)
cat > "$tmp/issues-sha1.json" <<EOF
[
  {
    "user": {"login": "claude[bot]"},
    "created_at": "2026-09-17T04:54:41Z",
    "body": "## Code review\n\n問題なし。\n\n<!-- claude-code-review:head=${sha1} -->"
  }
]
EOF

out="$tmp/out2.txt"
sum="$tmp/sum2.md"
: > "$out"
: > "$sum"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha2" \
  GITHUB_OUTPUT="$out" GITHUB_STEP_SUMMARY="$sum" \
  PR_JSON_FILE="$tmp/pr-open.json" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-sha1.json" \
  COMPARE_JSON_FILE="$tmp/compare-ahead.json" \
  bash "$state_script"
assert_eq "$(get_output "$out" should_review)" "true" "case2 should_review"
assert_eq "$(get_output "$out" review_mode)" "incremental" "case2 review_mode"
assert_eq "$(get_output "$out" last_reviewed_sha)" "$sha1" "case2 last_reviewed_sha"
assert_eq "$(get_output "$out" compare_status)" "ahead" "case2 compare_status"

# 3. 同一コミット再実行 (完了マーカー付き) -> スキップ
out="$tmp/out3.txt"
sum="$tmp/sum3.md"
: > "$out"
: > "$sum"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha1" \
  GITHUB_OUTPUT="$out" GITHUB_STEP_SUMMARY="$sum" \
  PR_JSON_FILE="$tmp/pr-open.json" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-sha1.json" \
  bash "$state_script" > /dev/null
assert_eq "$(get_output "$out" should_review)" "false" "case3 should_review"
assert_eq "$(get_output "$out" skip_reason)" "already_reviewed" "case3 skip_reason"
assert_contains "$(cat "$sum")" "スキップ (既レビュー済みコミット)" "case3 summary"

# 4. マーカー無しの @claude 応答のみ、および compare 不可 (force-push)
cat > "$tmp/issues-unmarked.json" <<'EOF'
[
  {
    "user": {"login": "claude[bot]"},
    "created_at": "2026-09-17T05:00:00Z",
    "body": "@claude への通常応答 (完了マーカーなし)"
  }
]
EOF

out="$tmp/out4a.txt"
: > "$out"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha1" \
  GITHUB_OUTPUT="$out" \
  PR_JSON_FILE="$tmp/pr-open.json" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-unmarked.json" \
  bash "$state_script"
assert_eq "$(get_output "$out" should_review)" "true" "case4a unmarked comment is not reviewed"
assert_eq "$(get_output "$out" review_mode)" "full" "case4a full review"

out="$tmp/out4b.txt"
: > "$out"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha2" \
  GITHUB_OUTPUT="$out" \
  PR_JSON_FILE="$tmp/pr-open.json" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-sha1.json" \
  COMPARE_UNAVAILABLE=1 \
  bash "$state_script"
assert_eq "$(get_output "$out" should_review)" "true" "case4b force-push fallback"
assert_eq "$(get_output "$out" review_mode)" "incremental" "case4b review_mode"
assert_eq "$(get_output "$out" compare_status)" "unavailable" "case4b compare_status"

# 5. Draft PR -> スキップ
out="$tmp/out5.txt"
sum="$tmp/sum5.md"
: > "$out"
: > "$sum"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha1" \
  GITHUB_OUTPUT="$out" GITHUB_STEP_SUMMARY="$sum" \
  PR_JSON_FILE="$tmp/pr-draft.json" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/empty.json" \
  bash "$state_script" > /dev/null
assert_eq "$(get_output "$out" should_review)" "false" "case5 draft skipped"
assert_eq "$(get_output "$out" skip_reason)" "closed_or_draft" "case5 skip_reason"
assert_contains "$(cat "$sum")" "スキップ (対象外の PR 状態)" "case5 summary"

# 6. verify: 完了マーカー付きサマリーあり + 差分確認ログあり -> 成功
cat > "$tmp/exec-ok.json" <<'EOF'
[
  {"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"gh api -H \"Accept: application/vnd.github.v3.diff\" repos/owner/repo/compare/111...222"}}]}},
  {"type":"result","subtype":"success","result":"Reviewed diff 1111111..2222222"}
]
EOF

cat > "$tmp/issues-sha2.json" <<EOF
[
  {
    "user": {"login": "claude[bot]"},
    "created_at": "2026-09-17T06:00:00Z",
    "body": "## Code review\n\n指摘なし (2222222)。\n\n<!-- claude-code-review:head=${sha2} -->"
  }
]
EOF

cat > "$tmp/reviews-sha2.json" <<EOF
[
  {
    "user": {"login": "claude[bot]"},
    "in_reply_to_id": null,
    "original_commit_id": "${sha2}",
    "created_at": "2026-09-17T05:59:30Z",
    "body": "指摘内容"
  }
]
EOF

sum="$tmp/sum6.md"
: > "$sum"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha2" \
  REVIEW_MODE="incremental" LAST_REVIEWED_SHA="$sha1" COMPARE_STATUS="ahead" \
  EXECUTION_OUTPUT_FILE="$tmp/exec-ok.json" \
  GITHUB_STEP_SUMMARY="$sum" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-sha2.json" \
  REVIEW_COMMENTS_JSON_FILE="$tmp/reviews-sha2.json" \
  bash "$verify_script"
assert_contains "$(cat "$sum")" "レビュー完了" "case6 summary"
assert_contains "$(cat "$sum")" "1111111..2222222" "case6 range"
assert_contains "$(cat "$sum")" "インラインコメント 1 件 / 完了サマリーコメント 1 件" "case6 counts"

# 7. verify: インラインコメントのみ / 無関係な @claude 応答のみ -> 完了マーカー無しで失敗
sum="$tmp/sum7.md"
: > "$sum"
if REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha2" \
  REVIEW_MODE="incremental" LAST_REVIEWED_SHA="$sha1" COMPARE_STATUS="ahead" \
  EXECUTION_OUTPUT_FILE="$tmp/exec-ok.json" \
  GITHUB_STEP_SUMMARY="$sum" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-unmarked.json" \
  REVIEW_COMMENTS_JSON_FILE="$tmp/reviews-sha2.json" \
  bash "$verify_script" > /dev/null 2>&1; then
  fail "case7 expected non-zero exit when completion marker is missing"
fi
assert_contains "$(cat "$sum")" "レビュー未完了" "case7 summary"

# 8. verify: 未レビューコミットに対して投稿ゼロ (スキップ異常) -> 失敗
cat > "$tmp/exec-skip.json" <<'EOF'
[
  {"type":"result","subtype":"success","result":"Claude has already commented on this PR. No agents were run against the diff and no comments were posted."}
]
EOF

sum="$tmp/sum8.md"
: > "$sum"
if REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha2" \
  REVIEW_MODE="incremental" LAST_REVIEWED_SHA="$sha1" COMPARE_STATUS="ahead" \
  EXECUTION_OUTPUT_FILE="$tmp/exec-skip.json" \
  GITHUB_STEP_SUMMARY="$sum" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/issues-sha1.json" \
  REVIEW_COMMENTS_JSON_FILE="$tmp/empty.json" \
  bash "$verify_script" > /dev/null 2>&1; then
  fail "case8 expected non-zero exit when review was skipped"
fi
assert_contains "$(cat "$sum")" "レビュー未完了" "case8 summary"
assert_contains "$(cat "$sum")" "スキップ文言の検出**: \`true\`" "case8 skip detected"

# 9. verify: execution-output 未生成 (ワークフロー変更 PR の OIDC 検証スキップ等) -> 未実行スキップとして明示し成功
sum="$tmp/sum9.md"
: > "$sum"
REPO="owner/repo" PR_NUMBER=10 HEAD_SHA="$sha1" \
  REVIEW_MODE="full" LAST_REVIEWED_SHA="" COMPARE_STATUS="none" \
  EXECUTION_OUTPUT_FILE="$tmp/not-exists.json" \
  GITHUB_STEP_SUMMARY="$sum" \
  ISSUE_COMMENTS_JSON_FILE="$tmp/empty.json" \
  REVIEW_COMMENTS_JSON_FILE="$tmp/empty.json" \
  bash "$verify_script" > /dev/null
assert_contains "$(cat "$sum")" "スキップ (Claude 未実行)" "case9 summary"

echo "OK: claude-review scripts tests passed"
