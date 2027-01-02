-- #545 で追加した schedule_poll_deadline_notices と user_notifications.poll_id を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「#545 の締切のお知らせが入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api / bot はこの表と列を読み書きしないので残しても動くが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、表・列と記録を戻す。
--
-- 締切を過ぎたというお知らせ (`poll_deadline_passed`) は、古い web では「この予定は削除されています」と
-- 表示されるので消す。日程調整と、ほかのお知らせは残る。
-- 送信済みの記録も失われるが、もう一度新しい版にしたときは、その時点で締切を過ぎている分には送らない。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領)。
-- 現行 api / bot はこの表と列を読み書きするので、両方を止めてから落とす:
--
--   1. api / bot を止める: docker compose stop api bot
--   2. 先にダンプを取る:   docker compose exec -T db pg_dump -U discalendar -d discalendar -Fc > 戻す前.dump
--   3. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   4. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

DELETE FROM user_notifications WHERE kind = 'poll_deadline_passed';
ALTER TABLE user_notifications DROP COLUMN poll_id;
DROP TABLE schedule_poll_deadline_notices;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20270102162925;
