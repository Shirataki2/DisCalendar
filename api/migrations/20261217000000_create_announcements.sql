-- 利用者向けのお知らせ (#502)。管理コンソール (/admin/announcements) から作成し、web の上部にバナーで出す。
-- 表示期間は絶対時刻なので、予定 (JST の壁時計) と違い TIMESTAMPTZ で持つ (入力・表示は web が JST で行う)。

CREATE TABLE announcements (
    id BIGSERIAL PRIMARY KEY,
    -- info: お知らせ / maintenance: メンテナンス / incident: 障害 (バナーの色が変わる)
    kind TEXT NOT NULL CHECK (kind IN ('info', 'maintenance', 'incident')),
    -- 本文 (日本語)。英語表示のときは body_en があればそちらを出す
    body TEXT NOT NULL,
    body_en TEXT,
    -- 「詳しく見る」のリンク先 (http(s) の URL か、サイト内の / から始まるパス)
    link_url TEXT,
    starts_at TIMESTAMPTZ NOT NULL,
    -- NULL なら終了日時なし (管理コンソールで終了するまで出す)。
    -- 予約中のお知らせを終了すると starts_at = ends_at になる (どの時刻にも表示されない) ので、等号は許す
    ends_at TIMESTAMPTZ CHECK (ends_at IS NULL OR ends_at >= starts_at),
    -- false なら閉じるボタンを出さない (障害の告知など)
    dismissible BOOLEAN NOT NULL DEFAULT true,
    -- 閉じた記録 (ブラウザの localStorage) は id と revision の組で持つ。
    -- 編集時に「閉じた人にも出し直す」を選ぶと 1 増え、閉じた人にももう一度表示される
    revision INTEGER NOT NULL DEFAULT 1,
    -- 作成した管理者の Discord ユーザー ID
    created_by TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
