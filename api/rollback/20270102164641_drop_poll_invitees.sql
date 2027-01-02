-- #545 で追加した schedule_poll_invitees / schedule_poll_reminders を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「日程調整の呼びかけが入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api / bot はこの表を読み書きしないので残しても動くが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、表と記録を戻す。
--
-- 回答してほしい人の指定と、最後に呼びかけた時刻は失われる。日程調整と回答は残る。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領)。
-- 現行 api / bot はこの表を読み書きするので、両方を止めてから落とす:
--
--   1. api / bot を止める: docker compose stop api bot
--   2. 先にダンプを取る:   docker compose exec -T db pg_dump -U discalendar -d discalendar -Fc > 戻す前.dump
--   3. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   4. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

DROP TABLE schedule_poll_reminders, schedule_poll_invitees;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20270102164641;
