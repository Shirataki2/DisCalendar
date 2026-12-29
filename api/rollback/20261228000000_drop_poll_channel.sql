-- #478 で追加した guild_config.poll_channel_id を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「#478 が入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api / bot はこのカラムを読み書きしないので残しても動くが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、カラムと記録の両方を戻す。
--
-- 日程調整の投稿先の設定はこのファイルを流すと失われ、予定の通知先に投稿するようになる
-- (投稿済みの投票メッセージは schedule_poll_posts に送信先を持つので、元のチャンネルで更新され続ける)。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領)。
-- 現行 api / bot はこのカラムを読むので、両方を止めてからカラムを落とす:
--
--   1. api / bot を止める: docker compose stop api bot
--   2. 先にダンプを取る:   docker compose exec -T db pg_dump -U discalendar -d discalendar -Fc > 戻す前.dump
--   3. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   4. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

ALTER TABLE guild_config
    DROP COLUMN poll_channel_id;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20261228000000;
