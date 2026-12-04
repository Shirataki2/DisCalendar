---
name: local-review
description: DisCalendar で PR を作る前に、手元でコードレビュー → 修正 → レビュー … を収束するまで繰り返す。Claude Code では組み込みの /code-review を使い、codex / claude / gemini / agy (Antigravity) の CLI がある環境では自分以外のエージェントにレビューを委譲する。「PR 前にレビューして」「ローカルでレビューを回して」「収束するまでレビューして」「codex にレビューさせて」のような依頼のほか、issue-driven-dev の手順 3 (PR 作成前) で使う。引数 --rounds N / --reviewer auto|self|claude|codex|gemini|agy / --level low|medium|high / --base <ref>。
---

# ローカルレビュー (DisCalendar)

PR を出す前に、手元で「レビュー → 修正」を繰り返して重大な指摘が出なくなるまで回す。
GitHub 上の Claude / Codex レビューと CI を一往復待つより早く、別モデルの目も入れられる。
レビューの観点は AGENTS.md の Code Review Rules (P0 / P1) で、正本は [`.claude/agents/pr-reviewer.md`](../../agents/pr-reviewer.md)。

## 引数

スキルの引数 (args) で受ける。すべて省略できる。

| 引数 | 既定 | 意味 |
|---|---|---|
| `--rounds N` | 3 | 最大ラウンド数。`1` なら 1 回レビューして直すだけで繰り返さない |
| `--reviewer <名前>` | `auto` | `auto` = 自分以外で使える CLI に委譲 (claude → codex → gemini → agy の順)。無ければ `self`。`self` = 自分でレビューする。名前を指定するとその CLI に委譲する |
| `--level low\|medium\|high` | `medium` | `/code-review` の深さ。`max` / `ultra` はコストが大きいので、ユーザーが明示したときだけ `self` で使う |
| `--base <ref>` | `origin/main` | 比較対象。レビューするのは merge-base から HEAD まで |

## 手順

### 0. 準備

1. `git fetch origin` で base を最新にする
2. `bash .agents/scripts/pre-pr-check.sh` を先に通しておく (CI が見つけるものをレビューで指摘させない)
3. 作業をローカルでコミットする (push はしない)。委譲先はコミット済みの差分 (`<base>...HEAD`) しか見ないのと、ラウンド間で何を直したか `git diff <前ラウンドの HEAD>` で追えるようにするため
4. レビュアーを決める。`--reviewer auto` なら `bash .agents/scripts/local-review.sh --detect` で委譲先を調べる。終了コード 3 なら委譲先が無いので `self` にする
   (クラウドセッションでは他の CLI の認証が無いので常に `self` になる)

### 1. ラウンド k のレビュー

- **委譲** (`claude` / `codex` / `gemini` / `agy`):

  ```bash
  bash .agents/scripts/local-review.sh --reviewer <名前> --level <level> --base <base> --round <k>
  ```

  数分かかるので、Claude Code ではバックグラウンド実行にして待つ (タイムアウトは既定 15 分、`--timeout` で変える)。
  最後の行 `LOCAL_REVIEW_SUMMARY: reviewer=... blocking=<件数|unknown> file=...` で重大な指摘の件数が分かる。
  `unknown` のときは本文 (保存先 `file=`) を読んで自分で数える。終了コード 4 (CLI の失敗・タイムアウト) なら、別の CLI か `self` に切り替えてそのラウンドをやり直す
  - claude は `/code-review <level>` を編集系ツールを禁止して、codex は `codex review --base` で、gemini / agy は plan モードで pr-reviewer.md の本文と差分をプロンプトに埋め込んで動かす (どれも読み取り専用)
- **self (Claude Code)**: Skill ツールで `code-review` を `<level>` を引数にして呼ぶ (例: `args: "medium"`)。
  `--fix` / `--comment` は付けない (直すのは手順 2 で自分で判断して行う)
- **self (Codex / Gemini CLI / Antigravity)**: pr-reviewer.md の「進め方」「観点」「返し方」に沿って自分で差分をレビューする。Codex は組み込みの `/review` を使ってもよい

### 2. 指摘の仕分けと修正

各指摘を「直す」か「見送る」に分け、台帳 `$(git rev-parse --git-dir)/local-review/ledger.md` に追記する
(git-dir は worktree ごとに別なので、並行作業の台帳は混ざらない。リポジトリには入らない)。

```markdown
## ラウンド 2 (reviewer: codex, HEAD: abc1234)
- [直した] [P1] web/src/lib/event-form.ts:29 — タイトル上限が api (32) とずれている
- [見送り] [その他] api/src/routes/events.rs:120 — 命名の提案。理由: 文体の指摘は最小限 (Code Review Rules)
```

- 重大度は委譲先の表記をそのまま使う (P0 / P1、`/code-review` の important、codex の [P0]〜[P3])。**P0 / P1 と important を「重大」** として扱う
- 見送るのは、誤検知 (根拠のファイルと行を確かめて違うと分かったもの)・CI が検出する種類・文体や命名だけの提案・Issue の範囲外 (別 Issue に切る) のとき。理由を必ず書く
- 推測で直さない。指摘の根拠を読んで確かめてから直し、変更した領域の lint / 型 / テストを流す
- 直したらコミットする (メッセージは日本語。PR は squash マージなので細かくてよい)

### 3. 収束判定

各ラウンドの後に次で判定する。

| 状態 | 条件 | 次にやること |
|---|---|---|
| **収束** | このラウンドの重大な指摘のうち、台帳で見送り済みのものと同じ指摘を除いて 0 件 | 終了して報告へ |
| **振動** | 直したはずの同じ指摘 (同じ箇所・同じ趣旨) が 2 ラウンド続けて出る | 止めてユーザーに判断を仰ぐ (直し方か指摘のどちらかが誤っている) |
| **未収束** | 重大な指摘が残ったまま `--rounds` に達した | 止めて残りを報告する。勝手にラウンドを増やさない |
| 続行 | 上のどれでもない | 修正をコミットしてラウンド k+1 へ |

- 重大でない指摘 (P2 / P3、nit) しか残っていなければ収束とみなす (直すかどうかは任意)
- 2 ラウンド目以降の委譲先は、前のラウンドと同じにする (指摘の基準を揃えるため)。途中で CLI が失敗して切り替えた場合は報告に書く

### 4. 報告

最後にユーザーへ次をまとめる。

- 結果: `収束 (k ラウンド)` / `未収束 (重大な指摘 n 件が残っている)` / `振動 (…)`、使ったレビュアーと level
- 直した指摘と見送った指摘 (理由つき) の一覧 (台帳から)
- PR 本文の「動作確認」に貼る 1 行: `- [x] ローカルレビュー: <reviewer> (<level>) で k ラウンド、収束` (未収束なら残りを列挙し、チェックは付けない)

PR 作成後に GitHub 上のレビューで、台帳で見送った指摘がまた付いたら、台帳の理由を使って返信する。
