//! Guild Scheduled Events API の呼び出し (#94)。
//!
//! 「Discord のイベントとしても作成する」を有効にした予定を、Bot トークンで
//! Discord のスケジュールイベントとして作成・変更・削除する。
//! チャンネルに紐付けない外部イベント (EXTERNAL) として作り、場所には
//! ギルドのダッシュボード URL を入れる。
//! <https://discord.com/developers/docs/resources/guild-scheduled-event>

use std::time::Duration;

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{
    DiscordClient, DiscordError, EventChannelKind, SendResponse, checked_id, discord_error_code,
};

/// ステージチャンネルのイベント。`channel_id` が必須で `entity_metadata` は `null`
const ENTITY_TYPE_STAGE_INSTANCE: u8 = 1;
/// ボイスチャンネルのイベント。`channel_id` が必須で `entity_metadata` は `null`
const ENTITY_TYPE_VOICE: u8 = 2;
/// チャンネルに紐付けない外部イベント。`scheduled_end_time` と `entity_metadata.location` が必須、`channel_id` は `null`
const ENTITY_TYPE_EXTERNAL: u8 = 3;
/// GUILD_ONLY。Discord は現状これ以外の値を受け付けない
const PRIVACY_LEVEL_GUILD_ONLY: u8 = 2;
const LOCATION_MAX_CHARS: usize = 100;
/// カバー画像 (data URI) を載せたリクエストのタイムアウト (#403)
const IMAGE_TIMEOUT: Duration = Duration::from_secs(30);
/// Discord API エラーコード: Unknown Channel (チャンネルが削除された・見えない)
const DISCORD_ERROR_UNKNOWN_CHANNEL: u64 = 10003;

/// Discord スケジュールイベントの開催場所種別 (#325)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiscordEventEntityType {
    External,
    Voice,
    Stage,
}

impl DiscordEventEntityType {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::External => "external",
            Self::Voice => "voice",
            Self::Stage => "stage",
        }
    }

    pub fn parse_db(s: &str) -> Option<Self> {
        match s {
            "external" => Some(Self::External),
            "voice" => Some(Self::Voice),
            "stage" => Some(Self::Stage),
            _ => None,
        }
    }

    pub const fn from_channel_kind(kind: EventChannelKind) -> Self {
        match kind {
            EventChannelKind::Voice => Self::Voice,
            EventChannelKind::Stage => Self::Stage,
        }
    }

    pub const fn to_discord_u8(self) -> u8 {
        match self {
            Self::Stage => ENTITY_TYPE_STAGE_INSTANCE,
            Self::Voice => ENTITY_TYPE_VOICE,
            Self::External => ENTITY_TYPE_EXTERNAL,
        }
    }
}

/// スケジュールイベントの開催先 (#325)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScheduledEventTarget<'a> {
    External { location: Option<&'a str> },
    Voice { channel_id: &'a str },
    Stage { channel_id: &'a str },
}

impl<'a> ScheduledEventTarget<'a> {
    pub const fn entity_type(&self) -> DiscordEventEntityType {
        match self {
            Self::External { .. } => DiscordEventEntityType::External,
            Self::Voice { .. } => DiscordEventEntityType::Voice,
            Self::Stage { .. } => DiscordEventEntityType::Stage,
        }
    }

    pub const fn channel_id(&self) -> Option<&'a str> {
        match self {
            Self::External { .. } => None,
            Self::Voice { channel_id } | Self::Stage { channel_id } => Some(channel_id),
        }
    }

    pub fn from_stored(
        entity_type: Option<DiscordEventEntityType>,
        channel_id: Option<&'a str>,
        location: Option<&'a str>,
    ) -> Self {
        match (entity_type, channel_id) {
            (Some(DiscordEventEntityType::Voice), Some(channel_id)) => Self::Voice { channel_id },
            (Some(DiscordEventEntityType::Stage), Some(channel_id)) => Self::Stage { channel_id },
            _ => Self::External { location },
        }
    }
}

/// スケジュールイベントの作成・変更リクエストのボディ。
/// 変更 (PATCH) でも全フィールドを送る (説明の消去や EXTERNAL ↔ VOICE / STAGE の切替では
/// `description: null` / `channel_id: null` / `entity_metadata: null` を明示する必要があるため、
/// `None` でもフィールドを省略しない)
#[derive(Debug, PartialEq, Serialize)]
pub struct ScheduledEventPayload {
    name: String,
    description: Option<String>,
    scheduled_start_time: String,
    scheduled_end_time: String,
    privacy_level: u8,
    entity_type: u8,
    channel_id: Option<String>,
    entity_metadata: Option<EntityMetadata>,
    /// カバー画像 (#403)。他のフィールドと違い、`None` ならキーごと省く
    /// (PATCH で省けば Discord 側の画像はそのまま。`Some(None)` は `null` を送って外す)
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<Option<String>>,
}

#[derive(Debug, PartialEq, Serialize)]
struct EntityMetadata {
    location: String,
}

impl ScheduledEventPayload {
    /// 予定の値から Discord へ送るボディを組み立てる。
    /// `site_base_url` は web の公開 URL (末尾スラッシュなし。staging では staging のドメイン)。
    ///
    /// 日時はアプリの慣習 (タイムゾーンなしの JST) から `+09:00` 付きの ISO 8601 に変換する。
    /// 終日予定は DB 上「`start_at` = 開始日 0:00、`end_at` = 終了日 (期間に含む) の 0:00」なので、
    /// Discord の終了時刻 (排他的) には `end_at` の翌日 0:00 を渡す
    /// (翌日が無い終了日は `validate_discord_flag` が事前に弾いている)
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        site_base_url: &str,
        guild_id: &str,
        name: &str,
        description: Option<&str>,
        is_all_day: bool,
        start_at: NaiveDateTime,
        end_at: NaiveDateTime,
        target: ScheduledEventTarget<'_>,
    ) -> Self {
        let (start, end) = if is_all_day {
            let midnight = |d: chrono::NaiveDate| d.and_hms_opt(0, 0, 0).expect("valid time");
            (
                midnight(start_at.date()),
                midnight(
                    end_at
                        .date()
                        .succ_opt()
                        .expect("checked by validate_discord_flag"),
                ),
            )
        } else {
            (start_at, end_at)
        };
        let (entity_type, channel_id, entity_metadata) = match target {
            ScheduledEventTarget::External { location } => (
                ENTITY_TYPE_EXTERNAL,
                None,
                Some(EntityMetadata {
                    location: location
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(|value| value.chars().take(LOCATION_MAX_CHARS).collect())
                        .unwrap_or_else(|| format!("{site_base_url}/dashboard/{guild_id}")),
                }),
            ),
            ScheduledEventTarget::Voice { channel_id } => {
                (ENTITY_TYPE_VOICE, Some(channel_id.to_owned()), None)
            }
            ScheduledEventTarget::Stage { channel_id } => (
                ENTITY_TYPE_STAGE_INSTANCE,
                Some(channel_id.to_owned()),
                None,
            ),
        };
        Self {
            name: name.to_owned(),
            // Discord は説明を送るなら 1 文字以上でないと 400 にする。予定側は空の説明を
            // 許しているので (web は空欄を null にするが、API を直接叩けば空文字が来る)、
            // 中身が無ければ「説明なし」に揃える
            description: description
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(str::to_owned),
            scheduled_start_time: to_iso8601_jst(start),
            scheduled_end_time: to_iso8601_jst(end),
            privacy_level: PRIVACY_LEVEL_GUILD_ONLY,
            entity_type,
            channel_id,
            entity_metadata,
            image: None,
        }
    }

    /// カバー画像 (`data:<type>;base64,...`) を付ける (#403)
    pub fn with_image(mut self, image: Option<String>) -> Self {
        self.image = image.map(Some);
        self
    }

    fn has_image(&self) -> bool {
        matches!(self.image, Some(Some(_)))
    }

    fn timeout(&self) -> Option<Duration> {
        self.has_image().then_some(IMAGE_TIMEOUT)
    }

    fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("payload is serializable")
    }
}

/// タイムゾーンなしの JST を `+09:00` 付きの ISO 8601 にする
fn to_iso8601_jst(t: NaiveDateTime) -> String {
    format!("{}+09:00", t.format("%Y-%m-%dT%H:%M:%S"))
}

/// 作成・変更のレスポンスのうち使う部分
#[derive(Deserialize)]
struct ScheduledEventResponse {
    id: String,
}

impl DiscordClient {
    /// スケジュールイベントを作成し、その ID を返す
    pub async fn create_scheduled_event(
        &self,
        guild_id: &str,
        payload: &ScheduledEventPayload,
    ) -> Result<String, DiscordError> {
        let sent = self
            .send_with_timeout_detailed(
                reqwest::Method::POST,
                &format!("/guilds/{}/scheduled-events", checked_id(guild_id)?),
                Some(&payload.to_json()),
                payload.timeout(),
            )
            .await;
        self.invalidate_on_forbidden(guild_id, &sent).await;
        let text = match sent? {
            SendResponse::Ok(text) => text,
            SendResponse::NotFound(body)
                if discord_error_code(&body) == Some(DISCORD_ERROR_UNKNOWN_CHANNEL) =>
            {
                // 指定されたチャンネルが削除された・Bot から見えなくなった (#325)。
                // ギルド退出とは区別し、チャンネルキャッシュだけ捨てて利用者に理由を返す
                self.channels.invalidate(guild_id).await;
                return Err(DiscordError::UnknownChannel);
            }
            SendResponse::NotFound(_) => {
                // 作成先のギルドが無い = Bot が退出・追放されている (#122)。
                // 権限のキャッシュが「参加中」のままだと同じ失敗を繰り返すので捨てておく
                // (次の取得で Bot 未参加になり、チェックボックスは案内つきで無効になる)
                self.invalidate_guild_permissions(guild_id).await;
                return Err(DiscordError::GuildGone);
            }
        };
        let created: ScheduledEventResponse = serde_json::from_str(&text)
            .map_err(|_| DiscordError::Unexpected("unexpected scheduled event response"))?;
        Ok(created.id)
    }

    /// スケジュールイベントを変更する。Discord 側で既に削除されていたら `Ok(false)`
    pub async fn modify_scheduled_event(
        &self,
        guild_id: &str,
        scheduled_event_id: &str,
        payload: &ScheduledEventPayload,
    ) -> Result<bool, DiscordError> {
        let sent = self
            .send_with_timeout_detailed(
                reqwest::Method::PATCH,
                &format!(
                    "/guilds/{}/scheduled-events/{}",
                    checked_id(guild_id)?,
                    checked_id(scheduled_event_id)?
                ),
                Some(&payload.to_json()),
                None,
            )
            .await;
        self.invalidate_on_forbidden(guild_id, &sent).await;
        match sent? {
            SendResponse::Ok(_) => Ok(true),
            SendResponse::NotFound(body)
                if discord_error_code(&body) == Some(DISCORD_ERROR_UNKNOWN_CHANNEL) =>
            {
                self.channels.invalidate(guild_id).await;
                Err(DiscordError::UnknownChannel)
            }
            SendResponse::NotFound(_) => Ok(false),
        }
    }

    /// スケジュールイベントのカバー画像だけを変える (#403)。`None` で外す。
    /// Discord 側で既に削除されていたら `Ok(false)`
    pub async fn set_scheduled_event_image(
        &self,
        guild_id: &str,
        scheduled_event_id: &str,
        image: Option<&str>,
    ) -> Result<bool, DiscordError> {
        let sent = self
            .send_with_timeout(
                reqwest::Method::PATCH,
                &format!(
                    "/guilds/{}/scheduled-events/{}",
                    checked_id(guild_id)?,
                    checked_id(scheduled_event_id)?
                ),
                Some(&serde_json::json!({ "image": image })),
                image.map(|_| IMAGE_TIMEOUT),
            )
            .await;
        self.invalidate_on_forbidden(guild_id, &sent).await;
        Ok(sent?.is_some())
    }

    /// スケジュールイベントを削除する。Discord 側で既に削除されていたら `Ok(false)`。
    ///
    /// 404 だったときは権限キャッシュも捨てる (#122)。イベントが既に消えているだけのことも多いが、
    /// **Bot が退出してギルドごと見えない**場合も同じ 404 で返る (Discord のエラーコードは
    /// [`DiscordClient::send`] が 404 を `Ok(None)` に畳む時点で失われる)。
    /// 削除はベストエフォートでこの先の処理が無いので、ここで捨てておかないと
    /// キャッシュ上の「参加中・権限あり」が最大 5 分残り、次の連携も同じように失敗する。
    /// 捨てても余分な問い合わせは次に権限が要るときの 1 回だけで済む
    pub async fn delete_scheduled_event(
        &self,
        guild_id: &str,
        scheduled_event_id: &str,
    ) -> Result<bool, DiscordError> {
        let sent = self
            .send(
                reqwest::Method::DELETE,
                &format!(
                    "/guilds/{}/scheduled-events/{}",
                    checked_id(guild_id)?,
                    checked_id(scheduled_event_id)?
                ),
                None,
            )
            .await;
        self.invalidate_on_forbidden(guild_id, &sent).await;
        let deleted = sent?.is_some();
        if !deleted {
            self.invalidate_guild_permissions(guild_id).await;
        }
        Ok(deleted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ScheduledEventPayload {
        ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "定例",
            None,
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:30:00".parse().unwrap(),
            ScheduledEventTarget::External { location: None },
        )
    }

    #[test]
    fn image_is_omitted_unless_set() {
        // PATCH で画像のキーを省けば Discord 側のカバーはそのまま (#403)。説明と違い null にはしない
        let json = sample().to_json();
        assert!(json.get("image").is_none(), "{json}");
        assert!(sample().timeout().is_none());
        assert!(sample().with_image(None).to_json().get("image").is_none());

        let with_image = sample().with_image(Some("data:image/png;base64,AAAA".into()));
        assert_eq!(
            with_image.to_json()["image"],
            serde_json::json!("data:image/png;base64,AAAA")
        );
        assert_eq!(with_image.timeout(), Some(IMAGE_TIMEOUT));
    }

    #[test]
    fn timed_event_gets_jst_offset() {
        let p = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "定例",
            Some("説明"),
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:30:00".parse().unwrap(),
            ScheduledEventTarget::External { location: None },
        );
        assert_eq!(p.scheduled_start_time, "2026-08-22T10:00:00+09:00");
        assert_eq!(p.scheduled_end_time, "2026-08-22T11:30:00+09:00");
        assert_eq!(p.description.as_deref(), Some("説明"));
        assert_eq!(
            p.entity_metadata.as_ref().unwrap().location,
            "https://discalendar.app/dashboard/123"
        );
        assert_eq!(p.channel_id, None);
    }

    #[test]
    fn blank_description_is_sent_as_none() {
        // 予定側は空の説明を許すが、Discord は説明を送るなら 1 文字以上を要求する。
        // 空文字や空白だけの説明で 400 にならないよう「説明なし」に揃える
        for description in ["", "   ", " \n "] {
            let p = ScheduledEventPayload::new(
                "https://discalendar.app",
                "123",
                "定例",
                Some(description),
                false,
                "2026-08-22T10:00:00".parse().unwrap(),
                "2026-08-22T11:30:00".parse().unwrap(),
                ScheduledEventTarget::External { location: None },
            );
            assert_eq!(p.description, None, "{description:?}");
        }
        // 前後の空白は落とすが、中身があればそのまま送る
        let p = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "定例",
            Some("  メモ  "),
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:30:00".parse().unwrap(),
            ScheduledEventTarget::External { location: None },
        );
        assert_eq!(p.description.as_deref(), Some("メモ"));
    }

    #[test]
    fn all_day_event_ends_at_next_midnight() {
        // 8/22〜8/23 の 2 日間の終日予定 (end_at は期間に含む 8/23 の 0:00)
        let p = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "合宿",
            None,
            true,
            "2026-08-22T00:00:00".parse().unwrap(),
            "2026-08-23T00:00:00".parse().unwrap(),
            ScheduledEventTarget::External { location: None },
        );
        assert_eq!(p.scheduled_start_time, "2026-08-22T00:00:00+09:00");
        // 排他的な終了時刻なので 8/24 の 0:00
        assert_eq!(p.scheduled_end_time, "2026-08-24T00:00:00+09:00");
    }

    #[test]
    fn all_day_event_ignores_stored_time_of_day() {
        // 時刻が 0:00 でない終日予定でも日付だけを見る (Bot の /create 由来の揺れへの保険)
        let p = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "祭り",
            None,
            true,
            "2026-08-22T09:30:00".parse().unwrap(),
            "2026-08-22T18:00:00".parse().unwrap(),
            ScheduledEventTarget::External { location: None },
        );
        assert_eq!(p.scheduled_start_time, "2026-08-22T00:00:00+09:00");
        assert_eq!(p.scheduled_end_time, "2026-08-23T00:00:00+09:00");
    }

    #[test]
    fn description_none_is_serialized_as_null() {
        let p = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "会議",
            None,
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:00:00".parse().unwrap(),
            ScheduledEventTarget::External { location: None },
        );
        let json = p.to_json();
        // PATCH で説明を消せるように、None でもフィールド自体は送る
        assert!(json.get("description").is_some_and(|v| v.is_null()));
        assert!(json.get("channel_id").is_some_and(|v| v.is_null()));
        assert_eq!(json["privacy_level"], 2);
        assert_eq!(json["entity_type"], 3);
    }

    #[test]
    fn uses_location_and_truncates_it_to_discord_limit() {
        let location = "場".repeat(101);
        let p = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "会議",
            None,
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:00:00".parse().unwrap(),
            ScheduledEventTarget::External {
                location: Some(&location),
            },
        );
        assert_eq!(
            p.entity_metadata.as_ref().unwrap().location.chars().count(),
            100
        );
    }

    #[test]
    fn voice_and_stage_payloads_send_channel_id_and_null_metadata() {
        let voice = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "通話",
            None,
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:00:00".parse().unwrap(),
            ScheduledEventTarget::Voice {
                channel_id: "400000000000000004",
            },
        )
        .to_json();
        assert_eq!(voice["entity_type"], 2);
        assert_eq!(voice["channel_id"], "400000000000000004");
        assert!(voice.get("entity_metadata").is_some_and(|v| v.is_null()));

        let stage = ScheduledEventPayload::new(
            "https://discalendar.app",
            "123",
            "発表会",
            None,
            false,
            "2026-08-22T10:00:00".parse().unwrap(),
            "2026-08-22T11:00:00".parse().unwrap(),
            ScheduledEventTarget::Stage {
                channel_id: "400000000000000005",
            },
        )
        .to_json();
        assert_eq!(stage["entity_type"], 1);
        assert_eq!(stage["channel_id"], "400000000000000005");
        assert!(stage.get("entity_metadata").is_some_and(|v| v.is_null()));
    }
}
