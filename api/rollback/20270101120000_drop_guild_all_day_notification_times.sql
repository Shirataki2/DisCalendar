-- #548 で追加した guild_all_day_notification_times を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「#548 が入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api / bot はこの表を読み書きしないので残しても動くが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、表と記録の両方を戻す。
--
-- 終日予定の通知時刻の設定はこのファイルを流すと失われ、どのサーバーでも 0:00 を基準に届くようになる。
-- 戻した当日は、0:00 より後の時刻を待っていた通知 (9:00 に設定したサーバーの当日の通知など) が届かない。
-- 古い版は 0:00 の分を送る時刻をすでに過ぎているため。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領)。
-- 現行 api / bot はこの表を読むので、両方を止めてから表を落とす:
--
--   1. api / bot を止める: docker compose stop api bot
--   2. 先にダンプを取る:   docker compose exec -T db pg_dump -U discalendar -d discalendar -Fc > 戻す前.dump
--   3. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   4. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

DROP TABLE guild_all_day_notification_times;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20270101120000;
