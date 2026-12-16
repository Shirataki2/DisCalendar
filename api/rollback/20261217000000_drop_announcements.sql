-- #502 で追加した announcements (利用者向けのお知らせ) を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「#502 が入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api はこのテーブルを読み書きしないので残しても動くが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、テーブルと記録の両方を戻す。
--
-- 作成済みのお知らせはこのファイルを流すと消える (作成・編集の内容は admin_audit_logs に残る)。
-- 再びロールフォワードしても戻らないので、必要なら先にダンプを取る (docs/operations.md「DB のバックアップと復元」)。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領):
--
--   1. api を止める:       docker compose stop api
--   2. 先にダンプを取る:   docker compose exec -T db pg_dump -U discalendar -d discalendar -Fc > 戻す前.dump
--   3. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   4. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

DROP TABLE announcements;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20261217000000;
