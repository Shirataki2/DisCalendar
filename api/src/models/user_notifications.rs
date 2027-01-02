//! 自分宛てのお知らせ (`user_notifications` テーブル、#526) の本人による読み取りと既読。
//! 書き込みと掃除は api / bot 共通の [`crate::user_notifications`] にある。設計は docs/user-notifications.md。
//!
//! どの関数も宛先 (`discord_user_id`、セッション本人) で必ず絞る。予定名を含むので、
//! 一覧・未読数・一括既読には、いま所属しているサーバー (`guild_ids`、呼び出し元が確認したもの) も渡す。

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use utoipa::ToSchema;

/// 一覧で 1 回に返す件数
pub const PAGE_SIZE: i64 = 30;

/// 自分宛てのお知らせ 1 件
#[derive(Debug, Serialize, ToSchema)]
pub struct UserNotification {
    pub id: i64,
    /// 種類。`poll_confirmed` (回答した日程調整の日時が決まった) か
    /// `poll_deadline_passed` (作成した日程調整が締切を過ぎた)
    #[schema(example = "poll_confirmed")]
    pub kind: String,
    #[schema(example = "782502586817314816")]
    pub guild_id: String,
    /// サーバー名。Bot が抜けた直後などで分からないときは null
    pub guild_name: Option<String>,
    /// 発生時点の内容 (種類ごとに形が違う)。`poll_confirmed` は
    /// `{ poll_title, event_name, start_at, end_at, is_all_day }`、`poll_deadline_passed` は `{ poll_title }`
    #[schema(value_type = Object)]
    pub params: Value,
    /// 対象の予定。開けないとき (ゴミ箱にある・完全に削除された) と、予定のお知らせでないときは null
    pub event: Option<NotificationEvent>,
    /// 対象の日程調整 (`poll_deadline_passed` だけ)。削除されていれば null
    pub poll: Option<NotificationPoll>,
    pub created_at: DateTime<Utc>,
    /// 既読にした日時。未読なら null
    pub read_at: Option<DateTime<Utc>>,
}

/// お知らせから開ける予定
#[derive(Debug, Serialize, ToSchema)]
pub struct NotificationEvent {
    pub id: i32,
    /// **現在の**開始日時 (JST)。お知らせの後に動いていれば `params` の日時とは違う
    pub start_at: NaiveDateTime,
}

/// お知らせから開ける日程調整
#[derive(Debug, Serialize, ToSchema)]
pub struct NotificationPoll {
    pub id: i32,
    /// **現在**、日時が確定しているか
    pub confirmed: bool,
}

/// 一覧の 1 ページ
#[derive(Debug, Serialize, ToSchema)]
pub struct UserNotificationPage {
    /// 新しい順
    pub notifications: Vec<UserNotification>,
    /// 続きがあるか。あれば最後の `id` を `before` に渡すと次のページが返る
    pub has_more: bool,
}

/// お知らせが届いているサーバー (`before` があれば、それより古いものだけを見る)
pub async fn guilds(
    pool: &PgPool,
    discord_user_id: &str,
    before: Option<i64>,
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        "SELECT DISTINCT guild_id FROM user_notifications
         WHERE discord_user_id = $1 AND ($2::bigint IS NULL OR id < $2)",
        discord_user_id,
        before
    )
    .fetch_all(pool)
    .await
}

/// `guild_ids` のお知らせを新しい順に 1 ページ ([`PAGE_SIZE`] 件) 返す
pub async fn list(
    pool: &PgPool,
    discord_user_id: &str,
    guild_ids: &[String],
    before: Option<i64>,
) -> sqlx::Result<UserNotificationPage> {
    // 続きがあるかを知るために 1 件多く読む
    let mut rows = sqlx::query!(
        r#"
        SELECT n.id, n.kind, n.guild_id, g.name AS "guild_name?", n.params,
               e.id AS "event_id?", e.start_at AS "event_start_at?",
               p.id AS "poll_id?", p.status AS "poll_status?", n.created_at, n.read_at
        FROM user_notifications n
        LEFT JOIN guilds g ON g.guild_id = n.guild_id
        LEFT JOIN events e
          ON e.id = n.event_id AND e.guild_id = n.guild_id AND e.deleted_at IS NULL
        LEFT JOIN schedule_polls p ON p.id = n.poll_id AND p.guild_id = n.guild_id
        WHERE n.discord_user_id = $1 AND n.guild_id = ANY($2) AND ($3::bigint IS NULL OR n.id < $3)
        ORDER BY n.id DESC
        LIMIT $4
        "#,
        discord_user_id,
        guild_ids,
        before,
        PAGE_SIZE + 1
    )
    .fetch_all(pool)
    .await?;
    let has_more = rows.len() as i64 > PAGE_SIZE;
    rows.truncate(PAGE_SIZE as usize);
    Ok(UserNotificationPage {
        notifications: rows
            .into_iter()
            .map(|row| UserNotification {
                id: row.id,
                kind: row.kind,
                guild_id: row.guild_id,
                guild_name: row.guild_name,
                params: row.params,
                event: row
                    .event_id
                    .zip(row.event_start_at)
                    .map(|(id, start_at)| NotificationEvent { id, start_at }),
                poll: row
                    .poll_id
                    .zip(row.poll_status)
                    .map(|(id, status)| NotificationPoll {
                        id,
                        confirmed: status == "confirmed",
                    }),
                created_at: row.created_at,
                read_at: row.read_at,
            })
            .collect(),
        has_more,
    })
}

/// サーバーごとの未読数 (未読のあるサーバーだけ)。`up_to` があれば、その ID 以前だけを数える
pub async fn unread_by_guild(
    pool: &PgPool,
    discord_user_id: &str,
    up_to: Option<i64>,
) -> sqlx::Result<Vec<(String, i64)>> {
    let rows = sqlx::query!(
        r#"
        SELECT guild_id, count(*) AS "count!" FROM user_notifications
        WHERE discord_user_id = $1 AND read_at IS NULL AND ($2::bigint IS NULL OR id <= $2)
        GROUP BY guild_id
        "#,
        discord_user_id,
        up_to
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.guild_id, row.count))
        .collect())
}

/// 指定したお知らせを既読にする。本人宛てでない ID は黙って無視する
pub async fn mark_read(pool: &PgPool, discord_user_id: &str, ids: &[i64]) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE user_notifications SET read_at = now()
         WHERE discord_user_id = $1 AND id = ANY($2) AND read_at IS NULL",
        discord_user_id,
        ids
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// `guild_ids` のお知らせのうち、`up_to` 以前のものをまとめて既読にする (それより新しいものは未読のまま残す)
pub async fn mark_read_up_to(
    pool: &PgPool,
    discord_user_id: &str,
    guild_ids: &[String],
    up_to: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE user_notifications SET read_at = now()
         WHERE discord_user_id = $1 AND guild_id = ANY($2) AND id <= $3 AND read_at IS NULL",
        discord_user_id,
        guild_ids,
        up_to
    )
    .execute(pool)
    .await?;
    Ok(())
}
