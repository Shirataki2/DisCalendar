-- 自分宛てのお知らせ (Web の 🔔、#526)。本人に関わる出来事 (回答した日程調整の日時が決まったなど) を 1 人 1 行で持つ。
--
-- api / bot の shared/user_notifications.rs が元の操作と同じトランザクションで書き、本人だけが web から読む。
-- 古い行 (90 日、または 1 人 200 件を超えた分) は bot の定期タスクが消す。設計は docs/user-notifications.md。
-- 戻すときは api/rollback/20261231090000_drop_user_notifications.sql を使う。
CREATE TABLE user_notifications (
    id BIGSERIAL PRIMARY KEY,
    -- Better Auth の user.id ではなく Discord ユーザー ID。Web に一度もログインしていない人にも書ける
    discord_user_id TEXT NOT NULL,
    guild_id TEXT NOT NULL,
    -- 'poll_confirmed' など。種類は増えていくので CHECK は付けない (web は知らない種類も落ちずに表示する)
    kind TEXT NOT NULL,
    -- 予定が完全に削除されても、お知らせは残す
    event_id INTEGER REFERENCES events (id) ON DELETE SET NULL,
    -- 発生時点の予定名・日時など。表示文は web が kind と params から組み立てる (日英対応)
    params JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at TIMESTAMPTZ
);

-- 本人の一覧を新しい順に読む
CREATE INDEX idx_user_notifications_user ON user_notifications (discord_user_id, id DESC);
-- 未読数
CREATE INDEX idx_user_notifications_unread ON user_notifications (discord_user_id) WHERE read_at IS NULL;
-- 予定を消すときの外部キーの更新 (ON DELETE SET NULL) で全件を走査しない
CREATE INDEX idx_user_notifications_event ON user_notifications (event_id) WHERE event_id IS NOT NULL;
