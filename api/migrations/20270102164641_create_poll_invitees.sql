-- 日程調整で回答してほしい人の指定と、未回答の人への呼びかけの記録 (#545)。
-- schedule_polls の列にしないのは、UPDATE のたびに discord_revision が進んで投票メッセージが編集されるため

-- 回答してほしい人。回答できる人は限定しない (指定の無い人も従来どおり回答できる)
CREATE TABLE schedule_poll_invitees (
    poll_id INTEGER NOT NULL REFERENCES schedule_polls(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL,
    PRIMARY KEY (poll_id, user_id)
);

-- 最後に呼びかけた時刻。間隔の制限に使う
CREATE TABLE schedule_poll_reminders (
    poll_id INTEGER PRIMARY KEY REFERENCES schedule_polls(id) ON DELETE CASCADE,
    reminded_at TIMESTAMPTZ NOT NULL
);
