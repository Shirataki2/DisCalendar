-- 自分宛てのお知らせ (user_notifications、#526) を、登録した端末にもプッシュ通知で送る。
--
-- 予定の通知の push_outbox は「予定と通知時刻」が単位で特定の人宛てに使えないので、配信待ちの表だけを分ける。
-- 暗号化・送信・再試行・端末の停止は api の src/push.rs を共用する。設計は docs/user-notifications.md。
-- 戻すときは api/rollback/20261231093020_drop_user_notification_push.sql を使う。
CREATE TABLE user_notification_deliveries (
    notification_id BIGINT NOT NULL REFERENCES user_notifications (id) ON DELETE CASCADE,
    subscription_id INTEGER NOT NULL REFERENCES push_subscriptions (id) ON DELETE CASCADE,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    done BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (notification_id, subscription_id)
);
CREATE INDEX idx_user_notification_deliveries_pending
    ON user_notification_deliveries (next_attempt_at) WHERE NOT done;
-- 端末の登録を消すときの外部キーの連鎖で全件を走査しない
CREATE INDEX idx_user_notification_deliveries_subscription
    ON user_notification_deliveries (subscription_id);

-- 端末ごとの配信待ちに展開したか。ここまでに書かれた分は展開済みにして、過去分をまとめて送らない
-- (既定値を true で足してから false に変えると、既存の行を書き換えずに済む)
ALTER TABLE user_notifications ADD COLUMN push_expanded BOOLEAN NOT NULL DEFAULT true;
ALTER TABLE user_notifications ALTER COLUMN push_expanded SET DEFAULT false;
-- api が 15 秒ごとに未展開の分だけを探す
CREATE INDEX idx_user_notifications_unexpanded ON user_notifications (id) WHERE NOT push_expanded;

-- 「自分宛てのお知らせ」を端末でも受け取るか。予定の通知範囲 (scope) とは別に選べる。
-- 設定の行は通知範囲を選んだときか端末を登録したときにできるので、既定値を true にして、これから使い始める人はオンにする。
-- いま予定の通知をオフにしている人には、勝手に送り始めない。範囲を保存せずに端末だけを登録した人 (行が無い = オフ) も同じ
ALTER TABLE user_push_settings ADD COLUMN personal BOOLEAN NOT NULL DEFAULT true;
UPDATE user_push_settings SET personal = false WHERE scope = 'off';
INSERT INTO user_push_settings (user_id, personal)
    SELECT DISTINCT user_id, false FROM push_subscriptions
    ON CONFLICT (user_id) DO NOTHING;
