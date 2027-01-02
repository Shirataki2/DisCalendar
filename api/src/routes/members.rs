//! 予定の詳細を開いたときだけ、作成者・更新者の表示名をまとめて解決する。
//! 管理権限を持つ人は、Webhook / API トークンを登録した人の表示名も解決できる (#440)。
use actix_web::{get, post, web};
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use super::GuildMember;
use crate::{
    discord::{MemberCandidate, MemberProfile},
    error::{ApiError, ErrorBody},
    models::events,
    state::AppState,
};

const MAX_IDS: usize = 20;

#[derive(Deserialize, IntoParams)]
pub struct MembersQuery {
    /// カンマ区切りの Discord ユーザー ID (最大 20 件)
    ids: String,
}

fn parse_ids(ids: &str) -> Result<Vec<String>, ApiError> {
    let ids: Vec<_> = ids.split(',').collect();
    if ids.len() > MAX_IDS
        || ids
            .iter()
            .any(|id| id.parse::<u64>().ok().is_none_or(|n| n.to_string() != *id))
    {
        return Err(ApiError::BadRequest(
            "ids must contain 1 to 20 snowflakes".into(),
        ));
    }
    let mut ids: Vec<_> = ids.into_iter().map(str::to_owned).collect();
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

#[utoipa::path(
    tag = "guilds",
    params(MembersQuery, ("guild_id" = String, Path, description = "ギルド ID")),
    responses((status = 200, body = Vec<MemberProfile>), (status = 400, body = ErrorBody),
              (status = 401, body = ErrorBody), (status = 403, body = ErrorBody))
)]
#[get("/{guild_id}/members")]
pub async fn profiles(
    member: GuildMember,
    query: web::Query<MembersQuery>,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<MemberProfile>>, ApiError> {
    let ids = parse_ids(&query.ids)?;
    // 任意 ID による Discord API の総当たりを防ぐ。クライアントは操作者を保存時に偽装できない。
    let mut authors = events::author_ids(&state.pool, member.guild_id(), &ids).await?;
    // 変更履歴 (#165) に残った操作者も、最終更新者と同じく予定の操作者として解決してよい
    let participants: Vec<String> = sqlx::query_scalar("SELECT created_by FROM schedule_polls WHERE guild_id=$1 AND created_by=ANY($2) UNION SELECT v.user_id FROM schedule_poll_votes v JOIN schedule_poll_options o ON o.id=v.option_id JOIN schedule_polls p ON p.id=o.poll_id WHERE p.guild_id=$1 AND v.user_id=ANY($2) UNION SELECT i.user_id FROM schedule_poll_invitees i JOIN schedule_polls p ON p.id=i.poll_id WHERE p.guild_id=$1 AND i.user_id=ANY($2) UNION SELECT actor_discord_user_id FROM event_history WHERE guild_id=$1 AND actor_discord_user_id=ANY($2)")
        .bind(member.guild_id()).bind(&ids).fetch_all(&state.pool).await?;
    authors.extend(participants);
    // Webhook / API トークンを登録した人 (#440)。一覧 (登録者の ID) を見られるのは管理権限を持つ人だけなので、
    // 解決できるのも同じ人に限る (一般メンバーに任意 ID の確認経路を増やさない)
    if member.permissions().can_manage_server() {
        let creators: Vec<String> = sqlx::query_scalar("SELECT created_by FROM guild_webhooks WHERE guild_id=$1 AND created_by=ANY($2) UNION SELECT created_by FROM guild_api_tokens WHERE guild_id=$1 AND created_by=ANY($2)")
            .bind(member.guild_id()).bind(&ids).fetch_all(&state.pool).await?;
        authors.extend(creators);
    }
    authors.sort();
    authors.dedup();
    if authors.len() != ids.len() {
        return Err(ApiError::BadRequest(
            "ids must be event authors, poll participants, or integration creators in this guild"
                .into(),
        ));
    }
    let profiles = stream::iter(ids)
        .map(|id| {
            let discord = &state.discord;
            let guild_id = member.guild_id();
            async move { discord.member_profile(guild_id, &id).await }
        })
        .buffered(4)
        .try_collect()
        .await?;
    Ok(web::Json(profiles))
}

/// メンション先の確認。予定の編集権限を持つ利用者だけが任意のメンバー ID を解決できる。
#[utoipa::path(
    tag = "guilds",
    params(MembersQuery, ("guild_id" = String, Path, description = "ギルド ID")),
    responses((status = 200, body = Vec<MemberProfile>), (status = 400, body = ErrorBody),
              (status = 401, body = ErrorBody), (status = 403, body = ErrorBody))
)]
#[get("/{guild_id}/mention-members")]
pub async fn mention_profiles(
    member: GuildMember,
    query: web::Query<MembersQuery>,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<MemberProfile>>, ApiError> {
    super::events::ensure_can_edit(&state.pool, &member).await?;
    let ids = parse_ids(&query.ids)?;
    if ids.len() > 10 || ids.iter().any(|id| id == "0") {
        return Err(ApiError::BadRequest(
            "メンション先は10件以内のユーザーIDで指定してください".into(),
        ));
    }
    if !state
        .discord
        .reserve_mention_lookups(&member.user.discord_user_id, ids.len() as u32)
        .await
    {
        return Err(ApiError::TooManyRequests(
            "メンバーの確認が多すぎます。1分ほど待ってから再試行してください".into(),
        ));
    }
    let resolved = stream::iter(ids)
        .map(|id| {
            let discord = &state.discord;
            let guild_id = member.guild_id();
            async move { discord.member_profile(guild_id, &id).await }
        })
        .buffered(4)
        .try_collect()
        .await?;
    Ok(web::Json(resolved))
}

/// 検索語の上限。Discord のニックネーム・ユーザー名の上限 (32 文字) に合わせる
const SEARCH_QUERY_MAX_CHARS: usize = 32;

#[derive(Deserialize, ToSchema)]
pub struct MemberSearchInput {
    /// 名前の先頭部分、または Discord ユーザー ID (1〜32 文字)
    q: String,
}

/// 名前でメンバーを探す (#545)。日程調整で回答してほしい人を選ぶためのもので、予定の編集権限を持つ利用者だけが使える。
/// Bot は候補に出さない。
/// 読み取りだが POST にして、検索語 (人の名前) を本文で受ける。URL に入れると、Discord のエラーを
/// 記録するときの span (`http.target`) からログに残るため
#[utoipa::path(
    tag = "guilds",
    params(("guild_id" = String, Path, description = "ギルド ID")),
    request_body = MemberSearchInput,
    responses((status = 200, body = Vec<MemberCandidate>), (status = 400, body = ErrorBody),
              (status = 401, body = ErrorBody), (status = 403, body = ErrorBody),
              (status = 429, body = ErrorBody))
)]
#[post("/{guild_id}/member-search")]
pub async fn search(
    member: GuildMember,
    input: web::Json<MemberSearchInput>,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<MemberCandidate>>, ApiError> {
    super::events::ensure_can_edit(&state.pool, &member).await?;
    let q = input.q.trim();
    if q.is_empty() || q.chars().count() > SEARCH_QUERY_MAX_CHARS {
        return Err(ApiError::BadRequest(
            "検索する名前は1〜32文字で入力してください".into(),
        ));
    }
    if !state
        .discord
        .reserve_mention_lookups(&member.user.discord_user_id, 1)
        .await
    {
        return Err(ApiError::TooManyRequests(
            "メンバーの確認が多すぎます。1分ほど待ってから再試行してください".into(),
        ));
    }
    Ok(web::Json(
        state.discord.search_members(member.guild_id(), q).await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_are_bounded_validated_and_deduplicated() {
        assert_eq!(parse_ids("333,111,333").unwrap(), vec!["111", "333"]);
        for ids in ["", "1,", "../1", "1/2", "01", "18446744073709551616"] {
            assert!(parse_ids(ids).is_err(), "{ids}");
        }
        assert!(parse_ids(&vec!["1"; 21].join(",")).is_err());
    }
}
