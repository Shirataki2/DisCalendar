-- 締切を過ぎた日程調整の作成者に、お知らせ (`poll_deadline_passed`、#545) を 1 回だけ送るための記録。
-- user_notifications は 90 日・200 件で消えるので、送ったかどうかの判断には使わない。
-- schedule_polls に列を足さないのは、更新のたびに discord_revision が進み、Bot が投票メッセージを編集し直すため。
CREATE TABLE schedule_poll_deadline_notices (
    poll_id INTEGER PRIMARY KEY REFERENCES schedule_polls (id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 適用した時点で締切を過ぎているものは送信済みとして扱い、過去の分をまとめて送らない (締切は JST naive)
INSERT INTO schedule_poll_deadline_notices (poll_id)
SELECT id FROM schedule_polls WHERE deadline <= now() AT TIME ZONE 'Asia/Tokyo';

-- お知らせから開く日程調整。削除されても「締め切られた」というお知らせは残す (event_id と同じ)
ALTER TABLE user_notifications
    ADD COLUMN poll_id INTEGER REFERENCES schedule_polls (id) ON DELETE SET NULL;

-- 日程調整を消すときの外部キーの更新で全件を走査しない
CREATE INDEX idx_user_notifications_poll_id ON user_notifications (poll_id) WHERE poll_id IS NOT NULL;
