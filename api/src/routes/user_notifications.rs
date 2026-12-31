//! 自分宛てのお知らせ (Web の 🔔、#526)。設計は docs/user-notifications.md。
//!
//! 対象は常にセッション本人で、宛先の ID はリクエストから受け取らない。
//! 予定名を含むので、一覧・未読数・`up_to` による一括既読は、いま所属しているサーバーの分に絞る。

use actix_web::{HttpResponse, get, post, web};
use futures_util::{StreamExt as _, stream};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

use super::events::MEMBER_ACCESS_CONCURRENCY;
use crate::{
    auth::AuthUser,
    error::{ApiError, ErrorBody},
    models::user_notifications::{self, UserNotificationPage},
    state::AppState,
    user_notifications::MAX_PER_USER,
};

#[derive(Debug, Deserialize, IntoParams)]
pub struct NotificationListQuery {
    /// 続きを取るときに、前のページの最後の `id` を渡す (それより古いものを返す)
    pub before: Option<i64>,
}

/// 自分宛てのお知らせの一覧。新しい順に 1 ページ ([`user_notifications::PAGE_SIZE`] 件) ずつ返す。
/// 退出したサーバーと、所属を確認できなかったサーバーの分は含まない
#[utoipa::path(
    tag = "notifications",
    params(NotificationListQuery),
    responses(
        (status = 200, body = UserNotificationPage),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
    )
)]
#[get("/users/@me/notifications")]
pub async fn list(
    user: AuthUser,
    query: web::Query<NotificationListQuery>,
    state: web::Data<AppState>,
) -> Result<web::Json<UserNotificationPage>, ApiError> {
    let user_id = &user.discord_user_id;
    let candidates = user_notifications::guilds(&state.pool, user_id, query.before).await?;
    let guilds = current_guilds(&state, user_id, candidates).await;
    Ok(web::Json(
        user_notifications::list(&state.pool, user_id, &guilds, query.before).await?,
    ))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UnreadCount {
    #[schema(example = 3)]
    pub count: i64,
}

/// 自分宛てのお知らせの未読数。一覧と同じく、いま所属しているサーバーの分だけを数える
#[utoipa::path(
    tag = "notifications",
    responses((status = 200, body = UnreadCount), (status = 401, body = ErrorBody))
)]
#[get("/users/@me/notifications/unread-count")]
pub async fn unread_count(
    user: AuthUser,
    state: web::Data<AppState>,
) -> Result<web::Json<UnreadCount>, ApiError> {
    let user_id = &user.discord_user_id;
    // 開いている画面から定期的に呼ばれるので、所属を確かめるのは未読のあるサーバーだけにする
    let unread = user_notifications::unread_by_guild(&state.pool, user_id, None).await?;
    let candidates = unread
        .iter()
        .map(|(guild_id, _)| guild_id.clone())
        .collect();
    let guilds = current_guilds(&state, user_id, candidates).await;
    let count = unread
        .iter()
        .filter(|(guild_id, _)| guilds.contains(guild_id))
        .map(|(_, count)| count)
        .sum();
    Ok(web::Json(UnreadCount { count }))
}

/// 既読にする対象。`ids` と `up_to` のどちらか一方だけを指定する
#[derive(Debug, Deserialize, ToSchema)]
pub struct ReadInput {
    /// 既読にするお知らせの ID (1〜200 件)。本人宛てでない ID は無視する
    pub ids: Option<Vec<i64>>,
    /// この ID 以前をまとめて既読にする (「すべて既読」)。画面に出ている最新の ID を渡すと、
    /// その後に届いた、まだ見ていないものは未読のまま残る
    pub up_to: Option<i64>,
}

/// 自分宛てのお知らせを既読にする
#[utoipa::path(
    tag = "notifications",
    request_body = ReadInput,
    responses((status = 204), (status = 400, body = ErrorBody), (status = 401, body = ErrorBody))
)]
#[post("/users/@me/notifications/read")]
pub async fn read(
    user: AuthUser,
    body: web::Json<ReadInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let user_id = &user.discord_user_id;
    match (&body.ids, body.up_to) {
        (Some(ids), None) => {
            if ids.is_empty() || ids.len() as i64 > MAX_PER_USER {
                return Err(ApiError::BadRequest(format!(
                    "ids must have 1 to {MAX_PER_USER} items"
                )));
            }
            user_notifications::mark_read(&state.pool, user_id, ids).await?;
        }
        (None, Some(up_to)) => {
            // 一覧と同じ絞り込みをかける。かけないと、所属を確認できず一覧に出なかった分まで、見ないまま既読になる
            let unread =
                user_notifications::unread_by_guild(&state.pool, user_id, Some(up_to)).await?;
            let candidates = unread.into_iter().map(|(guild_id, _)| guild_id).collect();
            let guilds = current_guilds(&state, user_id, candidates).await;
            user_notifications::mark_read_up_to(&state.pool, user_id, &guilds, up_to).await?;
        }
        _ => {
            return Err(ApiError::BadRequest(
                "specify exactly one of ids or up_to".into(),
            ));
        }
    }
    Ok(HttpResponse::NoContent().finish())
}

/// `candidates` のうち、いま所属しているサーバーだけを返す。
/// 所属を確認できないサーバー (Discord の障害など) はその分だけを除き、全体は失敗させない
async fn current_guilds(state: &AppState, user_id: &str, candidates: Vec<String>) -> Vec<String> {
    stream::iter(candidates)
        .map(|guild_id| async move {
            match state.discord.member_access(&guild_id, user_id).await {
                Ok(access) => access.map(|_| guild_id),
                Err(error) => {
                    tracing::warn!(guild_id, %error, "could not check membership for user notifications");
                    None
                }
            }
        })
        .buffer_unordered(MEMBER_ACCESS_CONCURRENCY)
        .filter_map(|guild_id| async move { guild_id })
        .collect()
        .await
}
