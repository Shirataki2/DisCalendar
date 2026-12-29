-- 日程調整の投稿先を、予定の通知先とは別のチャンネルにできるようにする (#478)。
--
-- NULL なら予定の通知先 (event_settings。/init と共有) に投稿する = これまでの挙動。
-- web のサーバー設定が書き、api (作成・確定の案内) と bot (投票メッセージ) が読む。
-- 戻すときは api/rollback/20261228000000_drop_poll_channel.sql を使う。
ALTER TABLE guild_config
    ADD COLUMN poll_channel_id TEXT;
