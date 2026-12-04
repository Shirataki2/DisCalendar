#!/usr/bin/env bash
# local-review.sh の委譲先の選び方と、重大な指摘の件数の数え方を確かめる (本物の CLI は呼ばない)
set -euo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
script="$(cd "$script_dir/.." && pwd)/local-review.sh"

assert_eq() {
  expected=$1
  actual=$2
  message=$3
  if [ "$actual" != "$expected" ]; then
    echo "失敗: $message (expected: $expected, actual: $actual)" >&2
    exit 1
  fi
}

test_tmp=$(mktemp -d)
trap 'rm -rf "$test_tmp"' EXIT

# 偽の CLI。FAKE_OUTPUT の内容を標準出力に出し、呼ばれた引数と標準入力を記録する
fake_bin="$test_tmp/bin"
mkdir -p "$fake_bin"
for name in claude codex gemini agy; do
  cat >"$fake_bin/$name" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >"$test_tmp/$name.args"
cat >"$test_tmp/$name.stdin"
echo "進行状況" >&2
printf '%s\n' "\${FAKE_OUTPUT:-}"
exit "\${FAKE_STATUS:-0}"
EOF
  chmod +x "$fake_bin/$name"
done
# git・awk・timeout などはそのまま使えるようにする
base_path="/usr/bin:/bin"

unset CODEX_HOME CODEX_THREAD_ID CODEX_SESSION_ID CODEX_CI CLAUDE_CODE_REMOTE
unset GEMINI_CLI GEMINI_SESSION_ID GEMINI_PROJECT_DIR ANTIGRAVITY_AGENT ANTIGRAVITY_CONVERSATION_ID

# 選んだ CLI 名 (失敗したら exit:<終了コード>) を返す
detect() {
  local out
  if out=$(env "${@:2}" PATH="$1" bash "$script" --detect 2>/dev/null); then
    echo "$out"
  else
    echo "exit:$?"
  fi
}

only() {
  local dir="$test_tmp/only-$1"
  mkdir -p "$dir"
  shift
  for name in "$@"; do ln -sf "$fake_bin/$name" "$dir/$name"; done
  echo "$dir:$base_path"
}

assert_eq "claude" "$(detect "$fake_bin:$base_path" -u CLAUDECODE)" "印が無ければ claude から順に選ぶ"
assert_eq "codex" "$(detect "$fake_bin:$base_path" CLAUDECODE=1)" "Claude Code からは自分 (claude) を除いて codex を選ぶ"
assert_eq "claude" "$(detect "$fake_bin:$base_path" -u CLAUDECODE CODEX_THREAD_ID=t)" "Codex からは claude を選ぶ"
assert_eq "claude" "$(detect "$fake_bin:$base_path" CLAUDECODE=1 CODEX_THREAD_ID=t)" "Claude Code の端末から起動した Codex は codex を自分とみなす"
assert_eq "gemini" "$(detect "$(only g gemini agy)" CLAUDECODE=1)" "claude / codex が無ければ gemini"
assert_eq "exit:3" "$(detect "$(only ga gemini agy)" -u CLAUDECODE GEMINI_CLI=1)" "Gemini からは gemini と agy (同じ系統) を選ばない"
assert_eq "exit:3" "$(detect "$(only c claude)" CLAUDECODE=1)" "自分しか無ければ終了コード 3"
assert_eq "exit:3" "$(detect "$fake_bin:$base_path" -u CLAUDECODE CLAUDE_CODE_REMOTE=true)" "クラウドセッションでは委譲しない"
assert_eq "exit:3" "$(env PATH="$(only none)" bash "$script" --reviewer codex --detect >/dev/null 2>&1 && echo ok || echo "exit:$?")" "指定した CLI が無ければ終了コード 3"

# 件数の数え方は、base から 1 コミット進めた一時リポジトリで確かめる
repo="$test_tmp/repo"
git init -q -b main "$repo"
cd "$repo"
git config user.email test@example.com
git config user.name test
mkdir -p .claude/agents
printf -- '---\nname: pr-reviewer\n---\nレビューの観点\n' >.claude/agents/pr-reviewer.md
git add -A && git commit -qm base
git switch -q -c feature
echo change >file.txt
git add -A && git commit -qm change

summary() {
  local reviewer=$1 output=$2 status=${3:-0}
  env PATH="$fake_bin:$base_path" FAKE_OUTPUT="$output" FAKE_STATUS="$status" \
    bash "$script" --reviewer "$reviewer" --base main --round 1 2>/dev/null |
    grep '^LOCAL_REVIEW_SUMMARY:' | grep -Eo 'blocking=[^ ]+' || true
}

assert_eq "blocking=2" "$(summary gemini $'[P0] a\n[P1] b\nLOCAL_REVIEW_RESULT: blocking=2 total=3')" "LOCAL_REVIEW_RESULT 行の件数を使う"
assert_eq "blocking=0" "$(summary agy $'指摘なし\nLOCAL_REVIEW_RESULT: blocking=0 total=0')" "指摘なしは 0"
assert_eq "blocking=1" "$(summary codex $'- [P1] 上限がずれている\n- [P2] 細かい点')" "codex は [P0] / [P1] の行を数える"
assert_eq "blocking=0" "$(summary codex 'I did not find any issues in this change.')" "codex の指摘なし"
assert_eq "blocking=unknown" "$(summary claude '問題が 1 件あります')" "形式が読めなければ unknown"
assert_eq "blocking=1" "$(summary claude $'a.ts:3 — important — 1 ページ目が飛ばされる\na.ts:9 — nit — 名前')" "claude の /code-review は important を数える"
assert_eq "blocking=0" "$(summary claude 'No issues found. Checked for bugs.')" "claude の指摘なし"
assert_eq "blocking=unknown" "$(summary gemini '' 0)" "出力が空なら失敗扱い"
assert_eq "blocking=unknown" "$(summary gemini 'x' 1)" "CLI の失敗は unknown"

grep -q -- '--approval-mode plan' "$test_tmp/gemini.args" || {
  echo "失敗: gemini を plan モードで呼んでいない" >&2
  exit 1
}
grep -q 'レビューの観点' "$test_tmp/gemini.stdin" || {
  echo "失敗: gemini に標準入力で pr-reviewer.md の本文を渡していない" >&2
  exit 1
}
grep -q -- '--disallowedTools Edit Write' "$test_tmp/claude.args" || {
  echo "失敗: claude で編集系ツールを禁止していない" >&2
  exit 1
}
[ -f "$(git rev-parse --absolute-git-dir)/local-review/round-1-codex.md" ] || {
  echo "失敗: レビュー結果を git-dir に残していない" >&2
  exit 1
}

# 1 引数の上限 (Linux は 128 KiB) を超える差分でも起動できる。日本語を含めてバイト数で切ることも確かめる
for _ in $(seq 1 6000); do echo "日本語を含む長い差分の行です"; done >big.txt
git add -A && git commit -qm big
assert_eq "blocking=0" "$(summary gemini $'LOCAL_REVIEW_RESULT: blocking=0 total=0')" "大きな差分でも gemini を起動できる"
gemini_bytes=$(wc -c <"$test_tmp/gemini.stdin")
if [ "$gemini_bytes" -le 131072 ] || [ "$gemini_bytes" -ge 310000 ]; then
  echo "失敗: gemini に渡した差分のバイト数が想定外 ($gemini_bytes)" >&2
  exit 1
fi
assert_eq "blocking=0" "$(summary agy $'LOCAL_REVIEW_RESULT: blocking=0 total=0')" "大きな差分でも agy を起動できる"
prompt_file="$(git rev-parse --absolute-git-dir)/local-review/round-1-agy.prompt.md"
if ! grep -q 'レビューの観点' "$prompt_file" || ! grep -q "$prompt_file" "$test_tmp/agy.args"; then
  echo "失敗: agy にプロンプトのファイルを渡していない" >&2
  exit 1
fi

echo "local-review: OK"
