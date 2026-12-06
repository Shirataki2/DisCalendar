//! 予定単位の通知メンション。Bot の同名モジュールと JSON 形式を揃える。
use futures_util::{StreamExt, TryStreamExt, stream};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    discord::{DiscordClient, Permissions, is_snowflake},
    error::ApiError,
};

pub const MENTIONS_MAX: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotificationMention {
    Everyone,
    Role { id: String },
    User { id: String },
}

pub fn validate(mentions: &[NotificationMention]) -> Result<(), ApiError> {
    if mentions.len() > MENTIONS_MAX {
        return Err(ApiError::BadRequest(
            "メンション先は10件以内で指定してください".into(),
        ));
    }
    for (index, mention) in mentions.iter().enumerate() {
        if matches!(mention, NotificationMention::Role { id } | NotificationMention::User { id }
            if !is_snowflake(id) || id.parse::<u64>().ok().is_none_or(|n| n == 0 || n.to_string() != *id))
        {
            return Err(ApiError::BadRequest("メンション先のIDが不正です".into()));
        }
        if mentions[..index].contains(mention) {
            return Err(ApiError::BadRequest("メンション先が重複しています".into()));
        }
    }
    Ok(())
}

/// メンション先を検証する。actor_id の省略は認証済み AdminUser の代理操作だけに許可する。
pub async fn validate_targets(
    discord: &DiscordClient,
    guild_id: &str,
    actor_id: Option<&str>,
    mentions: Option<&[NotificationMention]>,
) -> Result<(), ApiError> {
    let Some(mentions) = mentions.filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    validate(mentions)?;
    // 運営管理者は対象サーバーに参加せず代理編集できる。対象自体の所属は必ず検証する。
    let (guild, can_mention_everyone) = if let Some(actor_id) = actor_id {
        let access = discord
            .member_access(guild_id, actor_id)
            .await?
            .ok_or_else(|| {
                ApiError::Forbidden("メンションの指定にはサーバーへの参加が必要です".into())
            })?;
        (
            access.guild,
            access.permissions.has(Permissions::MENTION_EVERYONE),
        )
    } else {
        (
            discord
                .guild(guild_id)
                .await?
                .ok_or_else(|| ApiError::BadRequest("Bot がサーバーに参加していません".into()))?,
            true,
        )
    };
    validate_targets_with_guild(
        discord,
        guild_id,
        &guild,
        can_mention_everyone,
        actor_id,
        mentions,
    )
    .await
}

/// 更新で新しく付くメンション (`retained` = 変更前から付いていたものに無いもの) だけを返す (#459)。
///
/// 変更前から付いていたメンションは、付けた時点で付けた人の権限と対象の存在を検証済みなので、
/// 更新のたびに今の操作者の権限で検証し直さない。そうしないと、メンションに触れないタイトル修正や
/// ドラッグ移動まで「@everyone の権限が無い」「ロールが消えた」「メンバーが抜けた」で失敗し、
/// ユーザーメンションの存在確認でレート制限も消費してしまう。新しく付くものは従来どおり全て検証する
pub fn added(
    mentions: &[NotificationMention],
    retained: &[NotificationMention],
) -> Vec<NotificationMention> {
    mentions
        .iter()
        .filter(|mention| !retained.contains(mention))
        .cloned()
        .collect()
}

/// 予定の更新向けの [`validate_targets`]。件数・形式・重複は保存する値全体で、
/// 権限・存在は新しく付くもの ([`added`]) だけで検証する (#459)
pub async fn validate_update_targets(
    discord: &DiscordClient,
    guild_id: &str,
    actor_id: Option<&str>,
    mentions: Option<&[NotificationMention]>,
    retained: &[NotificationMention],
) -> Result<(), ApiError> {
    let Some(mentions) = mentions else {
        return Ok(());
    };
    validate(mentions)?;
    validate_targets(
        discord,
        guild_id,
        actor_id,
        Some(&added(mentions, retained)),
    )
    .await
}

/// 操作ユーザーを持たない経路 (API トークンなど) 向けに、一斉メンション可否を明示して検証する。
pub async fn validate_targets_for_guild(
    discord: &DiscordClient,
    guild_id: &str,
    can_mention_everyone: bool,
    mentions: Option<&[NotificationMention]>,
) -> Result<(), ApiError> {
    let Some(mentions) = mentions.filter(|m| !m.is_empty()) else {
        return Ok(());
    };
    validate(mentions)?;
    let guild = discord
        .guild(guild_id)
        .await?
        .ok_or_else(|| ApiError::BadRequest("Bot がサーバーに参加していません".into()))?;
    validate_targets_with_guild(
        discord,
        guild_id,
        &guild,
        can_mention_everyone,
        None,
        mentions,
    )
    .await
}

async fn validate_targets_with_guild(
    discord: &DiscordClient,
    guild_id: &str,
    guild: &crate::discord::GuildSnapshot,
    can_mention_everyone: bool,
    actor_id: Option<&str>,
    mentions: &[NotificationMention],
) -> Result<(), ApiError> {
    validate_roles(mentions, guild, can_mention_everyone)?;
    let user_count = mentions
        .iter()
        .filter(|m| matches!(m, NotificationMention::User { .. }))
        .count() as u32;
    if let Some(actor_id) = actor_id
        && user_count > 0
        && !discord.reserve_mention_lookups(actor_id, user_count).await
    {
        return Err(ApiError::TooManyRequests(
            "メンバーの確認が多すぎます。1分ほど待ってから再試行してください".into(),
        ));
    }
    let members: Vec<bool> = stream::iter(mentions.iter().filter_map(|mention| match mention {
        NotificationMention::User { id } => Some(id),
        _ => None,
    }))
    .map(|id| discord.is_current_member(guild_id, id))
    .buffered(4)
    .try_collect()
    .await?;
    if members.contains(&false) {
        return Err(ApiError::BadRequest(
            "メンション先のユーザーがサーバーに参加していません".into(),
        ));
    }
    Ok(())
}

/// 認可時に取得したギルド・権限のスナップショットでメンションを検証する。
pub(crate) fn validate_roles(
    mentions: &[NotificationMention],
    guild: &crate::discord::GuildSnapshot,
    can_mention_everyone: bool,
) -> Result<(), ApiError> {
    for mention in mentions {
        match mention {
            NotificationMention::Everyone if !can_mention_everyone => {
                return Err(ApiError::Forbidden(
                    "@everyone の指定には「全てのロールにメンション」権限が必要です".into(),
                ));
            }
            NotificationMention::Role { id } => {
                let role = guild
                    .mention_roles
                    .iter()
                    .find(|r| r.id == *id)
                    .ok_or_else(|| {
                        ApiError::BadRequest("このサーバーで選択できないロールです".into())
                    })?;
                if !role.mentionable && !can_mention_everyone {
                    return Err(ApiError::Forbidden(
                        "このロールの指定には「全てのロールにメンション」権限が必要です".into(),
                    ));
                }
            }
            NotificationMention::Everyone | NotificationMention::User { .. } => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validates_bounded_unique_string_ids_and_json_contract() {
        let raw = json!([{"type":"everyone"}, {"type":"role","id":"123456789012345678"}, {"type":"user","id":"234567890123456789"}]);
        let mentions: Vec<NotificationMention> = serde_json::from_value(raw.clone()).unwrap();
        assert!(validate(&mentions).is_ok());
        assert_eq!(serde_json::to_value(&mentions).unwrap(), raw);
        for id in [
            "0",
            "01",
            "-1",
            "18446744073709551616",
            "1><@everyone",
            "../1",
        ] {
            assert!(validate(&[NotificationMention::User { id: id.into() }]).is_err());
        }
        assert!(validate(&vec![NotificationMention::Everyone; 11]).is_err());
        assert!(validate(&[NotificationMention::Everyone, NotificationMention::Everyone]).is_err());
        assert!(
            serde_json::from_value::<NotificationMention>(json!({"type":"user","id":123})).is_err()
        );
        assert!(serde_json::from_value::<NotificationMention>(json!({"type":"here"})).is_err());
    }

    #[test]
    fn added_keeps_only_mentions_missing_from_retained() {
        let role = NotificationMention::Role { id: "1".into() };
        let user = NotificationMention::User { id: "2".into() };
        let retained = [NotificationMention::Everyone, role.clone()];
        assert!(added(&[NotificationMention::Everyone, role.clone()], &retained).is_empty());
        assert_eq!(
            added(&[role.clone(), user.clone()], &retained),
            vec![user.clone()]
        );
        assert_eq!(
            added(&[NotificationMention::Everyone], &[]),
            vec![NotificationMention::Everyone]
        );
    }
}
