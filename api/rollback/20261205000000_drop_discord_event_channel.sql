-- #325 で追加した event_discord_links.entity_type / channel_id を落とす (ロールバック用)。
--
-- **これは `migrations/` ではないので自動では実行されない。** 手で流すためのファイル。
--
-- 使うのは「#325 が入った版から、その前の版のイメージへ戻す」ときだけ。
-- 古い api はこの 2 カラムを読まないが、`sqlx::migrate!` は既定
-- (ignore_missing = false) で `_sqlx_migrations` に自分の知らないバージョンがあると起動に
-- 失敗するため、カラムと記録の両方を戻す。
--
-- どのチャンネルで開催していたかの記録はこのファイルを流すと失われる。予定本体と
-- Discord 側のイベントは残る (古い版では外部イベントとして扱われるため、古い版から
-- ボイス / ステージ連携予定を編集すると外部イベントへ上書きされる点に注意)。
--
-- 手順 (compose の環境。docs/operations.md「マイグレーションが入った版から戻す」と同じ要領):
--
--   1. api / bot を止める: docker compose stop api bot
--   2. このファイルを流す: docker compose exec -T db psql -U discalendar -d discalendar -v ON_ERROR_STOP=1 -1 < この.sql
--   3. 前の版のイメージでデプロイし直す (Actions の "Deploy production" に前のタグ)

ALTER TABLE mcp_event_operations
    DROP COLUMN IF EXISTS source_discord_channel_id,
    DROP COLUMN IF EXISTS discord_channel_id;

ALTER TABLE event_discord_links
    DROP CONSTRAINT event_discord_links_channel_consistency,
    DROP CONSTRAINT event_discord_links_entity_type_check,
    DROP COLUMN channel_id,
    DROP COLUMN entity_type;

-- 古い api の migrations/ に無いバージョンを消す (残っていると起動時に VersionMissing で落ちる)。
-- 戻したあと再びロールフォワードすれば、このマイグレーションが改めて適用される
DELETE FROM _sqlx_migrations WHERE version = 20261205000000;
