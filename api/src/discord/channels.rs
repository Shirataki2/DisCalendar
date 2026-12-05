//! ギルドのチャンネル一覧と、Bot がそこに通知を投稿できるかの判定 (#181。#175 でも使う)。
//!
//! `GET /guilds/{id}/channels` はスレッドを含まない (Bot が見える通常のチャンネルだけ)。
//! 通知先にできるテキスト (type 0) とアナウンス (type 5) のチャンネルに絞り、カテゴリ (type 4) は
//! 表示用のグループ名として添える。Bot の権限はロールにチャンネルの上書きを反映して計算する
//! ([`compute_channel_permissions`])。判定の基準 (「チャンネルを見る」「メッセージを送信」
//! 「埋め込みリンク」) は Bot の `/init` (`bot/src/checks.rs` の `notification_permissions`) と同じ

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{
    DiscordClient, DiscordError, MemberAccess, checked_id,
    permissions::{
        PermissionOverwrite, Permissions, compute_base_permissions, compute_channel_permissions,
    },
};

const CHANNEL_TYPE_TEXT: u8 = 0;
const CHANNEL_TYPE_VOICE: u8 = 2;
const CHANNEL_TYPE_CATEGORY: u8 = 4;
const CHANNEL_TYPE_ANNOUNCEMENT: u8 = 5;
const CHANNEL_TYPE_STAGE_VOICE: u8 = 13;

/// `GET /guilds/{id}/channels` の 1 件のうち使う部分
#[derive(Debug, Deserialize)]
pub(super) struct ApiChannel {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: u8,
    pub name: Option<String>,
    #[serde(default)]
    pub position: i64,
    pub parent_id: Option<String>,
    #[serde(default)]
    pub permission_overwrites: Vec<ApiOverwrite>,
}

#[derive(Debug, Deserialize)]
pub(super) struct ApiOverwrite {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: u8,
    /// Discord は permissions を文字列化した整数で返す
    pub allow: String,
    pub deny: String,
}

impl ApiOverwrite {
    fn into_overwrite(self) -> PermissionOverwrite {
        PermissionOverwrite {
            id: self.id,
            kind: self.kind,
            allow: self.allow.parse().unwrap_or(0),
            deny: self.deny.parse().unwrap_or(0),
        }
    }
}

/// 通知の投稿に必要な権限。足りないものを利用者に示すために名前で返す
/// (表示名は web 側が持つ。Bot の `describe_permissions` と同じ 3 つ)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationPermission {
    ViewChannel,
    SendMessages,
    EmbedLinks,
}

impl NotificationPermission {
    /// API の表現 (snake_case) と同じ名前。エラーメッセージに入れる
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ViewChannel => "view_channel",
            Self::SendMessages => "send_messages",
            Self::EmbedLinks => "embed_links",
        }
    }

    const ALL: [(Self, u64); 3] = [
        (Self::ViewChannel, Permissions::VIEW_CHANNEL),
        (Self::SendMessages, Permissions::SEND_MESSAGES),
        (Self::EmbedLinks, Permissions::EMBED_LINKS),
    ];

    /// `permissions` に足りないもの (全部そろっていれば空)
    fn missing(permissions: Permissions) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|(_, bit)| !permissions.has(*bit))
            .map(|(name, _)| name)
            .collect()
    }
}

/// 通知先に選べるチャンネル (テキスト / アナウンス)。Discord の表示順 (カテゴリ → 位置) に並ぶ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct GuildChannel {
    #[schema(example = "782502586817314820")]
    pub id: String,
    #[schema(example = "予定の通知")]
    pub name: String,
    /// 所属するカテゴリの名前 (無ければ null)。表示のグループ分けに使う
    pub category: Option<String>,
    /// Bot がこのチャンネルに通知を投稿できるか (「チャンネルを見る」「メッセージを送信」
    /// 「埋め込みリンク」を持つか)。false のチャンネルは通知先に設定できない
    pub can_post: bool,
    /// `can_post` が false のときに足りない権限 (true なら空)
    pub missing_permissions: Vec<NotificationPermission>,
}

/// イベント開催場所に選べるチャンネルの種別 (#325)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventChannelKind {
    Voice,
    Stage,
}

/// ボイス / ステージチャンネルでスケジュールイベントを作るのに必要な権限 (#325)。
/// 表示名は web 側が持つ
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventChannelPermission {
    ViewChannel,
    Connect,
    CreateEvents,
    ManageChannels,
    MuteMembers,
    MoveMembers,
}

impl EventChannelPermission {
    /// API の表現 (snake_case) と同じ名前。エラーメッセージに入れる
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ViewChannel => "view_channel",
            Self::Connect => "connect",
            Self::CreateEvents => "create_events",
            Self::ManageChannels => "manage_channels",
            Self::MuteMembers => "mute_members",
            Self::MoveMembers => "move_members",
        }
    }

    const VOICE: [(Self, u64); 3] = [
        (Self::ViewChannel, Permissions::VIEW_CHANNEL),
        (Self::Connect, Permissions::CONNECT),
        (Self::CreateEvents, Permissions::CREATE_EVENTS),
    ];

    /// Discord 仕様: ステージイベントの作成にはステージモデレーター権限
    /// (MANAGE_CHANNELS / MUTE_MEMBERS / MOVE_MEMBERS) と VIEW_CHANNEL / CREATE_EVENTS が必要
    const STAGE: [(Self, u64); 5] = [
        (Self::ViewChannel, Permissions::VIEW_CHANNEL),
        (Self::CreateEvents, Permissions::CREATE_EVENTS),
        (Self::ManageChannels, Permissions::MANAGE_CHANNELS),
        (Self::MuteMembers, Permissions::MUTE_MEMBERS),
        (Self::MoveMembers, Permissions::MOVE_MEMBERS),
    ];

    /// `kind` のチャンネルでイベント作成に足りない権限 (全部そろっていれば空)
    pub fn missing(kind: EventChannelKind, permissions: Permissions) -> Vec<Self> {
        let required: &[(Self, u64)] = match kind {
            EventChannelKind::Voice => &Self::VOICE,
            EventChannelKind::Stage => &Self::STAGE,
        };
        required
            .iter()
            .filter(|(_, bit)| !permissions.has(*bit))
            .map(|(name, _)| *name)
            .collect()
    }

    /// `kind` のチャンネルに紐付いた既存イベントを変更・移動・削除できるか (#325)。
    /// Discord 仕様どおり、`VIEW_CHANNEL` + 種別ごとのチャンネル権限に加えて
    /// `CREATE_EVENTS` または `MANAGE_EVENTS` のいずれかを要求する
    pub fn can_modify(kind: EventChannelKind, permissions: Permissions) -> bool {
        let has_event_perm = permissions.create_events() || permissions.manage_events();
        if !has_event_perm {
            return false;
        }
        match kind {
            EventChannelKind::Voice => {
                permissions.has(Permissions::VIEW_CHANNEL) && permissions.has(Permissions::CONNECT)
            }
            EventChannelKind::Stage => {
                permissions.has(Permissions::VIEW_CHANNEL)
                    && permissions.has(Permissions::MANAGE_CHANNELS)
                    && permissions.has(Permissions::MUTE_MEMBERS)
                    && permissions.has(Permissions::MOVE_MEMBERS)
            }
        }
    }
}

/// Discord イベントの開催場所に選べるチャンネル (ボイス / ステージ) と権限判定 (#325)。
/// Discord の表示順 (カテゴリ → 位置) に並ぶ
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EventChannel {
    #[schema(example = "782502586817314821")]
    pub id: String,
    #[schema(example = "雑談")]
    pub name: String,
    pub kind: EventChannelKind,
    /// 所属するカテゴリの名前 (無ければ null)。表示のグループ分けに使う
    pub category: Option<String>,
    /// Bot と操作者の両方がこのチャンネルでイベントを作成できるか
    pub can_create_event: bool,
    /// Bot に足りない権限 (足りていれば空)
    pub bot_missing_permissions: Vec<EventChannelPermission>,
    /// 操作者本人に足りない権限 (足りていれば空)
    pub user_missing_permissions: Vec<EventChannelPermission>,
}

/// 予定の作成・更新・削除時に最新情報で検証したイベント開催チャンネルの結果 (#325)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedEventChannel {
    pub id: String,
    pub kind: EventChannelKind,
    pub bot_missing_permissions: Vec<EventChannelPermission>,
    pub bot_can_modify: bool,
    pub user_missing_permissions: Vec<EventChannelPermission>,
    pub user_is_member: bool,
    pub user_can_view: bool,
    pub user_can_modify: bool,
}

/// キャッシュに持つ 1 件。呼び出し元ごとの「見えるか」の判定に権限上書きも残しておく
/// (Bot の投稿可否は Bot 共通なので計算済みで持つ)
#[derive(Debug, Clone)]
pub(super) struct CachedChannel {
    pub channel: GuildChannel,
    pub overwrites: Vec<PermissionOverwrite>,
}

/// キャッシュに持つイベント開催チャンネル 1 件 (#325)
#[derive(Debug, Clone)]
pub(super) struct CachedEventChannel {
    pub id: String,
    pub name: String,
    pub kind: EventChannelKind,
    pub category: Option<String>,
    pub bot_missing_permissions: Vec<EventChannelPermission>,
    pub bot_can_modify: bool,
    pub overwrites: Vec<PermissionOverwrite>,
}

/// 1 回の `GET /guilds/{id}/channels` から組み立ててキャッシュする全チャンネル情報
#[derive(Debug, Clone)]
pub(super) struct CachedGuildChannels {
    pub notification: Vec<CachedChannel>,
    pub event: Vec<CachedEventChannel>,
}

impl CachedChannel {
    /// `viewer` がこのチャンネルを見られるか (「チャンネルを見る」を上書き込みで持つか)。
    /// Bot には見えても本人には見えないチャンネル (スタッフ専用など) を API から列挙できないようにする
    fn visible_to(&self, guild_id: &str, viewer: &MemberAccess) -> bool {
        compute_channel_permissions(
            viewer.permissions,
            guild_id,
            &viewer.user_id,
            &viewer.roles,
            &self.overwrites,
        )
        .has(Permissions::VIEW_CHANNEL)
    }
}

impl CachedEventChannel {
    fn viewer_permissions(&self, guild_id: &str, viewer: &MemberAccess) -> Permissions {
        compute_channel_permissions(
            viewer.permissions,
            guild_id,
            &viewer.user_id,
            &viewer.roles,
            &self.overwrites,
        )
    }

    fn is_public_to_everyone(&self, guild_id: &str, everyone_base: Permissions) -> bool {
        compute_channel_permissions(everyone_base, guild_id, "", &[], &self.overwrites)
            .has(Permissions::VIEW_CHANNEL)
    }

    fn to_event_channel(&self, guild_id: &str, viewer: &MemberAccess) -> Option<EventChannel> {
        let perms = self.viewer_permissions(guild_id, viewer);
        if !perms.has(Permissions::VIEW_CHANNEL) {
            return None;
        }
        let user_missing = EventChannelPermission::missing(self.kind, perms);
        Some(EventChannel {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind,
            category: self.category.clone(),
            can_create_event: self.bot_missing_permissions.is_empty() && user_missing.is_empty(),
            bot_missing_permissions: self.bot_missing_permissions.clone(),
            user_missing_permissions: user_missing,
        })
    }
}

/// Discord の応答から通知先・イベント開催場所の両一覧を組み立てる (純粋関数。テスト用に分けてある)
pub(super) fn build_guild_channels(
    guild_id: &str,
    bot_user_id: &str,
    base: Permissions,
    bot_roles: &[String],
    channels: Vec<ApiChannel>,
) -> CachedGuildChannels {
    // カテゴリの id → (位置, 名前)。カテゴリ自体の並びで先にグループ分けする
    let categories: HashMap<String, (i64, String)> = channels
        .iter()
        .filter(|c| c.kind == CHANNEL_TYPE_CATEGORY)
        .map(|c| {
            (
                c.id.clone(),
                (c.position, c.name.clone().unwrap_or_default()),
            )
        })
        .collect();
    let mut notification_sortable: Vec<(i64, i64, u64, CachedChannel)> = Vec::new();
    let mut event_sortable: Vec<(i64, i64, u64, CachedEventChannel)> = Vec::new();

    for c in channels {
        let category = c.parent_id.as_ref().and_then(|id| categories.get(id));
        // カテゴリに属さないチャンネルは Discord でも一番上に出る
        let category_position = category.map_or(i64::MIN, |(position, _)| *position);
        let id_order = c.id.parse::<u64>().unwrap_or(u64::MAX);
        let category_name = category.map(|(_, name)| name.clone());

        match c.kind {
            CHANNEL_TYPE_TEXT | CHANNEL_TYPE_ANNOUNCEMENT => {
                let overwrites: Vec<PermissionOverwrite> = c
                    .permission_overwrites
                    .into_iter()
                    .map(ApiOverwrite::into_overwrite)
                    .collect();
                let permissions = compute_channel_permissions(
                    base,
                    guild_id,
                    bot_user_id,
                    bot_roles,
                    &overwrites,
                );
                let missing = NotificationPermission::missing(permissions);
                notification_sortable.push((
                    category_position,
                    c.position,
                    id_order,
                    CachedChannel {
                        channel: GuildChannel {
                            id: c.id,
                            name: c.name.unwrap_or_default(),
                            category: category_name,
                            can_post: missing.is_empty(),
                            missing_permissions: missing,
                        },
                        overwrites,
                    },
                ));
            }
            CHANNEL_TYPE_VOICE | CHANNEL_TYPE_STAGE_VOICE => {
                let kind = if c.kind == CHANNEL_TYPE_STAGE_VOICE {
                    EventChannelKind::Stage
                } else {
                    EventChannelKind::Voice
                };
                let overwrites: Vec<PermissionOverwrite> = c
                    .permission_overwrites
                    .into_iter()
                    .map(ApiOverwrite::into_overwrite)
                    .collect();
                let permissions = compute_channel_permissions(
                    base,
                    guild_id,
                    bot_user_id,
                    bot_roles,
                    &overwrites,
                );
                let bot_missing_permissions = EventChannelPermission::missing(kind, permissions);
                let bot_can_modify = EventChannelPermission::can_modify(kind, permissions);
                event_sortable.push((
                    category_position,
                    c.position,
                    id_order,
                    CachedEventChannel {
                        id: c.id,
                        name: c.name.unwrap_or_default(),
                        kind,
                        category: category_name,
                        bot_missing_permissions,
                        bot_can_modify,
                        overwrites,
                    },
                ));
            }
            _ => {}
        }
    }

    notification_sortable.sort_by_key(|(category, position, id, _)| (*category, *position, *id));
    event_sortable.sort_by_key(|(category, position, id, _)| (*category, *position, *id));
    CachedGuildChannels {
        notification: notification_sortable
            .into_iter()
            .map(|(_, _, _, c)| c)
            .collect(),
        event: event_sortable.into_iter().map(|(_, _, _, c)| c).collect(),
    }
}

#[cfg(test)]
pub(super) fn build_channel_list(
    guild_id: &str,
    bot_user_id: &str,
    base: Permissions,
    bot_roles: &[String],
    channels: Vec<ApiChannel>,
) -> Vec<CachedChannel> {
    build_guild_channels(guild_id, bot_user_id, base, bot_roles, channels).notification
}

impl DiscordClient {
    async fn refresh_viewer_access(
        &self,
        guild_id: &str,
        viewer: &MemberAccess,
    ) -> Result<MemberAccess, DiscordError> {
        // 閲覧者の基本権限は、今のギルド情報 (一覧を作り直したときに取り直したロールごとの権限) から
        // 計算し直す。extractor が組み立てた `viewer.permissions` は最長 5 分前のギルドキャッシュ由来なので、
        // ロールから権限を外した直後に古い権限のまま返さないため
        let guild = self.guild(guild_id).await?.ok_or(DiscordError::GuildGone)?;
        Ok(MemberAccess {
            permissions: compute_base_permissions(
                &guild.id,
                &guild.owner_id,
                &viewer.user_id,
                &guild.role_permissions,
                &viewer.roles,
            ),
            guild,
            user_id: viewer.user_id.clone(),
            roles: viewer.roles.clone(),
        })
    }

    /// `viewer` に見える、通知先に選べるチャンネルの一覧と Bot の投稿可否。
    /// Bot には見えても `viewer` 本人に「チャンネルを見る」が無いチャンネルは返さない
    /// (一般メンバーがスタッフ専用チャンネルの名前を API から列挙できないようにする)。
    /// Discord から取った一覧は [`super::CHANNELS_TTL`] の間キャッシュする (チャンネルの追加・改名や
    /// 権限変更の反映はその分だけ遅れる。`refresh_permissions` (#122) で捨てられる)。
    /// Bot が未参加 (キャッシュ上は参加していても Discord から 403 / 404) なら [`DiscordError::GuildGone`]
    pub async fn guild_channels(
        &self,
        guild_id: &str,
        viewer: &MemberAccess,
    ) -> Result<Vec<GuildChannel>, DiscordError> {
        let channels = self.all_channels(guild_id).await?;
        let viewer = self.refresh_viewer_access(guild_id, viewer).await?;
        Ok(channels
            .notification
            .iter()
            .filter(|c| c.visible_to(guild_id, &viewer))
            .map(|c| c.channel.clone())
            .collect())
    }

    /// `viewer` に見える、Discord イベント開催場所に選べるチャンネル (ボイス / ステージ) の一覧 (#325)。
    /// 本人に「チャンネルを見る」が無いチャンネルは一覧から除外し、見えるチャンネルについて
    /// Bot と本人それぞれの不足権限を返す
    pub async fn guild_event_channels(
        &self,
        guild_id: &str,
        viewer: &MemberAccess,
    ) -> Result<Vec<EventChannel>, DiscordError> {
        let channels = self.all_channels(guild_id).await?;
        let viewer = self.refresh_viewer_access(guild_id, viewer).await?;
        Ok(channels
            .event
            .iter()
            .filter_map(|c| c.to_event_channel(guild_id, &viewer))
            .collect())
    }

    /// `viewer` が `VIEW_CHANNEL` を持つイベント開催チャンネル ID の集合 (#325)。
    /// 予定一覧・変更履歴・MCP の読み取り応答で、閲覧権限のない非公開チャンネル ID を伏せるために使う
    pub async fn visible_event_channel_ids(
        &self,
        guild_id: &str,
        viewer: &MemberAccess,
    ) -> Result<HashSet<String>, DiscordError> {
        let channels = self.all_channels(guild_id).await?;
        let viewer = self.refresh_viewer_access(guild_id, viewer).await?;
        Ok(channels
            .event
            .iter()
            .filter(|c| {
                c.viewer_permissions(guild_id, &viewer)
                    .has(Permissions::VIEW_CHANNEL)
            })
            .map(|c| c.id.clone())
            .collect())
    }

    /// `@everyone` が `VIEW_CHANNEL` を持つ公開イベント開催チャンネル ID の集合 (#325)。
    /// iCal フィードのように Discord 利用者を特定できない配信で、非公開チャンネル ID を出さないために使う
    pub async fn public_event_channel_ids(
        &self,
        guild_id: &str,
    ) -> Result<HashSet<String>, DiscordError> {
        let channels = self.all_channels(guild_id).await?;
        let guild = self.guild(guild_id).await?.ok_or(DiscordError::GuildGone)?;
        let everyone_base =
            Permissions::from_bits(guild.role_permissions.get(guild_id).copied().unwrap_or(0));
        Ok(channels
            .event
            .iter()
            .filter(|c| c.is_public_to_everyone(guild_id, everyone_base))
            .map(|c| c.id.clone())
            .collect())
    }

    /// キャッシュを使わず最新のロールとチャンネル上書きで `@everyone` 公開イベント開催チャンネル ID の集合を返す (#325)。
    /// 外部 Webhook の配信時に、非公開化直後のチャンネル ID が外部へ送られるのを防ぐために使う
    pub async fn public_event_channel_ids_fresh(
        &self,
        guild_id: &str,
    ) -> Result<HashSet<String>, DiscordError> {
        let (channels, guild) = self.fetch_all_channels_fresh(guild_id).await?;
        let everyone_base =
            Permissions::from_bits(guild.role_permissions.get(guild_id).copied().unwrap_or(0));
        Ok(channels
            .event
            .iter()
            .filter(|c| c.is_public_to_everyone(guild_id, everyone_base))
            .map(|c| c.id.clone())
            .collect())
    }

    /// 指定された `channel_id` がイベント開催可能なボイス / ステージチャンネルかを最新情報で検証する (#325)。
    /// 見つからない (削除済み・テキストチャンネル等) 場合は `Ok(None)`。
    /// 権限剥奪直後のキャッシュ残存を防ぐため、ギルド・Bot・チャンネル上書き・操作者ロールのすべてを
    /// キャッシュを経由せず取得する
    pub async fn resolve_event_channel(
        &self,
        guild_id: &str,
        channel_id: &str,
        viewer_user_id: Option<&str>,
    ) -> Result<Option<ResolvedEventChannel>, DiscordError> {
        let mut map = self
            .resolve_event_channels_fresh(guild_id, &[channel_id], viewer_user_id)
            .await?;
        Ok(map.remove(channel_id))
    }

    /// 複数のイベント開催チャンネル (例: 変更元と変更先) を 1 回の最新取得でまとめて検証する (#325)
    pub async fn resolve_event_channels_fresh(
        &self,
        guild_id: &str,
        channel_ids: &[&str],
        viewer_user_id: Option<&str>,
    ) -> Result<HashMap<String, ResolvedEventChannel>, DiscordError> {
        let (channels, latest_guild) = self.fetch_all_channels_fresh(guild_id).await?;
        let viewer_access = match viewer_user_id {
            Some(user_id) => match self.fetch_member(guild_id, user_id).await? {
                super::MemberLookup::Present(member) => {
                    let permissions = compute_base_permissions(
                        &latest_guild.id,
                        &latest_guild.owner_id,
                        user_id,
                        &latest_guild.role_permissions,
                        &member.roles,
                    );
                    Some(Some(MemberAccess {
                        guild: latest_guild.clone(),
                        user_id: user_id.to_owned(),
                        roles: member.roles.clone(),
                        permissions,
                    }))
                }
                super::MemberLookup::Missing | super::MemberLookup::Inaccessible => Some(None),
            },
            None => None,
        };
        let mut resolved = HashMap::new();
        for &cid in channel_ids {
            if resolved.contains_key(cid) {
                continue;
            }
            let Some(channel) = channels.event.iter().find(|c| c.id == cid) else {
                continue;
            };
            let (user_is_member, user_can_view, user_can_modify, user_missing_permissions) =
                match &viewer_access {
                    Some(Some(access)) => {
                        let perms = channel.viewer_permissions(guild_id, access);
                        (
                            true,
                            perms.has(Permissions::VIEW_CHANNEL),
                            EventChannelPermission::can_modify(channel.kind, perms),
                            EventChannelPermission::missing(channel.kind, perms),
                        )
                    }
                    Some(None) => (
                        false,
                        false,
                        false,
                        EventChannelPermission::missing(channel.kind, Permissions::default()),
                    ),
                    None => (true, true, true, Vec::new()),
                };
            resolved.insert(
                cid.to_owned(),
                ResolvedEventChannel {
                    id: channel.id.clone(),
                    kind: channel.kind,
                    bot_missing_permissions: channel.bot_missing_permissions.clone(),
                    bot_can_modify: channel.bot_can_modify,
                    user_missing_permissions,
                    user_is_member,
                    user_can_view,
                    user_can_modify,
                },
            );
        }
        Ok(resolved)
    }

    /// Bot から見える全チャンネル (キャッシュ込み)
    async fn all_channels(&self, guild_id: &str) -> Result<Arc<CachedGuildChannels>, DiscordError> {
        if let Some(cached) = self.channels.get(guild_id).await {
            return Ok(cached);
        }
        // Bot の投稿・作成可否はロールの権限 (ギルド情報、最長 5 分のキャッシュ) と Bot 自身のロールからも
        // 決まるので、一覧を作り直すときはそれらも取り直して、一覧と同じ鮮度 (1 分) にそろえる
        self.recache_guild_permissions(guild_id).await?;
        let bot_user_id = self.bot_user_id().await?;
        let access = self
            .member_access(guild_id, &bot_user_id)
            .await?
            .ok_or(DiscordError::GuildGone)?;
        let raw: Vec<ApiChannel> = self
            .get_json(&format!("/guilds/{}/channels", checked_id(guild_id)?))
            .await?
            .ok_or(DiscordError::GuildGone)?;
        let list = Arc::new(build_guild_channels(
            guild_id,
            &bot_user_id,
            access.permissions,
            &access.roles,
            raw,
        ));
        self.channels
            .insert(guild_id.to_owned(), list.clone())
            .await;
        Ok(list)
    }

    /// キャッシュを経由せず最新のギルド・Bot 権限・チャンネル一覧を取る (MCP 書き込み用)
    async fn fetch_all_channels_fresh(
        &self,
        guild_id: &str,
    ) -> Result<(Arc<CachedGuildChannels>, Arc<super::GuildSnapshot>), DiscordError> {
        let guild = self
            .fetch_guild(guild_id)
            .await?
            .ok_or(DiscordError::GuildGone)?;
        let bot_user_id = self.bot_user_id().await?;
        let bot_roles = match self.fetch_member(guild_id, &bot_user_id).await? {
            super::MemberLookup::Present(member) => member.roles.clone(),
            super::MemberLookup::Missing | super::MemberLookup::Inaccessible => {
                return Err(DiscordError::GuildGone);
            }
        };
        let bot_base = compute_base_permissions(
            &guild.id,
            &guild.owner_id,
            &bot_user_id,
            &guild.role_permissions,
            &bot_roles,
        );
        let raw: Vec<ApiChannel> = self
            .get_json(&format!("/guilds/{}/channels", checked_id(guild_id)?))
            .await?
            .ok_or(DiscordError::GuildGone)?;
        let list = Arc::new(build_guild_channels(
            guild_id,
            &bot_user_id,
            bot_base,
            &bot_roles,
            raw,
        ));
        Ok((list, guild))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(json: serde_json::Value) -> ApiChannel {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn lists_text_and_announcement_channels_in_display_order() {
        let base = Permissions::from_bits(
            Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS,
        );
        let channels = vec![
            channel(
                serde_json::json!({"id": "30", "type": 0, "name": "in-category", "position": 0, "parent_id": "20"}),
            ),
            channel(serde_json::json!({"id": "20", "type": 4, "name": "予定", "position": 1})),
            channel(serde_json::json!({"id": "12", "type": 2, "name": "voice", "position": 0})),
            channel(serde_json::json!({"id": "11", "type": 5, "name": "news", "position": 1})),
            channel(serde_json::json!({"id": "10", "type": 0, "name": "general", "position": 0})),
        ];
        let list: Vec<GuildChannel> = build_channel_list("g", "bot", base, &[], channels)
            .into_iter()
            .map(|c| c.channel)
            .collect();
        let names: Vec<&str> = list.iter().map(|c| c.name.as_str()).collect();
        // カテゴリ無し (位置順) → カテゴリ内。ボイスとカテゴリ自体は出ない
        assert_eq!(names, ["general", "news", "in-category"]);
        assert_eq!(list[2].category.as_deref(), Some("予定"));
        assert!(
            list.iter()
                .all(|c| c.can_post && c.missing_permissions.is_empty())
        );
    }

    #[test]
    fn reports_missing_permissions_from_overwrites() {
        let base = Permissions::from_bits(Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES);
        let channels = vec![
            // ロールで埋め込みを許可されている
            channel(serde_json::json!({
                "id": "10", "type": 0, "name": "ok", "position": 0,
                "permission_overwrites": [{"id": "r1", "type": 0, "allow": "16384", "deny": "0"}]
            })),
            // @everyone で閲覧を禁止されている (埋め込みも元々無い)
            channel(serde_json::json!({
                "id": "11", "type": 0, "name": "staff", "position": 1,
                "permission_overwrites": [{"id": "g", "type": 0, "allow": "0", "deny": "1024"}]
            })),
        ];
        let list = build_channel_list("g", "bot", base, &["r1".to_owned()], channels);
        assert!(list[0].channel.can_post);
        assert!(!list[1].channel.can_post);
        assert_eq!(
            list[1].channel.missing_permissions,
            [
                NotificationPermission::ViewChannel,
                NotificationPermission::EmbedLinks
            ]
        );
    }

    #[test]
    fn hides_channels_the_viewer_cannot_see() {
        let bot = Permissions::from_bits(
            Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS,
        );
        let channels = vec![
            channel(serde_json::json!({"id": "10", "type": 0, "name": "general", "position": 0})),
            // 「staff」ロールだけが見られる (@everyone は閲覧禁止、Bot はメンバー上書きで許可)
            channel(serde_json::json!({
                "id": "11", "type": 0, "name": "staff", "position": 1,
                "permission_overwrites": [
                    {"id": "g", "type": 0, "allow": "0", "deny": "1024"},
                    {"id": "staff", "type": 0, "allow": "1024", "deny": "0"},
                    {"id": "bot", "type": 1, "allow": "1024", "deny": "0"}
                ]
            })),
        ];
        let list = build_channel_list("g", "bot", bot, &[], channels);
        let viewer = |roles: &[&str], permissions: u64| MemberAccess {
            guild: Arc::new(super::super::GuildSnapshot {
                editor_roles: vec![],
                mention_roles: vec![],
                id: "g".to_owned(),
                name: "guild".to_owned(),
                icon: None,
                owner_id: "owner".to_owned(),
                role_permissions: HashMap::new(),
            }),
            user_id: "member".to_owned(),
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
            permissions: Permissions::from_bits(permissions),
        };
        let visible = |viewer: &MemberAccess| -> Vec<String> {
            list.iter()
                .filter(|c| c.visible_to("g", viewer))
                .map(|c| c.channel.name.clone())
                .collect()
        };
        // 一般メンバーには staff が見えない (Bot には見えて投稿もできるが、列挙させない)
        assert_eq!(
            visible(&viewer(&[], Permissions::VIEW_CHANNEL)),
            ["general"]
        );
        assert!(list[1].channel.can_post);
        // staff ロールを持つ人と管理者には見える
        assert_eq!(
            visible(&viewer(&["staff"], Permissions::VIEW_CHANNEL)),
            ["general", "staff"]
        );
        assert_eq!(
            visible(&viewer(&[], Permissions::ADMINISTRATOR)),
            ["general", "staff"]
        );
    }

    /// 閲覧者の権限は extractor が渡した値ではなく、取り直したギルド情報から計算し直す
    #[tokio::test]
    async fn viewer_permissions_are_recomputed_from_the_refreshed_guild() {
        use actix_web::{App, HttpResponse, HttpServer, web};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = HttpServer::new(move || {
            App::new()
                .route(
                    "/users/@me",
                    web::get()
                        .to(|| async { HttpResponse::Ok().json(serde_json::json!({"id": "333"})) }),
                )
                .route(
                    "/guilds/111",
                    web::get().to(|| async {
                        // @everyone は何も見られない。Bot のロールは全権限
                        HttpResponse::Ok().json(serde_json::json!({
                            "id": "111", "name": "guild", "owner_id": "555",
                            "roles": [
                                {"id": "111", "name": "@everyone", "color": 0, "position": 0, "managed": false, "permissions": "0"},
                                {"id": "999", "name": "Bot", "color": 0, "position": 1, "managed": true, "permissions": "8"}
                            ]
                        }))
                    }),
                )
                .route(
                    "/guilds/111/members/{id}",
                    web::get().to(|id: web::Path<String>| async move {
                        let roles = if id.as_str() == "333" {
                            vec!["999"]
                        } else {
                            vec![]
                        };
                        HttpResponse::Ok().json(
                            serde_json::json!({"roles": roles, "user": {"username": id.as_str()}}),
                        )
                    }),
                )
                .route(
                    "/guilds/111/channels",
                    web::get().to(|| async {
                        HttpResponse::Ok().json(serde_json::json!([
                            {"id": "10", "type": 0, "name": "general", "position": 0}
                        ]))
                    }),
                )
        })
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        tokio::spawn(server);
        let client = DiscordClient::new("test", &format!("http://{address}")).unwrap();

        // extractor が (古いキャッシュから) 「チャンネルを見る」を持つと判断していた閲覧者。
        // 今のギルド情報では @everyone に権限が無いので、計算し直すと何も見えない
        let stale_viewer = MemberAccess {
            guild: Arc::new(super::super::GuildSnapshot {
                editor_roles: vec![],
                mention_roles: vec![],
                id: "111".to_owned(),
                name: "guild".to_owned(),
                icon: None,
                owner_id: "555".to_owned(),
                role_permissions: HashMap::from([("111".to_owned(), Permissions::VIEW_CHANNEL)]),
            }),
            user_id: "444".to_owned(),
            roles: vec![],
            permissions: Permissions::from_bits(Permissions::VIEW_CHANNEL),
        };
        assert!(
            client
                .guild_channels("111", &stale_viewer)
                .await
                .unwrap()
                .is_empty()
        );
        // オーナーは今の情報でも全権限なので見える (Bot の投稿可否も Bot のロールから出ている)
        let owner = MemberAccess {
            user_id: "555".to_owned(),
            ..stale_viewer.clone()
        };
        let list = client.guild_channels("111", &owner).await.unwrap();
        assert_eq!(list.len(), 1);
        assert!(list[0].can_post);
        handle.stop(true).await;
    }

    #[test]
    fn missing_permissions_serialize_in_snake_case() {
        for (name, _) in NotificationPermission::ALL {
            let json = serde_json::to_string(&name).unwrap();
            assert_eq!(json, format!("\"{}\"", name.as_str()));
        }
        for name in [
            EventChannelPermission::ViewChannel,
            EventChannelPermission::Connect,
            EventChannelPermission::CreateEvents,
            EventChannelPermission::ManageChannels,
            EventChannelPermission::MuteMembers,
            EventChannelPermission::MoveMembers,
        ] {
            let json = serde_json::to_string(&name).unwrap();
            assert_eq!(json, format!("\"{}\"", name.as_str()));
        }
    }

    #[test]
    fn event_channels_check_voice_and_stage_overwrites_for_bot_and_viewer() {
        let bot_base = Permissions::from_bits(
            Permissions::VIEW_CHANNEL | Permissions::CONNECT | Permissions::CREATE_EVENTS,
        );
        let channels = vec![
            channel(serde_json::json!({"id": "20", "type": 4, "name": "通話", "position": 0})),
            // ボイス: Bot OK、@everyone も OK
            channel(serde_json::json!({
                "id": "30", "type": 2, "name": "雑談", "position": 0, "parent_id": "20"
            })),
            // ボイス: @everyone の CREATE_EVENTS を拒否、Bot には OK
            channel(serde_json::json!({
                "id": "31", "type": 2, "name": "制限VC", "position": 1, "parent_id": "20",
                "permission_overwrites": [
                    {"id": "g", "type": 0, "allow": "0", "deny": Permissions::CREATE_EVENTS.to_string()},
                    {"id": "bot", "type": 1, "allow": Permissions::CREATE_EVENTS.to_string(), "deny": "0"}
                ]
            })),
            // ステージ: Bot にモデレーター権限が無い
            channel(serde_json::json!({
                "id": "32", "type": 13, "name": "発表会", "position": 2, "parent_id": "20"
            })),
            // 非表示 VC: @everyone に VIEW_CHANNEL 拒否 (一覧から除外されるべき)
            channel(serde_json::json!({
                "id": "33", "type": 2, "name": "スタッフVC", "position": 3, "parent_id": "20",
                "permission_overwrites": [
                    {"id": "g", "type": 0, "allow": "0", "deny": Permissions::VIEW_CHANNEL.to_string()},
                    {"id": "bot", "type": 1, "allow": Permissions::VIEW_CHANNEL.to_string(), "deny": "0"}
                ]
            })),
        ];
        let built = build_guild_channels("g", "bot", bot_base, &[], channels);
        let viewer = MemberAccess {
            guild: Arc::new(super::super::GuildSnapshot {
                editor_roles: vec![],
                mention_roles: vec![],
                id: "g".to_owned(),
                name: "guild".to_owned(),
                icon: None,
                owner_id: "owner".to_owned(),
                role_permissions: HashMap::new(),
            }),
            user_id: "member".to_owned(),
            roles: vec![],
            permissions: Permissions::from_bits(
                Permissions::VIEW_CHANNEL | Permissions::CONNECT | Permissions::CREATE_EVENTS,
            ),
        };
        let visible: Vec<EventChannel> = built
            .event
            .iter()
            .filter_map(|c| c.to_event_channel("g", &viewer))
            .collect();
        let names: Vec<&str> = visible.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["雑談", "制限VC", "発表会"]);

        assert!(visible[0].can_create_event);
        assert_eq!(visible[0].kind, EventChannelKind::Voice);

        assert!(!visible[1].can_create_event);
        assert!(visible[1].bot_missing_permissions.is_empty());
        assert_eq!(
            visible[1].user_missing_permissions,
            [EventChannelPermission::CreateEvents]
        );

        assert!(!visible[2].can_create_event);
        assert_eq!(visible[2].kind, EventChannelKind::Stage);
        assert_eq!(
            visible[2].bot_missing_permissions,
            [
                EventChannelPermission::ManageChannels,
                EventChannelPermission::MuteMembers,
                EventChannelPermission::MoveMembers,
            ]
        );
        assert_eq!(
            visible[2].user_missing_permissions,
            [
                EventChannelPermission::ManageChannels,
                EventChannelPermission::MuteMembers,
                EventChannelPermission::MoveMembers,
            ]
        );
    }
}
