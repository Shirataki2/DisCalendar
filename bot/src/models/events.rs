use chrono::NaiveDateTime;
use serde_json::Value;
use sqlx::PgPool;

use super::notifications::Notification;

/// タイトルの最大文字数 (api の `EventInput::validate` / web のフォームと同じ)
pub const NAME_MAX_CHARS: usize = 32;
pub const DESCRIPTION_MAX_CHARS: usize = 1000;
pub const LOCATION_MAX_CHARS: usize = 200;

/// `events` テーブルの行。日時はタイムゾーンなしの JST
// serde_json::Value は Eq を実装しないので PartialEq だけ
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: i32,
    pub guild_id: String,
    pub name: String,
    pub description: Option<String>,
    pub location: Option<String>,
    /// DB に入っている JSONB そのまま (`Notification::decode_all` で読む)
    pub notifications: Value,
    pub notification_mentions: Value,
    /// `#RRGGBB`
    pub color: String,
    /// 終日予定。`start_at` は開始日の 0:00、`end_at` は終了日 (含む) の 0:00 (web と同じ表現)
    pub is_all_day: bool,
    pub start_at: NaiveDateTime,
    pub end_at: NaiveDateTime,
    pub created_at: NaiveDateTime,
    pub created_by: Option<String>,
    pub updated_by: Option<String>,
    pub updated_at: Option<NaiveDateTime>,
    /// Discord スケジュールイベント連携の開催場所種別 (`external` / `voice` / `stage`、#325)
    pub discord_entity_type: Option<String>,
    /// Discord スケジュールイベント連携の開催チャンネル ID (#325)
    pub discord_channel_id: Option<String>,
}

impl Event {
    pub fn notifications(&self) -> Vec<Notification> {
        Notification::decode_all(&self.notifications)
    }

    /// Discord の通知・詳細 Embed 用の場所表示 (#325)。
    /// チャンネル指定があるときは `<#channel_id>` のリンクにする
    pub fn location_field(&self) -> Option<String> {
        let channel = self
            .discord_channel_id
            .as_deref()
            .map(|id| format!("<#{id}>"));
        let location = self.location.as_deref().filter(|s| !s.is_empty());
        match (channel, location) {
            (Some(ch), Some(loc)) => Some(format!("{ch}\n{loc}")),
            (Some(ch), None) => Some(ch),
            (None, Some(loc)) => Some(loc.to_owned()),
            (None, None) => None,
        }
    }

    /// `/list` やまとめ投稿の 1 行表示用の場所 (#325)
    pub fn location_inline(&self) -> Option<String> {
        let channel = self
            .discord_channel_id
            .as_deref()
            .map(|id| format!("<#{id}>"));
        let location = self.location.as_deref().filter(|s| !s.is_empty());
        match (channel, location) {
            (Some(ch), Some(loc)) => Some(format!("{ch} / {loc}")),
            (Some(ch), None) => Some(ch),
            (None, Some(loc)) => Some(loc.to_owned()),
            (None, None) => None,
        }
    }
}

/// 作成する予定
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEvent<'a> {
    pub guild_id: &'a str,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub location: Option<&'a str>,
    pub notifications: &'a [Notification],
    pub color: &'a str,
    pub is_all_day: bool,
    pub start_at: NaiveDateTime,
    pub end_at: NaiveDateTime,
    pub created_at: NaiveDateTime,
    pub created_by: &'a str,
}

pub async fn create(pool: &PgPool, event: &NewEvent<'_>) -> sqlx::Result<Event> {
    let mut tx = pool.begin().await?;
    // 「60分前」と「1時間前」のような同じタイミングの通知は 1 件にまとめて保存する (api と同じ、#256)
    let notifications = Notification::encode_all(&Notification::unique(event.notifications));
    let row =
    sqlx::query_as!(
        Event,
        r#"
        INSERT INTO events (guild_id, name, description, location, notifications, color, is_all_day, start_at, end_at, created_at, created_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
        RETURNING id, guild_id, name, description, location, notifications, notification_mentions, color, is_all_day, start_at, end_at, created_at, created_by, updated_by, updated_at,
                  NULL::text AS "discord_entity_type?", NULL::text AS "discord_channel_id?"
        "#,
        event.guild_id,
        event.name,
        event.description,
        event.location,
        notifications,
        event.color,
        event.is_all_day,
        event.start_at,
        event.end_at,
        event.created_at,
        event.created_by
    )
    .fetch_one(&mut *tx)
    .await?;
    crate::event_history::record(
        &mut tx,
        event.guild_id,
        row.id,
        Some(event.created_by),
        crate::event_history::Source::Bot,
        crate::event_history::Action::Create,
        None,
    )
    .await?;
    crate::webhook_outbox::enqueue(
        &mut tx,
        event.guild_id,
        row.id,
        "event.created",
        event.created_by,
    )
    .await?;
    tx.commit().await?;
    Ok(row)
}

/// ギルドの全予定 (開始日時順)
pub async fn list_all(pool: &PgPool, guild_id: &str) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as!(
        Event,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL AND (e.series_id IS NULL OR (e.start_at < (CURRENT_TIMESTAMP AT TIME ZONE 'Asia/Tokyo') + INTERVAL '730 days' AND e.end_at >= (CURRENT_TIMESTAMP AT TIME ZONE 'Asia/Tokyo') - INTERVAL '366 days')) ORDER BY e.start_at, e.id
        "#,
        guild_id
    )
    .fetch_all(pool)
    .await
}

/// `now` 以前に始まった予定 (旧 Bot の `find_past_events` と同じく `start_at <= now`)
pub async fn list_past(
    pool: &PgPool,
    guild_id: &str,
    now: NaiveDateTime,
) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as!(
        Event,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL AND e.start_at <= $2 AND (e.series_id IS NULL OR e.end_at >= $2::timestamp - INTERVAL '366 days') ORDER BY e.start_at, e.id
        "#,
        guild_id,
        now
    )
    .fetch_all(pool)
    .await
}

/// `now` 以降に始まる予定 (旧 Bot の `find_future_events` と同じく `start_at >= now`)
pub async fn list_future(
    pool: &PgPool,
    guild_id: &str,
    now: NaiveDateTime,
) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as!(
        Event,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL AND e.start_at >= $2 AND (e.series_id IS NULL OR e.start_at < $2::timestamp + INTERVAL '730 days') ORDER BY e.start_at, e.id
        "#,
        guild_id,
        now
    )
    .fetch_all(pool)
    .await
}

/// `since` 以降に届ける通知がありうる予定を、全ギルド横断で取得する (通知タスクが使う)。
///
/// 通知は開始時刻より後には届かないので、`since` 以降に始まる予定だけを見ればよい。ただし終日予定は
/// 「終日予定の通知時刻」(#548) の分だけ 0:00 より後に届くので、1 日前までに始まったものも含める
/// (時刻は 24:00 より前なので、実際に届くかは呼び出し側が発火時刻で判定する)
pub async fn list_notifiable(pool: &PgPool, since: NaiveDateTime) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as!(
        Event,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.deleted_at IS NULL
          AND e.start_at >= $1::timestamp - INTERVAL '1 day'
          AND (e.is_all_day OR e.start_at >= $1)
        ORDER BY e.start_at, e.id
        "#,
        since
    )
    .fetch_all(pool)
    .await
}

/// JST の期間 [start, end) に重なる予定。終日予定の終了日は含む。
pub async fn list_period(
    pool: &PgPool,
    guild_id: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as!(Event, r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL AND e.start_at < $3
          AND (e.end_at > $2 OR (e.end_at = $2 AND (e.is_all_day OR e.start_at = e.end_at)))
        ORDER BY e.start_at, e.id
    "#, guild_id, start, end).fetch_all(pool).await
}

/// 現在以降で最も早い開始時刻の予定を、同時刻の分も全て取得する。
pub async fn list_next(
    pool: &PgPool,
    guild_id: &str,
    now: NaiveDateTime,
) -> sqlx::Result<Vec<Event>> {
    sqlx::query_as!(Event, r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL
          AND (e.series_id IS NULL OR e.start_at < $2::timestamp + INTERVAL '730 days')
          AND e.start_at = (SELECT MIN(start_at) FROM events WHERE guild_id = $1 AND deleted_at IS NULL AND start_at >= $2 AND (series_id IS NULL OR start_at < $2::timestamp + INTERVAL '730 days'))
        ORDER BY e.start_at, e.id
    "#, guild_id, now).fetch_all(pool).await
}

/// ゴミ箱 (#159) の保持期間。api の `models::events::TRASH_RETENTION_DAYS` と揃える
pub const TRASH_RETENTION_DAYS: i32 = 30;

/// ゴミ箱に入ってから [`TRASH_RETENTION_DAYS`] 日を過ぎた予定を完全に消し、消した件数を返す。
/// `now` は JST の現在時刻 (`deleted_at` と同じ基準)
pub async fn purge_expired_trash(pool: &PgPool, now: NaiveDateTime) -> sqlx::Result<u64> {
    let result = sqlx::query!(
        "DELETE FROM events WHERE deleted_at IS NOT NULL AND deleted_at < $1::timestamp - make_interval(days => $2)",
        now,
        TRASH_RETENTION_DAYS
    )
    .execute(pool)
    .await?;
    Ok(result.rows_affected())
}

/// `/search` が返す件数の上限。超えた分は案内してキーワードの絞り込みを促す
pub const SEARCH_LIMIT: i64 = 100;

/// `/search` の範囲。対象の判定は `/list` の過去・未来・全て ([`list_past`] / [`list_future`] / [`list_all`]) と同じ
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchScope {
    Past,
    Future,
    All,
}

/// LIKE の特殊文字 (`\` `%` `_`) をエスケープし、部分一致のパターンにする
pub fn like_pattern(keyword: &str) -> String {
    let mut pattern = String::with_capacity(keyword.len() + 2);
    pattern.push('%');
    for c in keyword.chars() {
        if matches!(c, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

/// タイトル・説明にキーワードを含む予定 (大文字・小文字を区別しない部分一致)。
/// 過去は新しい順、それ以外は開始日時順で、最大 `limit` 件
pub async fn search(
    pool: &PgPool,
    guild_id: &str,
    keyword: &str,
    scope: SearchScope,
    now: NaiveDateTime,
    limit: i64,
) -> sqlx::Result<Vec<Event>> {
    let pattern = like_pattern(keyword);
    match scope {
        SearchScope::Past => {
            sqlx::query_as!(
                Event,
                r#"
                SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
                       l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
                FROM events e
                LEFT JOIN event_discord_links l ON l.event_id = e.id
                WHERE e.guild_id = $1 AND e.deleted_at IS NULL
                  AND (e.name ILIKE $2 ESCAPE '\' OR e.description ILIKE $2 ESCAPE '\')
                  AND e.start_at <= $3 AND (e.series_id IS NULL OR e.end_at >= $3::timestamp - INTERVAL '366 days')
                ORDER BY e.start_at DESC, e.id DESC LIMIT $4
                "#,
                guild_id,
                pattern,
                now,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SearchScope::Future => {
            sqlx::query_as!(
                Event,
                r#"
                SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
                       l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
                FROM events e
                LEFT JOIN event_discord_links l ON l.event_id = e.id
                WHERE e.guild_id = $1 AND e.deleted_at IS NULL
                  AND (e.name ILIKE $2 ESCAPE '\' OR e.description ILIKE $2 ESCAPE '\')
                  AND e.start_at >= $3 AND (e.series_id IS NULL OR e.start_at < $3::timestamp + INTERVAL '730 days')
                ORDER BY e.start_at, e.id LIMIT $4
                "#,
                guild_id,
                pattern,
                now,
                limit
            )
            .fetch_all(pool)
            .await
        }
        SearchScope::All => {
            sqlx::query_as!(
                Event,
                r#"
                SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
                       l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
                FROM events e
                LEFT JOIN event_discord_links l ON l.event_id = e.id
                WHERE e.guild_id = $1 AND e.deleted_at IS NULL
                  AND (e.name ILIKE $2 ESCAPE '\' OR e.description ILIKE $2 ESCAPE '\')
                  AND (e.series_id IS NULL OR (e.start_at < $3::timestamp + INTERVAL '730 days' AND e.end_at >= $3::timestamp - INTERVAL '366 days'))
                ORDER BY e.start_at, e.id LIMIT $4
                "#,
                guild_id,
                pattern,
                now,
                limit
            )
            .fetch_all(pool)
            .await
        }
    }
}

/// ギルド内の予定を 1 件取得する。他のギルドの予定・ゴミ箱の予定は返さない
pub async fn find(pool: &PgPool, guild_id: &str, id: i32) -> sqlx::Result<Option<Event>> {
    sqlx::query_as!(
        Event,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day, e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.entity_type AS "discord_entity_type?", l.channel_id AS "discord_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.id = $2 AND e.deleted_at IS NULL
        "#,
        guild_id,
        id
    )
    .fetch_optional(pool)
    .await
}
