-- #526 で追加した、自分宛てのお知らせのプッシュ通知 (配信待ちの表と 2 つの列) を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「自分宛てのお知らせのプッシュ通知が入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api / bot はこの表と列を読み書きしないので残しても動くが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、表・列と記録を戻す。
--
-- 送信待ちのプッシュ通知と「自分宛てのお知らせ」のオン / オフが失われる
-- (🔔 のお知らせ・端末の登録・予定の通知範囲は残る)。もう一度ロールフォワードしたときは、
-- 予定の通知範囲がオフの人だけがオフから始まる。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領)。
-- 現行 api はこの表と列を読み書きするので、api / bot を止めてから落とす:
--
--   1. api / bot を止める: docker compose stop api bot
--   2. 先にダンプを取る:   docker compose exec -T db pg_dump -U discalendar -d discalendar -Fc > 戻す前.dump
--   3. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   4. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

DROP TABLE user_notification_deliveries;
-- 未展開の分を探す索引も一緒に消える
ALTER TABLE user_notifications DROP COLUMN push_expanded;
ALTER TABLE user_push_settings DROP COLUMN personal;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20261231093020;
