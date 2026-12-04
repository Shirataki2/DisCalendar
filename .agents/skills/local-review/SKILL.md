---
name: local-review
description: DisCalendar で PR を作る前に、手元でコードレビュー → 修正を収束するまで繰り返す。使える環境では自分以外のエージェント (claude / codex / gemini / agy) の CLI にレビューを委譲する。PR 前のレビュー依頼や issue-driven-dev の PR 作成前に使う。
---

# Local review compatibility entrypoint

このリポジトリでは Claude Code / Codex / Antigravity / Gemini CLI が同じ手順を使えるよう、スキルの正本を
`.claude/skills/local-review/` に置いている。

作業を始める前に [`../../../.claude/skills/local-review/SKILL.md`](../../../.claude/skills/local-review/SKILL.md) を最後まで読み、
現在の実行環境に対応する手順を選ぶ。`/code-review` の Skill を呼ぶ手順は Claude Code 専用なので、ほかの環境では
「self (Codex / Gemini CLI / Antigravity)」の手順か `.agents/scripts/local-review.sh` による委譲を使う。
