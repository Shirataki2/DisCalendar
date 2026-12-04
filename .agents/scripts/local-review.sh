#!/usr/bin/env bash
# PR を作る前のローカルレビューを、別のエージェントの CLI に委譲して 1 ラウンド分流す (local-review スキルから呼ぶ)。
#
#   bash .agents/scripts/local-review.sh                          # auto: 自分以外で使える CLI を選んでレビュー
#   bash .agents/scripts/local-review.sh --reviewer codex --round 2
#   bash .agents/scripts/local-review.sh --detect                 # auto で選ばれる CLI を表示するだけ
#
# 引数:
#   --reviewer auto|claude|codex|gemini|agy   既定 auto (claude → codex → gemini → agy のうち、自分以外で見つかったもの)
#   --level low|medium|high                   claude の /code-review に渡す深さ (既定 medium)
#   --base <ref>                              比較対象 (既定 origin/main)。レビューするのは merge-base から HEAD まで
#   --round <k>                               出力ファイル名に使うラウンド番号 (既定 1)
#   --timeout <秒>                            既定 900
# レビューは読み取り専用で行わせる (codex review / claude は編集系ツールの禁止 / gemini・agy は plan モード)。
# 出力は標準出力と $(git rev-parse --git-dir)/local-review/round-<k>-<reviewer>.md (進行ログは .log) に残し、最後に 1 行
#   LOCAL_REVIEW_SUMMARY: reviewer=<名前> blocking=<P0/P1 の件数 | unknown> file=<保存先> log=<ログ>
# を出す。終了コード: 0 = レビュー完了、2 = 引数の誤り、3 = 委譲できる CLI が無い (自分でレビューする)、4 = CLI の失敗・タイムアウト
set -uo pipefail

script_dir=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=lib/agent-context.sh
source "$script_dir/lib/agent-context.sh"

reviewer=auto
level=medium
base=origin/main
round=1
timeout_sec=900
detect_only=false
while [ $# -gt 0 ]; do
  case "$1" in
    --reviewer) reviewer=${2:-}; shift ;;
    --level) level=${2:-}; shift ;;
    --base) base=${2:-}; shift ;;
    --round) round=${2:-}; shift ;;
    --timeout) timeout_sec=${2:-}; shift ;;
    --detect) detect_only=true ;;
    -h | --help)
      sed -n '2,19p' "$0"
      exit 0
      ;;
    *)
      echo "不明な引数: $1" >&2
      exit 2
      ;;
  esac
  shift
done

case "$reviewer" in auto | claude | codex | gemini | agy) ;; *)
  echo "--reviewer は auto / claude / codex / gemini / agy のどれか: $reviewer" >&2
  exit 2
  ;;
esac
case "$level" in low | medium | high) ;; *)
  echo "--level は low / medium / high のどれか (max / ultra はスキルからは使わない): $level" >&2
  exit 2
  ;;
esac
case "$round" in '' | *[!0-9]*)
  echo "--round は数字: $round" >&2
  exit 2
  ;;
esac

# 自分と同じ系統の CLI は auto では選ばない (Antigravity と Gemini CLI は同じ系統として扱う)
is_self() {
  local self
  self=$(current_agent)
  case "$1" in
    agy) [ "$self" = "gemini" ] ;;
    *) [ "$self" = "$1" ] ;;
  esac
}

pick_reviewer() {
  # クラウドセッションには他の CLI の認証が無い前提なので委譲しない
  if [ "${CLAUDE_CODE_REMOTE:-}" = "true" ] || [ -n "${CODEX_CI:-}" ]; then
    return 1
  fi
  local name
  for name in claude codex gemini agy; do
    if command -v "$name" >/dev/null 2>&1 && ! is_self "$name"; then
      echo "$name"
      return 0
    fi
  done
  return 1
}

if [ "$reviewer" = auto ]; then
  if ! reviewer=$(pick_reviewer); then
    echo "委譲できるレビュー用の CLI がありません (自分以外の claude / codex / gemini / agy が見つからないか、クラウドセッション)。自分でレビューしてください。" >&2
    exit 3
  fi
elif ! command -v "$reviewer" >/dev/null 2>&1; then
  echo "$reviewer コマンドが見つかりません。" >&2
  exit 3
fi

if $detect_only; then
  echo "$reviewer"
  exit 0
fi

root=$(git rev-parse --show-toplevel) || exit 2
cd "$root" || exit 2
if ! merge_base=$(git merge-base "$base" HEAD 2>/dev/null); then
  echo "base ($base) との merge-base が取れません。git fetch origin を実行してください。" >&2
  exit 2
fi
if [ -z "$(git diff --name-only "$merge_base" HEAD)" ]; then
  echo "base ($base) からのコミット済みの変更がありません。レビュー対象をコミットしてから実行してください。" >&2
  exit 2
fi
if [ -n "$(git status --porcelain)" ]; then
  echo "注意: 未コミットの変更はレビュー対象に入りません (merge-base から HEAD までを見ます)。" >&2
fi

out_dir="$(git rev-parse --absolute-git-dir)/local-review"
mkdir -p "$out_dir"
out_file="$out_dir/round-$round-$reviewer.md"

# レビュー観点の正本は pr-reviewer.md (frontmatter を除いた本文)。
# gemini / agy は plan モードだとシェルを実行できない (git diff すら拒否される) ので、差分をプロンプトに埋め込む。
# プロンプトはコマンドライン引数で渡さない (Linux は 1 引数 128 KiB まで。超えると起動時に Argument list too long)
max_diff_bytes=300000
review_prompt() {
  awk 'NR == 1 && /^---$/ { fm = 1; next } fm && /^---$/ { fm = 0; next } !fm' "$root/.claude/agents/pr-reviewer.md"
  cat <<EOF

## 今回の対象

- 比較対象は \`$base\` (merge-base: $merge_base) から HEAD まで。差分は下に貼ってある。周辺のコードはファイルを読んで確かめる
- レビューするリポジトリは \`$root\`。ファイルはこのディレクトリの下だけを読む (ほかの checkout や git の管理ディレクトリは読まない。読めないと失敗する)
- シェルコマンド (git や pre-pr-check.sh を含む) は実行しない。「進め方」の 1・2 は下の差分で代える
- 読み取りだけで行う。ファイルの編集・コミット・push はしない。\`.env\` 系のファイルは開かない
- 返し方の形式の最後に、必ず次の 1 行を出す (P0 と P1 の件数の合計を blocking、全指摘の件数を total に入れる)。
  差分を読めなかったなど、レビューできなかったときは blocking=unknown にする:
  LOCAL_REVIEW_RESULT: blocking=<数> total=<数>

## 変更されたファイル

\`\`\`
$(git diff --stat "$merge_base" HEAD)
\`\`\`

## 差分

\`\`\`diff
EOF
  # ${#var} は文字数なので使わず、バイト数で数えて切る
  local diff_bytes
  diff_bytes=$(git diff "$merge_base" HEAD | wc -c)
  git diff "$merge_base" HEAD | head -c "$max_diff_bytes"
  if [ "$diff_bytes" -gt "$max_diff_bytes" ]; then
    echo
    echo "... (長いので途中で切った。残りはファイルを直接読んで確かめる)"
  fi
  echo '```'
}

run_with_timeout() {
  if command -v timeout >/dev/null 2>&1; then
    timeout "$timeout_sec" "$@"
  else
    "$@"
  fi
}

# レビュー本文 (標準出力) と、進行状況やツール実行のログ (標準エラー) を分けて残す
log_file="$out_dir/round-$round-$reviewer.log"
echo "ローカルレビュー (ラウンド $round): $reviewer で $base..HEAD を見ています。数分かかります。" >&2
case "$reviewer" in
  codex)
    # codex review は読み取り専用で動き、AGENTS.md の Code Review Rules を読む。--base とカスタム指示は同時に渡せないので base だけ渡す
    run_with_timeout codex review --base "$base" </dev/null >"$out_file" 2>"$log_file"
    ;;
  claude)
    # 入れ子の Claude Code として扱われないよう CLAUDECODE などを外す。plan モードは計画ファイルを書きに行くので使わず、
    # 編集系のツールを禁止して、差分を読む git だけを許可する (-p では許可していないツールは自動で拒否される)
    run_with_timeout env -u CLAUDECODE -u CLAUDE_CODE_REPORT_FINDINGS claude -p "/code-review $level" \
      --append-system-prompt "これは PR 前のローカルレビュー。ファイルは編集せず、指摘を返すだけにする。比較対象は $base (merge-base: $merge_base) から HEAD まで。応答の最後に必ず 1 行 'LOCAL_REVIEW_RESULT: blocking=<重大な指摘 (P0 / P1 / important) の件数> total=<全指摘の件数>' を出す。" \
      --allowedTools "Read" "Grep" "Glob" "Agent" "Bash(git diff:*)" "Bash(git log:*)" "Bash(git show:*)" "Bash(git merge-base:*)" "Bash(git status:*)" "Bash(git rev-parse:*)" \
      --disallowedTools "Edit" "Write" "NotebookEdit" \
      </dev/null >"$out_file" 2>"$log_file"
    ;;
  gemini)
    # ヘッドレスでは未信頼のフォルダだと plan モードが外されて止まるので、この実行に限って信頼する
    # プロンプトは標準入力で渡す (gemini -p は標準入力の内容の後ろに -p の文字列を足して読む)
    review_prompt | run_with_timeout gemini --skip-trust --approval-mode plan \
      -p "上の指示と差分に従ってレビューし、指定の形式で返してください。" >"$out_file" 2>"$log_file"
    ;;
  agy)
    # ヘッドレスではコマンドの実行が拒否され、そうなると何も出力しないので、差分を渡してコマンドを使わせない。
    # snap 版は作業ディレクトリを引き継がないので、周辺のファイルを読めるよう --add-dir でリポジトリを渡す。
    # agy -p は標準入力を読まないので、プロンプトはファイルに書き、そのパスだけを引数で渡す。
    # ヘッドレスではファイルの読み取りも確認できずに拒否されるので、プロンプトのファイルとリポジトリの読み取りだけを許可する
    prompt_file="$out_dir/round-$round-$reviewer.prompt.md"
    review_prompt >"$prompt_file"
    run_with_timeout agy --mode plan --add-dir "$root" --add-dir "$out_dir" \
      --settings "{\"permissions\":{\"allow\":[\"read_file($prompt_file)\",\"read_file($root/**)\"]}}" \
      -p "ファイル $prompt_file を読み、その指示と差分に従ってレビューし、指定の形式で返してください。" \
      </dev/null >"$out_file" 2>"$log_file"
    ;;
esac
status=$?
cat "$out_file"

if [ "$status" -eq 0 ] && ! grep -q '[^[:space:]]' "$out_file"; then
  echo "$reviewer がレビュー結果を出しませんでした。" >&2
  status=1
fi
if [ "$status" -ne 0 ]; then
  if [ "$status" -eq 124 ]; then
    echo "$reviewer のレビューが ${timeout_sec} 秒で終わりませんでした。" >&2
  else
    echo "$reviewer のレビューが失敗しました (終了コード $status)。ログの末尾:" >&2
    tail -n 20 "$log_file" >&2
  fi
  echo "LOCAL_REVIEW_SUMMARY: reviewer=$reviewer blocking=unknown file=$out_file log=$log_file"
  exit 4
fi

# 重大な指摘 (P0 / P1) の件数。形式が読めなければ unknown にして、スキル側で本文から判断する
count_blocking() {
  local result
  result=$(grep -Eo 'LOCAL_REVIEW_RESULT: *blocking=[0-9]+' "$out_file" | tail -n 1 | grep -Eo '[0-9]+$')
  if [ -n "$result" ]; then
    echo "$result"
  elif [ "$reviewer" = codex ] && grep -Eq '\[P[0-3]\]' "$out_file"; then
    grep -Ec '\[P[01]\]' "$out_file"
  elif [ "$reviewer" = codex ] && grep -Eqi 'no (issues|findings)|did not find|didn.t find|looks good' "$out_file"; then
    echo 0
  elif [ "$reviewer" = claude ] && grep -Eqi '(—|-|\(|\[) *(important|nit|pre_existing)( *—|\)|\])' "$out_file"; then
    # /code-review は件数の行を出さないことがあり、「<ファイル>:<行> — important — ...」の形で重大度を書く。重大なのは important だけ
    grep -Eci '(—|-|\(|\[) *important( *—|\)|\])' "$out_file"
  elif [ "$reviewer" = claude ] && grep -Eqi 'no issues found|指摘なし|問題は見つかりませんでした' "$out_file"; then
    echo 0
  else
    echo unknown
  fi
}

echo "LOCAL_REVIEW_SUMMARY: reviewer=$reviewer blocking=$(count_blocking) file=$out_file log=$log_file"
