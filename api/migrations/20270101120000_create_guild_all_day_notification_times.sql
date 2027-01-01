-- 終日予定の通知時刻 (#548)。web のサーバー設定が書き、bot (通知) と api (端末への配信の確認・
-- 管理コンソールの集計) が読む。行が無いサーバーは 0:00 = これまでの挙動。
--
-- 今の値だけでなく、変更の履歴を持つ。通知ごとに「0:00 を基準にした時刻」が来た時点の設定を使うと
-- 決めておけば、設定を変えた日にも同じ通知が二重に届いたり抜けたりしないが、それには
-- 「その時点の設定」が後から分かる必要があるため (規則は shared/all_day_notifications.rs)。
-- 参照しなくなった古い行は、設定を変えるときに消す。
--
-- changed_at は events の日時と同じくタイムゾーンなしの JST。
-- 戻すときは api/rollback/20270101120000_drop_guild_all_day_notification_times.sql を使う。
CREATE TABLE guild_all_day_notification_times (
    guild_id TEXT NOT NULL,
    changed_at TIMESTAMP NOT NULL,
    notification_time TIME NOT NULL
        CHECK (notification_time < '24:00'::TIME AND EXTRACT(SECOND FROM notification_time) = 0),
    PRIMARY KEY (guild_id, changed_at)
);
