-- Discord スケジュールイベント連携の開催場所 (外部 / ボイスチャンネル / ステージ) を保持する (#325)。
--
-- どの種類のイベントか (entity_type) と、ボイス / ステージのときのチャンネル ID (channel_id) を
-- event_discord_links に持つ。連携を外したとき (行の削除) に整合して消え、events テーブルの
-- 不要な NULL カラム増加も避けられる。
--
-- 既存の連携行はすべて外部イベント (#94) なので、DEFAULT 'external' / channel_id = NULL で互換を保つ。
-- 戻すときは api/rollback/20261205000000_drop_discord_event_channel.sql を使う。
ALTER TABLE event_discord_links
    ADD COLUMN entity_type TEXT NOT NULL DEFAULT 'external',
    ADD COLUMN channel_id TEXT,
    ADD CONSTRAINT event_discord_links_entity_type_check
        CHECK (entity_type IN ('external', 'voice', 'stage')),
    ADD CONSTRAINT event_discord_links_channel_consistency
        CHECK (
            (entity_type = 'external' AND channel_id IS NULL)
            OR (entity_type IN ('voice', 'stage') AND channel_id IS NOT NULL)
        );
