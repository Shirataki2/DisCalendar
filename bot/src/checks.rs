//! コマンドの権限チェック (旧 `utils/checks.rs` 相当)。
//!
//! 判定は api の `can_manage_server` と同じ「管理者 / サーバー管理 / メッセージの管理 / ロールの管理 のいずれか」で、
//! ギルドレベルの基本パーミッション (ロールの OR、オーナーは全権限) を見る。チャンネルごとの上書きは考慮しない
//! (web の restricted モードの判定と揃えるため)。

use std::collections::{HashMap, HashSet};

use poise::serenity_prelude::{self as serenity, ChannelId, ChannelType, GuildId, Permissions};

use crate::{data::Context, error::BotError};

/// 権限が足りないときにユーザーへ返すメッセージ
pub const MANAGE_PERMISSIONS_REQUIRED: &str = "このコマンドを実行するには「管理者」「サーバー管理」「メッセージの管理」「ロールの管理」のいずれかの権限が必要です";

/// 予定編集用。管理コマンドの案内とは分ける。
pub const EDIT_PERMISSIONS_REQUIRED: &str =
    "予定の作成には管理権限、または編集を許可されたロールが必要です";

pub async fn author_can_edit_events(
    ctx: Context<'_>,
    config: &crate::models::guild_config::GuildConfig,
) -> Result<bool, BotError> {
    if !config.restricted {
        return Ok(true);
    }
    let can_manage = author_can_manage_server(ctx).await?;
    let roles: Vec<String> = ctx
        .author_member()
        .await
        .map(|member| member.roles.iter().map(ToString::to_string).collect())
        .unwrap_or_default();
    Ok(config.can_edit_events(can_manage, &roles))
}

/// 旧実装・api と同じ「サーバー管理」判定。`administrator` を含むかどうかは serenity が各メソッドで考慮する
pub fn can_manage_server(permissions: Permissions) -> bool {
    permissions.administrator()
        || permissions.manage_guild()
        || permissions.manage_messages()
        || permissions.manage_roles()
}

/// コマンドを実行したユーザーのギルドレベルの権限。DM やメンバー情報が取れないときは `None`。
///
/// スラッシュコマンドでは interaction にメンバー情報 (ロール一覧) が付いてくるので、
/// キャッシュ上のギルド (ロール定義・オーナー) と突き合わせて計算する。
/// キャッシュにギルドがなければ HTTP で取り直す
pub async fn author_permissions(ctx: Context<'_>) -> Result<Option<Permissions>, BotError> {
    if ctx.guild_id().is_none() {
        return Ok(None);
    }
    let Some(member) = ctx.author_member().await else {
        return Ok(None);
    };
    Ok(Some(member_permissions(ctx, &member).await?))
}

/// コマンドを実行したサーバーでの、メンバーのギルドレベルの権限。
/// ボタンやメニューの操作では、操作した時点のメンバー情報 (`press.member`) を渡す
pub async fn member_permissions(
    ctx: Context<'_>,
    member: &serenity::Member,
) -> Result<Permissions, BotError> {
    // GuildRef はキャッシュのロック。await をまたがないよう、この式の中で計算して値だけ取り出す
    if let Some(permissions) = ctx.guild().map(|guild| guild.member_permissions(member)) {
        return Ok(permissions);
    }
    let guild: serenity::PartialGuild = member.guild_id.to_partial_guild(ctx.http()).await?;
    Ok(guild.member_permissions(member))
}

/// コマンドを実行したユーザーが「サーバー管理」権限を持つか。権限が分からないときは安全側に倒して false
pub async fn author_can_manage_server(ctx: Context<'_>) -> Result<bool, BotError> {
    Ok(author_permissions(ctx)
        .await?
        .is_some_and(can_manage_server))
}

/// `#[poise::command(check = "...")]` 用。権限がなければ本人にだけ理由を返して false
pub async fn require_manage_permissions(ctx: Context<'_>) -> Result<bool, BotError> {
    let locale = crate::i18n::user_locale(ctx);
    if author_can_manage_server(ctx).await? {
        return Ok(true);
    }
    ctx.send(
        poise::CreateReply::default()
            .content(crate::messages::message(
                locale,
                MANAGE_PERMISSIONS_REQUIRED,
            ))
            .ephemeral(true),
    )
    .await?;
    Ok(false)
}

/// Bot 自身のあるチャンネルでの権限
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelPermissions {
    /// ロールとチャンネルの権限上書きを反映した権限 (管理者なら全権限)
    pub permissions: Permissions,
    /// スレッドかどうか (投稿に必要な権限が `SEND_MESSAGES_IN_THREADS` になる)
    pub is_thread: bool,
}

/// 予定の通知を投稿するのに必要な権限: チャンネルを見る / メッセージを送信 (スレッドではスレッドでメッセージを送信) / 埋め込みリンク
pub fn notification_permissions(is_thread: bool) -> Permissions {
    let send = if is_thread {
        Permissions::SEND_MESSAGES_IN_THREADS
    } else {
        Permissions::SEND_MESSAGES
    };
    Permissions::VIEW_CHANNEL | send | Permissions::EMBED_LINKS
}

/// 権限の日本語名を「」で囲んで並べる (通知に関係する権限だけ)。例: 「チャンネルを見る」「埋め込みリンク」
pub fn describe_permissions(permissions: Permissions) -> String {
    describe_permissions_localized(permissions, crate::i18n::Locale::Ja)
}

pub fn describe_permissions_localized(
    permissions: Permissions,
    locale: crate::i18n::Locale,
) -> String {
    [
        (Permissions::VIEW_CHANNEL, "チャンネルを見る"),
        (Permissions::SEND_MESSAGES, "メッセージを送信"),
        (
            Permissions::SEND_MESSAGES_IN_THREADS,
            "スレッドでメッセージを送信",
        ),
        (Permissions::EMBED_LINKS, "埋め込みリンク"),
    ]
    .into_iter()
    .filter(|(permission, _)| permissions.contains(*permission))
    .map(|(_, name)| {
        let name = crate::messages::message(locale, name);
        crate::tr!(locale, "「{name}」", "\"{name}\"")
    })
    .collect()
}

/// Bot 自身の `channel_id` での権限 (ロール + チャンネルの権限上書き)。
/// スレッドなら親チャンネルの権限で計算する (スレッド自体には上書きがない)。
/// DM や、チャンネル・メンバー情報が取れないときは `None`
pub async fn bot_permissions_in(
    ctx: Context<'_>,
    channel_id: ChannelId,
) -> Result<Option<ChannelPermissions>, BotError> {
    let Some(guild_id) = ctx.guild_id() else {
        return Ok(None);
    };
    // CurrentUserRef / GuildRef はキャッシュのロックなので、値を取り出してすぐ手放す
    let bot_id = ctx.cache().current_user().id;
    // 自分のメンバー情報 (ロール一覧)。GuildCreate に含まれるのでキャッシュにあることが多く、なければ HTTP で取る
    let member = match ctx
        .guild()
        .and_then(|guild| guild.members.get(&bot_id).cloned())
    {
        Some(member) => member,
        None => guild_id.member(ctx.serenity_context(), bot_id).await?,
    };
    // チャンネル (権限上書き付き) は GUILDS インテントでキャッシュに同期される。スレッドは `to_channel` で取る
    let serenity::Channel::Guild(channel) = channel_id.to_channel(ctx.serenity_context()).await?
    else {
        return Ok(None);
    };
    let is_thread = matches!(
        channel.kind,
        ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::NewsThread
    );
    let target = if is_thread {
        let Some(parent_id) = channel.parent_id else {
            return Ok(None);
        };
        let serenity::Channel::Guild(parent) = parent_id.to_channel(ctx.serenity_context()).await?
        else {
            return Ok(None);
        };
        parent
    } else {
        channel
    };
    let permissions = match ctx
        .guild()
        .map(|guild| guild.user_permissions_in(&target, &member))
    {
        Some(permissions) => permissions,
        None => {
            let guild = guild_id.to_partial_guild(ctx.serenity_context()).await?;
            guild.user_permissions_in(&target, &member)
        }
    };
    Ok(Some(ChannelPermissions {
        permissions,
        is_thread,
    }))
}

/// Discord のエラーコード「Missing Access」。Bot が閲覧できないチャンネルの情報を取ろうとしたときに返る
pub const MISSING_ACCESS: isize = 50001;

/// Discord の API が返したエラーコード。通信の失敗など、応答にコードが無いときは `None`
pub fn discord_error_code(error: &serenity::Error) -> Option<isize> {
    match error {
        serenity::Error::Http(serenity::HttpError::UnsuccessfulRequest(response)) => {
            Some(response.error.code)
        }
        _ => None,
    }
}

/// 通知先に選ばれたチャンネルに Bot が投稿できるか確かめる。足りない権限があれば、それを示すエラーを返す。
/// 権限が分からないときは旧 Bot と同じく通す (ログに残す)
pub async fn ensure_can_post_notifications(
    ctx: Context<'_>,
    channel_id: ChannelId,
) -> Result<(), BotError> {
    let missing = match bot_permissions_in(ctx, channel_id).await {
        Ok(Some(bot)) => notification_permissions(bot.is_thread) - bot.permissions,
        Ok(None) => {
            tracing::warn!(
                guild_id = ?ctx.guild_id(),
                channel_id = channel_id.get(),
                "could not determine the bot's permissions in the channel; saving anyway"
            );
            return Ok(());
        }
        // Bot が閲覧できないチャンネルは、権限を調べるための情報の取得から拒否される
        Err(BotError::Serenity(error)) if discord_error_code(&error) == Some(MISSING_ACCESS) => {
            Permissions::VIEW_CHANNEL
        }
        Err(error) => return Err(error),
    };
    if missing.is_empty() {
        return Ok(());
    }
    Err(crate::user_error!(
        "<#{channel_id}> で Bot に {} の権限がないため、通知を投稿できません。\
         Bot のロールかチャンネルの権限設定を見直してから、もう一度お試しください",
        "The bot cannot post notifications in <#{channel_id}> because it lacks {}. Review its role or channel permissions and try again.",
        describe_permissions_localized(missing, crate::i18n::user_locale(ctx))
    ))
}

/// `@everyone` が対象チャンネルを閲覧できるか (公開チャンネルか) の純粋計算 (#325)。
/// 通知・まとめ投稿・`/list` など複数人が読むメッセージでは非公開チャンネルの ID を出さないために使う
pub fn everyone_can_view_channel(
    everyone_base: Permissions,
    guild_id: GuildId,
    overwrites: &[serenity::PermissionOverwrite],
) -> bool {
    if everyone_base.administrator() {
        return true;
    }
    let mut perms = everyone_base;
    let everyone_role = serenity::RoleId::new(guild_id.get());
    if let Some(ow) = overwrites
        .iter()
        .find(|o| o.kind == serenity::PermissionOverwriteType::Role(everyone_role))
    {
        perms.remove(ow.deny);
        perms.insert(ow.allow);
    }
    perms.view_channel()
}

/// 共有メッセージ (`/list` / 通知 / まとめ投稿) 用に、`@everyone` が閲覧できない
/// 非公開チャンネルの `discord_channel_id` を伏せる (#325)。確認に失敗した場合はフェイルクローズ
pub async fn redact_private_event_channels_for_everyone(
    cache: Option<&serenity::Cache>,
    http: &serenity::Http,
    guild_id: GuildId,
    events: &mut [crate::models::events::Event],
) {
    let channel_ids: HashSet<String> = events
        .iter()
        .filter_map(|e| e.discord_channel_id.clone())
        .collect();
    if channel_ids.is_empty() {
        return;
    }

    let everyone_role = serenity::RoleId::new(guild_id.get());
    let everyone_base = match cache.and_then(|c| {
        c.guild(guild_id).map(|g| {
            g.roles
                .get(&everyone_role)
                .map_or(Permissions::empty(), |r| r.permissions)
        })
    }) {
        Some(perms) => perms,
        None => match guild_id.to_partial_guild(http).await {
            Ok(guild) => guild
                .roles
                .get(&everyone_role)
                .map_or(Permissions::empty(), |r| r.permissions),
            Err(error) => {
                tracing::warn!(%error, guild_id = guild_id.get(), "failed to resolve guild for channel visibility; redacting channel IDs");
                for event in events {
                    event.discord_channel_id = None;
                }
                return;
            }
        },
    };

    let mut visibility: HashMap<String, bool> = HashMap::new();
    for raw_id in channel_ids {
        let Ok(cid) = raw_id.parse::<std::num::NonZeroU64>().map(ChannelId::from) else {
            visibility.insert(raw_id, false);
            continue;
        };
        let overwrites = match cache.and_then(|c| {
            c.guild(guild_id).and_then(|g| {
                g.channels
                    .get(&cid)
                    .map(|ch| ch.permission_overwrites.clone())
            })
        }) {
            Some(overwrites) => Some(overwrites),
            None => match cid.to_channel(http).await {
                Ok(serenity::Channel::Guild(ch)) if ch.guild_id == guild_id => {
                    Some(ch.permission_overwrites)
                }
                _ => None,
            },
        };
        let is_public =
            overwrites.is_some_and(|ow| everyone_can_view_channel(everyone_base, guild_id, &ow));
        visibility.insert(raw_id, is_public);
    }

    for event in events {
        if let Some(cid) = event.discord_channel_id.as_deref()
            && !visibility.get(cid).copied().unwrap_or(false)
        {
            event.discord_channel_id = None;
        }
    }
}

/// 本人向け応答 (`/search`) 用に、実行者に `VIEW_CHANNEL` がないチャンネルの ID を伏せる (#325)。
/// 確認に失敗した場合はフェイルクローズ
pub async fn redact_inaccessible_event_channels_for_author(
    ctx: Context<'_>,
    events: &mut [crate::models::events::Event],
) {
    let Some(guild_id) = ctx.guild_id() else {
        for event in events {
            event.discord_channel_id = None;
        }
        return;
    };
    let member = ctx.author_member().await;
    redact_inaccessible_event_channels_for_member(
        ctx.serenity_context(),
        guild_id,
        member.as_deref(),
        events,
    )
    .await;
}

/// 指定したメンバー情報 (コンポーネント操作時の最新 `press.member` 等) に基づき、
/// `VIEW_CHANNEL` がないチャンネルの ID を伏せる (#325)。確認に失敗した場合はフェイルクローズ
pub async fn redact_inaccessible_event_channels_for_member(
    ctx: &serenity::Context,
    guild_id: GuildId,
    member: Option<&serenity::Member>,
    events: &mut [crate::models::events::Event],
) {
    let channel_ids: HashSet<String> = events
        .iter()
        .filter_map(|e| e.discord_channel_id.clone())
        .collect();
    if channel_ids.is_empty() {
        return;
    }

    let Some(member) = member else {
        for event in events {
            event.discord_channel_id = None;
        }
        return;
    };

    let mut partial_guild: Option<serenity::PartialGuild> = None;
    let mut visibility: HashMap<String, bool> = HashMap::new();
    for raw_id in channel_ids {
        let Ok(cid) = raw_id.parse::<std::num::NonZeroU64>().map(ChannelId::from) else {
            visibility.insert(raw_id, false);
            continue;
        };
        let cached_view = ctx.cache.guild(guild_id).and_then(|g| {
            g.channels
                .get(&cid)
                .map(|ch| g.user_permissions_in(ch, member).view_channel())
        });
        let can_view = match cached_view {
            Some(v) => v,
            None => match cid.to_channel(&ctx.http).await {
                Ok(serenity::Channel::Guild(ch)) if ch.guild_id == guild_id => {
                    if let Some(v) = ctx
                        .cache
                        .guild(guild_id)
                        .map(|g| g.user_permissions_in(&ch, member).view_channel())
                    {
                        v
                    } else {
                        if partial_guild.is_none() {
                            partial_guild = guild_id.to_partial_guild(&ctx.http).await.ok();
                        }
                        partial_guild
                            .as_ref()
                            .is_some_and(|g| g.user_permissions_in(&ch, member).view_channel())
                    }
                }
                _ => false,
            },
        };
        visibility.insert(raw_id, can_view);
    }

    for event in events {
        if let Some(cid) = event.discord_channel_id.as_deref()
            && !visibility.get(cid).copied().unwrap_or(false)
        {
            event.discord_channel_id = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bot が閲覧できないチャンネルは、情報の取得に 403 (Missing Access) が返る。
    /// これを通信の失敗と区別できないと、足りない権限を案内できない
    #[tokio::test]
    async fn reads_missing_access_from_the_discord_response() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = serenity::HttpBuilder::new("test")
            .proxy(format!("http://{}", listener.local_addr().unwrap()))
            .ratelimiter_disabled(true)
            .build();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 4096]).await.unwrap();
            let body = r#"{"message":"Missing Access","code":50001}"#;
            let response = format!(
                "HTTP/1.1 403 Forbidden\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(response.as_bytes()).await.unwrap();
        });
        let error = http.get_channel(ChannelId::new(1)).await.unwrap_err();
        server.await.unwrap();
        assert_eq!(discord_error_code(&error), Some(MISSING_ACCESS));

        // 応答が無いときは権限の問題とみなさない
        let unreachable = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();
        let error = unreachable
            .get_channel(ChannelId::new(1))
            .await
            .unwrap_err();
        assert_eq!(discord_error_code(&error), None);
    }

    #[test]
    fn notification_permissions_depend_on_thread() {
        assert_eq!(
            notification_permissions(false),
            Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS
        );
        assert_eq!(
            notification_permissions(true),
            Permissions::VIEW_CHANNEL
                | Permissions::SEND_MESSAGES_IN_THREADS
                | Permissions::EMBED_LINKS
        );
        // 管理者は全権限なので何も足りない
        assert!((notification_permissions(false) - Permissions::all()).is_empty());
        // 閲覧だけだと送信と埋め込みが足りない
        let missing = notification_permissions(false) - Permissions::VIEW_CHANNEL;
        assert_eq!(
            missing,
            Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS
        );
    }

    #[test]
    fn describes_permissions_in_japanese() {
        assert_eq!(
            describe_permissions(Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS),
            "「メッセージを送信」「埋め込みリンク」"
        );
        assert_eq!(
            describe_permissions(Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES_IN_THREADS),
            "「チャンネルを見る」「スレッドでメッセージを送信」"
        );
        // 通知に関係ない権限は出さない
        assert_eq!(describe_permissions(Permissions::MANAGE_GUILD), "");
    }

    #[test]
    fn any_of_the_four_manage_permissions_is_enough() {
        for p in [
            Permissions::ADMINISTRATOR,
            Permissions::MANAGE_GUILD,
            Permissions::MANAGE_MESSAGES,
            Permissions::MANAGE_ROLES,
            Permissions::MANAGE_GUILD | Permissions::SEND_MESSAGES,
        ] {
            assert!(can_manage_server(p), "{p:?}");
        }
    }

    #[test]
    fn other_permissions_are_not_enough() {
        for p in [
            Permissions::empty(),
            Permissions::SEND_MESSAGES | Permissions::VIEW_CHANNEL,
            Permissions::MANAGE_CHANNELS | Permissions::KICK_MEMBERS,
        ] {
            assert!(!can_manage_server(p), "{p:?}");
        }
    }

    #[test]
    fn everyone_can_view_channel_respects_overwrites() {
        let guild_id = GuildId::new(100);
        let everyone = serenity::RoleId::new(100);
        let other = serenity::RoleId::new(200);
        // 既定で VIEW_CHANNEL あり、上書きなし → 公開
        assert!(everyone_can_view_channel(
            Permissions::VIEW_CHANNEL,
            guild_id,
            &[]
        ));
        // @everyone で VIEW_CHANNEL 拒否 → 非公開
        let private = [serenity::PermissionOverwrite {
            allow: Permissions::empty(),
            deny: Permissions::VIEW_CHANNEL,
            kind: serenity::PermissionOverwriteType::Role(everyone),
        }];
        assert!(!everyone_can_view_channel(
            Permissions::VIEW_CHANNEL,
            guild_id,
            &private
        ));
        // 他ロールの allow だけでは @everyone 公開にならない
        let role_only = [
            serenity::PermissionOverwrite {
                allow: Permissions::empty(),
                deny: Permissions::VIEW_CHANNEL,
                kind: serenity::PermissionOverwriteType::Role(everyone),
            },
            serenity::PermissionOverwrite {
                allow: Permissions::VIEW_CHANNEL,
                deny: Permissions::empty(),
                kind: serenity::PermissionOverwriteType::Role(other),
            },
        ];
        assert!(!everyone_can_view_channel(
            Permissions::VIEW_CHANNEL,
            guild_id,
            &role_only
        ));
    }
}
