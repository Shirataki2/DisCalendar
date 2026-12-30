use chrono::{Duration, NaiveDateTime};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{PgExecutor, PgPool};
use utoipa::ToSchema;

use super::{
    like_pattern,
    notification_mentions::{self, NotificationMention},
    notifications::{NOTIFICATION_NUM_MAX, NOTIFICATION_NUM_MIN, Notification},
};
use crate::{
    discord::{DiscordEventEntityType, is_snowflake},
    error::ApiError,
    recurrence::{LOOKAHEAD_DAYS, LOOKBACK_DAYS},
};

/// タイトルの最大文字数 (旧 Web のフォームと同じ)
pub const NAME_MAX_CHARS: usize = 32;
pub const DESCRIPTION_MAX_CHARS: usize = 1000;
pub const LOCATION_MAX_CHARS: usize = 200;
pub const NOTIFICATIONS_MAX: usize = 10;
/// 予定検索 (#488) のキーワードの最大文字数 (Bot の `/search` と同じ)
pub const SEARCH_KEYWORD_MAX_CHARS: usize = 100;
/// 予定検索 (#488) が返す件数の上限 (Bot の `/search` と同じ)
pub const SEARCH_LIMIT: i64 = 100;

/// `events` テーブルの行
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct EventRow {
    pub id: i32,
    pub guild_id: String,
    pub name: String,
    pub description: Option<String>,
    pub location: Option<String>,
    /// DB に入っている JSONB そのまま (`Notification::decode_all` で読む)
    pub notifications: Value,
    pub notification_mentions: Value,
    pub color: String,
    pub is_all_day: bool,
    pub start_at: NaiveDateTime,
    pub end_at: NaiveDateTime,
    pub created_at: NaiveDateTime,
    pub created_by: Option<String>,
    pub updated_by: Option<String>,
    pub updated_at: Option<NaiveDateTime>,
    /// 連携している Discord スケジュールイベントの ID (`event_discord_links`、#94)。未連携なら `None`
    pub discord_scheduled_event_id: Option<String>,
    /// 連携している Discord スケジュールイベントの種別 (`external` / `voice` / `stage`、#325)。未連携なら `None`
    pub discord_scheduled_event_entity_type: Option<String>,
    /// 連携している Discord スケジュールイベントの開催チャンネル ID (#325)。外部イベントまたは未連携なら `None`
    pub discord_scheduled_event_channel_id: Option<String>,
}

impl EventRow {
    pub fn discord_entity_type(&self) -> Option<DiscordEventEntityType> {
        self.discord_scheduled_event_entity_type
            .as_deref()
            .and_then(DiscordEventEntityType::parse_db)
            .or_else(|| {
                self.discord_scheduled_event_id
                    .as_ref()
                    .map(|_| DiscordEventEntityType::External)
            })
    }
}

/// API レスポンスの予定。日時はタイムゾーンなしの JST (`YYYY-MM-DDTHH:MM:SS`)
#[derive(Debug, Serialize, ToSchema)]
pub struct Event {
    #[schema(value_type = Option<Object>)]
    pub recurrence: Option<crate::recurring_events::Info>,
    #[schema(example = 1)]
    pub id: i32,
    #[schema(example = "782502586817314816")]
    pub guild_id: String,
    #[schema(example = "定例ミーティング")]
    pub name: String,
    pub description: Option<String>,
    pub location: Option<String>,
    pub notifications: Vec<Notification>,
    pub notification_mentions: Vec<NotificationMention>,
    #[schema(example = "#2196F3")]
    pub color: String,
    pub is_all_day: bool,
    #[schema(example = "2026-08-22T10:00:00")]
    pub start_at: NaiveDateTime,
    #[schema(example = "2026-08-22T11:00:00")]
    pub end_at: NaiveDateTime,
    pub created_at: NaiveDateTime,
    pub created_by: Option<String>,
    pub updated_by: Option<String>,
    pub updated_at: Option<NaiveDateTime>,
    /// 連携している Discord スケジュールイベントの ID。未連携なら `null`
    #[schema(example = "1024667289529835550")]
    pub discord_scheduled_event_id: Option<String>,
    /// 連携している Discord スケジュールイベントの開催場所種別 (`external` / `voice` / `stage`、#325)。未連携なら `null`
    pub discord_scheduled_event_entity_type: Option<DiscordEventEntityType>,
    /// 連携している Discord スケジュールイベントの開催チャンネル ID (#325)。外部イベントまたは未連携なら `null`
    #[schema(example = "782502586817314821")]
    pub discord_scheduled_event_channel_id: Option<String>,
}

impl From<EventRow> for Event {
    fn from(row: EventRow) -> Self {
        let discord_scheduled_event_entity_type = row.discord_entity_type();
        Self {
            recurrence: None,
            id: row.id,
            guild_id: row.guild_id,
            name: row.name,
            description: row.description,
            location: row.location,
            notifications: Notification::decode_all(&row.notifications),
            notification_mentions: serde_json::from_value(row.notification_mentions)
                .unwrap_or_default(),
            color: row.color,
            is_all_day: row.is_all_day,
            start_at: row.start_at,
            end_at: row.end_at,
            created_at: row.created_at,
            created_by: row.created_by,
            updated_by: row.updated_by,
            updated_at: row.updated_at,
            discord_scheduled_event_id: row.discord_scheduled_event_id,
            discord_scheduled_event_entity_type,
            discord_scheduled_event_channel_id: row.discord_scheduled_event_channel_id,
        }
    }
}

/// JSON でキー省略 (`None`) と明示的な `null` (`Some(None)`) を区別するデシリアライザ
pub(crate) fn deserialize_optional_nullable_string<'de, D>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer).map(Some)
}

/// 予定の作成・更新リクエスト
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct EventInput {
    /// 省略は既存条件を維持、frequency=noneは明示的な解除。
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    #[serde(rename = "recurrence_rule")]
    pub recurrence: Option<crate::recurrence::Rule>,
    #[serde(default)]
    pub scope: crate::recurring::ChangeScope,
    #[serde(default)]
    pub expected_series_version: Option<i32>,
    #[schema(example = "定例ミーティング", max_length = 32)]
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    #[schema(max_length = 200)]
    pub location: Option<String>,
    #[serde(default)]
    pub notifications: Vec<Notification>,
    /// 省略時は作成では空、更新では現在の指定を保持する。
    #[serde(default)]
    pub notification_mentions: Option<Vec<NotificationMention>>,
    /// `#RRGGBB`
    #[schema(example = "#2196F3")]
    pub color: String,
    #[serde(default)]
    pub is_all_day: bool,
    /// タイムゾーンなしの JST
    #[schema(example = "2026-08-22T10:00:00")]
    pub start_at: NaiveDateTime,
    #[schema(example = "2026-08-22T11:00:00")]
    pub end_at: NaiveDateTime,
    /// Discord のスケジュールイベントとしても作成・同期するか (#94)。
    /// 通常 API (web のダイアログ) だけが見るフラグで、管理コンソールのルートでは無視される。
    /// 省略時 (`None`) は、作成では「作らない」、更新では「現在の連携状態を保持」として扱う
    /// (このフラグを知らない古いクライアントからの更新で、既存の連携が意図せず外れないため)
    #[serde(default)]
    pub discord_scheduled_event: Option<bool>,
    /// Discord スケジュールイベントの開催チャンネル ID (ボイス / ステージ、#325)。
    /// `None` (省略) は作成時は外部イベント、更新時は現在の設定を維持。
    /// `Some(None)` (明示 `null`) は外部イベント (場所を入力) を指定。
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_optional_nullable_string"
    )]
    #[schema(value_type = Option<String>)]
    pub discord_scheduled_event_channel_id: Option<Option<String>>,
}

impl EventInput {
    /// 省略時を補完した実効チャンネル ID (連携 OFF のときは呼び出し側で `None` として扱う)
    pub fn resolved_discord_channel_id<'a>(&'a self, existing: Option<&'a str>) -> Option<&'a str> {
        match &self.discord_scheduled_event_channel_id {
            None => existing,
            Some(None) => None,
            Some(Some(id)) => Some(id.as_str()),
        }
    }
    pub fn normalized_location(&self) -> Option<&str> {
        self.location
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    /// 作成時の検証。通知の `num` も値域 (`NOTIFICATION_NUM_MIN`〜`NOTIFICATION_NUM_MAX`) で検証する
    pub fn validate(&self) -> Result<(), ApiError> {
        self.validate_update(&Value::Null)
    }

    /// 更新時の検証。`previous` は変更前の予定の `notifications` (DB の JSONB そのまま)。
    ///
    /// 旧実装は通知を検証せずに保存していたので、値域外の `num` (0 分前、巨大な値など) が残っている
    /// 予定がある (#46)。web のドラッグ移動は既存の通知をそのまま送り直すため、変更前と同じ通知
    /// (`num` と `unit` が同じ) は値域外でも通し、新しく足された値域外の通知だけを弾く
    pub fn validate_update(&self, previous: &Value) -> Result<(), ApiError> {
        crate::recurring::validate(self)?;
        if self.name.trim().is_empty() {
            return Err(ApiError::BadRequest("name is required".into()));
        }
        if self.name.chars().count() > NAME_MAX_CHARS {
            return Err(ApiError::BadRequest(format!(
                "name must be at most {NAME_MAX_CHARS} characters"
            )));
        }
        if let Some(description) = &self.description
            && description.chars().count() > DESCRIPTION_MAX_CHARS
        {
            return Err(ApiError::BadRequest(format!(
                "description must be at most {DESCRIPTION_MAX_CHARS} characters"
            )));
        }
        if let Some(location) = self.normalized_location() {
            if location.chars().count() > LOCATION_MAX_CHARS {
                return Err(ApiError::BadRequest(format!(
                    "location must be at most {LOCATION_MAX_CHARS} characters"
                )));
            }
            if let Some((scheme, rest)) = location.split_once(':')
                && !rest.chars().next().is_some_and(char::is_whitespace)
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                && scheme
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic())
            {
                let url = url::Url::parse(location)
                    .map_err(|_| ApiError::BadRequest("location URL is invalid".into()))?;
                if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                    return Err(ApiError::BadRequest(
                        "location URL must use http or https".into(),
                    ));
                }
            }
        }
        if !is_hex_color(&self.color) {
            return Err(ApiError::BadRequest(
                "color must be in #RRGGBB format".into(),
            ));
        }
        if self.end_at < self.start_at {
            return Err(ApiError::BadRequest(
                "end_at must not be before start_at".into(),
            ));
        }
        if self.notifications.len() > NOTIFICATIONS_MAX {
            return Err(ApiError::BadRequest(format!(
                "at most {NOTIFICATIONS_MAX} notifications are allowed"
            )));
        }
        // 同じ値域外の通知を複製して増やせないよう、変更前にあった件数までに限る
        let kept = Notification::decode_all(previous);
        let count =
            |list: &[Notification], n: &Notification| list.iter().filter(|m| *m == n).count();
        if self.notifications.iter().any(|n| {
            !(NOTIFICATION_NUM_MIN..=NOTIFICATION_NUM_MAX).contains(&n.num)
                && count(&self.notifications, n) > count(&kept, n)
        }) {
            return Err(ApiError::BadRequest(format!(
                "notifications: num must be between {NOTIFICATION_NUM_MIN} and {NOTIFICATION_NUM_MAX}"
            )));
        }
        if let Some(mentions) = &self.notification_mentions {
            notification_mentions::validate(mentions)?;
        }
        Ok(())
    }
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/// 通常 API 用: 「Discord のイベントとしても作成する」を有効にできるかの検証 (#94)。
/// Discord は開始時刻が未来のイベントしか作れないため、過去 (現在を含む) 開始でフラグ有効は拒否する。
/// また Discord の外部イベントは終了が開始より後である必要があるため、時刻指定の予定では
/// 通常の検証が許している「同時刻」も拒否する (終日予定は終了に +1 日するので同時刻でよい)。
/// web 側も同じ条件でチェックボックスを制御する。管理コンソールはフラグを無視するのでこの検証を通さない。
/// `discord_scheduled_event` は省略時の解決を済ませた実効値 (呼び出し側が更新では現在の連携状態で補う)
pub fn validate_discord_flag(
    input: &EventInput,
    discord_scheduled_event: bool,
    now: NaiveDateTime,
) -> Result<(), ApiError> {
    if !discord_scheduled_event {
        if matches!(input.discord_scheduled_event_channel_id, Some(Some(_))) {
            return Err(ApiError::BadRequest(
                "discord_scheduled_event_channel_id requires discord_scheduled_event to be true"
                    .into(),
            ));
        }
        return Ok(());
    }
    if let Some(Some(channel_id)) = &input.discord_scheduled_event_channel_id
        && !is_snowflake(channel_id)
    {
        return Err(ApiError::BadRequest(
            "discord_scheduled_event_channel_id must be a valid Discord channel ID".into(),
        ));
    }
    // Discord へ実際に送る開始時刻で判定する。終日予定は時刻を切り捨てた開始日の 0:00 を
    // 送るので (`ScheduledEventPayload::new`)、未正規化の `start_at` で見ると、
    // 時刻付きの終日予定 (API を直接叩いた場合) がここを通ってから Discord に弾かれてしまう
    let start_at = if input.is_all_day {
        input
            .start_at
            .date()
            .and_hms_opt(0, 0, 0)
            .expect("midnight is always valid")
    } else {
        input.start_at
    };
    if start_at <= now {
        return Err(ApiError::BadRequest(
            "start_at must be in the future to create a Discord scheduled event".into(),
        ));
    }
    if !input.is_all_day && input.end_at <= input.start_at {
        return Err(ApiError::BadRequest(
            "end_at must be after start_at to create a Discord scheduled event".into(),
        ));
    }
    // 終日予定は Discord の終了時刻に「終了日の翌日 0:00」を渡すので、翌日が表現できない
    // 終了日 (chrono の上限ぎりぎり) は弾く (通しても Discord が受け付けないうえ、
    // 変換 (`ScheduledEventPayload::new`) が panic してしまう)
    if input.is_all_day && input.end_at.date().succ_opt().is_none() {
        return Err(ApiError::BadRequest(
            "end_at is too far in the future for a Discord scheduled event".into(),
        ));
    }
    Ok(())
}

/// ギルドに予定が 1 件でもあるか (#377。予定がまだ無いサーバーで最初の予定作りを案内する判定)。
///
/// 単発の予定と繰り返しのシリーズのどちらかがあれば true。ゴミ箱の予定も数える
/// (作ったことがあるサーバーに「最初の予定を作る」を出し直さないため。完全削除したものは数えられない)
pub async fn guild_has_events(pool: &PgPool, guild_id: &str) -> sqlx::Result<bool> {
    let exists = sqlx::query_scalar!(
        r#"
        SELECT EXISTS (SELECT 1 FROM events WHERE guild_id = $1)
            OR EXISTS (SELECT 1 FROM event_series WHERE guild_id = $1) AS "exists!"
        "#,
        guild_id,
    )
    .fetch_one(pool)
    .await?;
    Ok(exists)
}

/// 期間 `[start, end)` に重なる予定 (途中から始まっている複数日の予定も含む)
pub async fn list_between(
    pool: &PgPool,
    guild_id: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> sqlx::Result<Vec<EventRow>> {
    sqlx::query_as!(
        EventRow,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day,
               e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.scheduled_event_id AS "discord_scheduled_event_id?",
               l.entity_type AS "discord_scheduled_event_entity_type?",
               l.channel_id AS "discord_scheduled_event_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL AND e.start_at < $3 AND e.end_at >= $2
        ORDER BY e.start_at, e.id
        "#,
        guild_id,
        start,
        end
    )
    .fetch_all(pool)
    .await
}

/// 予定検索 (#488) の範囲。判定は Bot の `/search` と同じく開始日時で分ける
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum SearchScope {
    /// これから始まる予定
    #[default]
    Future,
    /// すでに始まった予定
    Past,
    All,
}

/// タイトル・説明・場所のいずれかにキーワードを含む予定 (大文字・小文字を区別しない部分一致、#488)。
/// 過去は新しい順、それ以外は開始日時順で、最大 `limit` 件。
///
/// 繰り返し予定は、過去 [`LOOKBACK_DAYS`] 日〜未来 [`LOOKAHEAD_DAYS`] 日の回だけを対象にする。
/// その外の回は「誰かがその月を開いたことがあるか」で行の有無が変わり、結果が安定しないため (Bot と同じ)
pub async fn search(
    pool: &PgPool,
    guild_id: &str,
    keyword: &str,
    scope: SearchScope,
    now: NaiveDateTime,
    limit: i64,
) -> sqlx::Result<Vec<EventRow>> {
    let from = (scope == SearchScope::Future).then_some(now);
    let until = (scope == SearchScope::Past).then_some(now);
    sqlx::query_as!(
        EventRow,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day,
               e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.scheduled_event_id AS "discord_scheduled_event_id?",
               l.entity_type AS "discord_scheduled_event_entity_type?",
               l.channel_id AS "discord_scheduled_event_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL
          AND (e.name ILIKE $2 ESCAPE '\' OR e.description ILIKE $2 ESCAPE '\' OR e.location ILIKE $2 ESCAPE '\')
          AND ($3::timestamp IS NULL OR e.start_at >= $3)
          AND ($4::timestamp IS NULL OR e.start_at <= $4)
          AND (e.series_id IS NULL OR (e.end_at >= $5 AND e.start_at < $6))
        ORDER BY CASE WHEN $7 THEN e.start_at END DESC, CASE WHEN $7 THEN e.id END DESC, e.start_at, e.id
        LIMIT $8
        "#,
        guild_id,
        like_pattern(keyword),
        from,
        until,
        now - Duration::days(LOOKBACK_DAYS),
        now + Duration::days(LOOKAHEAD_DAYS),
        scope == SearchScope::Past,
        limit
    )
    .fetch_all(pool)
    .await
}

/// 複数ギルドの、期間 `[start, end)` に重なる予定 (横断カレンダー #98)。
/// `guild_ids` の認可 (Bot 参加済み かつ 呼び出したユーザーがメンバー) は呼び出し側が済ませていること。
/// 並びは [`list_between`] と同じ (開始日時 → id) で、ギルドではまとめない
pub async fn list_between_guilds(
    pool: &PgPool,
    guild_ids: &[String],
    start: NaiveDateTime,
    end: NaiveDateTime,
) -> sqlx::Result<Vec<EventRow>> {
    sqlx::query_as!(
        EventRow,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day,
               e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.scheduled_event_id AS "discord_scheduled_event_id?",
               l.entity_type AS "discord_scheduled_event_entity_type?",
               l.channel_id AS "discord_scheduled_event_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = ANY($1) AND e.deleted_at IS NULL AND e.start_at < $3 AND e.end_at >= $2
        ORDER BY e.start_at, e.id
        "#,
        guild_ids,
        start,
        end
    )
    .fetch_all(pool)
    .await
}

/// iCal フィード (#95) 用: `since` 以降に終わる (または続いている) 予定をすべて返す。
/// 上限は設けない。呼び出し側が「今から 1 年前」を渡すので、行数はギルドの 1 年分 + 未来の予定に収まる。
/// 終日予定の `end_at` は「終了日の 0:00」で、実際にはその翌日 0:00 まで続くので、下限の判定も 1 日ずらす
/// (時刻指定の予定と同じ「実際の終了時刻 >= since」になる)。
/// 認可 (トークンの照合) は呼び出し側が済ませていること
pub async fn list_for_feed(
    pool: &PgPool,
    guild_id: &str,
    since: NaiveDateTime,
) -> sqlx::Result<Vec<EventRow>> {
    sqlx::query_as!(
        EventRow,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day,
               e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.scheduled_event_id AS "discord_scheduled_event_id?",
               l.entity_type AS "discord_scheduled_event_entity_type?",
               l.channel_id AS "discord_scheduled_event_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.guild_id = $1 AND e.deleted_at IS NULL
          AND (e.series_id IS NULL OR e.start_at < $2::timestamp + INTERVAL '1095 days')
          AND e.end_at >= $2::timestamp - CASE WHEN e.is_all_day THEN INTERVAL '1 day' ELSE INTERVAL '0 days' END
        ORDER BY e.start_at, e.id
        "#,
        guild_id,
        since
    )
    .fetch_all(pool)
    .await
}

/// プロフィール取得を、このギルドの予定に記録された操作者だけに限定する。
/// ゴミ箱 (#159) の一覧に削除した人を出すので、削除済みの予定とその削除者も含める。
pub async fn author_ids(
    pool: &PgPool,
    guild_id: &str,
    ids: &[String],
) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        r#"
        SELECT created_by AS "actor_id!" FROM events WHERE guild_id = $1 AND created_by = ANY($2)
        UNION
        SELECT updated_by AS "actor_id!" FROM events WHERE guild_id = $1 AND updated_by = ANY($2)
        UNION
        SELECT deleted_by AS "actor_id!" FROM events WHERE guild_id = $1 AND deleted_by = ANY($2)
        "#,
        guild_id,
        ids
    )
    .fetch_all(pool)
    .await
}

/// 返る行の `discord_scheduled_event_id` は常に `None` (対応付けは行を作った後にルート層が
/// [`super::event_links`] へ書き、レスポンスへは呼び出し元が詰め直す)
pub async fn create<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    input: &EventInput,
    created_at: NaiveDateTime,
    created_by: &str,
) -> sqlx::Result<EventRow> {
    create_with_actor(executor, guild_id, input, created_at, Some(created_by)).await
}

/// 操作者 (`created_by`) を省略可能にした予定作成 (API トークン経由など)
pub async fn create_with_actor<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    input: &EventInput,
    created_at: NaiveDateTime,
    created_by: Option<&str>,
) -> sqlx::Result<EventRow> {
    let notifications = Notification::encode_unique(&input.notifications);
    let mentions = input
        .notification_mentions
        .as_ref()
        .map(|m| serde_json::to_value(m).expect("mentions are serializable"));
    sqlx::query_as!(
        EventRow,
        r#"
        INSERT INTO events (guild_id, name, description, location, notifications, color, is_all_day, start_at, end_at, created_at, created_by, notification_mentions)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, COALESCE($12::jsonb, '[]'::jsonb))
        RETURNING id, guild_id, name, description, location, notifications, notification_mentions, color, is_all_day, start_at, end_at, created_at, created_by, updated_by, updated_at,
                  NULL::text AS "discord_scheduled_event_id?",
                  NULL::text AS "discord_scheduled_event_entity_type?",
                  NULL::text AS "discord_scheduled_event_channel_id?"
        "#,
        guild_id,
        input.name,
        input.description,
        input.normalized_location(),
        notifications,
        input.color,
        input.is_all_day,
        input.start_at,
        input.end_at,
        created_at,
        created_by,
        mentions
    )
    .fetch_one(executor)
    .await
}

/// ギルドに属する予定を 1 件、ロックせずに読む (対応付け込み)。該当なしなら `None`。
/// ゴミ箱 (#159) に入っている予定は「無い」ものとして扱う (この下の読み書きもすべて同じ)。
/// Discord 連携 (#94) の更新で、外部呼び出しの間 DB 接続を占有しないための分岐の起点に使う
/// (実際の書き込みは [`find_by_id_for_update`] でロックを取り直し、ここで読んだ状態と突き合わせる)
pub async fn find_by_id(pool: &PgPool, guild_id: &str, id: i32) -> sqlx::Result<Option<EventRow>> {
    sqlx::query_as!(
        EventRow,
        r#"
        SELECT e.id, e.guild_id, e.name, e.description, e.location, e.notifications, e.notification_mentions, e.color, e.is_all_day,
               e.start_at, e.end_at, e.created_at, e.created_by, e.updated_by, e.updated_at,
               l.scheduled_event_id AS "discord_scheduled_event_id?",
               l.entity_type AS "discord_scheduled_event_entity_type?",
               l.channel_id AS "discord_scheduled_event_channel_id?"
        FROM events e
        LEFT JOIN event_discord_links l ON l.event_id = e.id
        WHERE e.id = $1 AND e.guild_id = $2 AND e.deleted_at IS NULL
        "#,
        id,
        guild_id
    )
    .fetch_optional(pool)
    .await
}

/// ギルドに属する予定を 1 件取得し、トランザクションの終わりまで行をロックする (`FOR UPDATE`)。
/// 管理コンソールが監査ログの「変更前」として読むのと、Discord 連携 (#94) の分岐の起点に使う。
/// 更新・削除までの間に別トランザクションが同じ行を書き換えて、before と実際の直前の値が
/// ずれるのを防ぐ。他ギルドの ID を指定しても返さない。該当なしなら `None`。
///
/// 対応付け (`event_discord_links`) は**ロックを取った後に別の文で**読む。
/// ロックと同じ文で JOIN すると、ロック待ちの間に別トランザクションが足した対応付けが
/// 文の開始時点のスナップショットに含まれず、古い (無い) ように見えてしまうため
pub async fn find_by_id_for_update(
    conn: &mut sqlx::PgConnection,
    guild_id: &str,
    id: i32,
) -> sqlx::Result<Option<EventRow>> {
    crate::recurring_events::lock_for_event(conn, guild_id, id).await?;
    let row = sqlx::query_as!(
        EventRow,
        r#"
        SELECT id, guild_id, name, description, location, notifications, notification_mentions, color, is_all_day,
               start_at, end_at, created_at, created_by, updated_by, updated_at,
               NULL::text AS "discord_scheduled_event_id?",
               NULL::text AS "discord_scheduled_event_entity_type?",
               NULL::text AS "discord_scheduled_event_channel_id?"
        FROM events
        WHERE id = $1 AND guild_id = $2 AND deleted_at IS NULL
        FOR UPDATE
        "#,
        id,
        guild_id
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some(mut row) = row else {
        return Ok(None);
    };
    if let Some(link) = super::event_links::get(&mut *conn, guild_id, id).await? {
        row.discord_scheduled_event_id = Some(link.scheduled_event_id);
        row.discord_scheduled_event_entity_type = Some(link.entity_type.as_str().to_owned());
        row.discord_scheduled_event_channel_id = link.channel_id;
    }
    Ok(Some(row))
}

/// 対応付け (`event_discord_links`) が無いときだけ更新する (#94)。
/// 連携も解除も伴わない通常の更新 (ドラッグ移動など) の速い経路で使い、
/// 直前に別リクエストが連携を足していた場合は更新せずに `None` を返す
/// (呼び出し側は連携ありの経路で処理をやり直す)。
/// 予定が存在しないときも `None` なので、区別が要る呼び出し側は別途確認する
pub async fn update_if_unlinked<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
    input: &EventInput,
    updated_by: &str,
    updated_at: NaiveDateTime,
) -> sqlx::Result<Option<EventRow>> {
    update_if_unlinked_with_actor(executor, guild_id, id, input, Some(updated_by), updated_at).await
}

/// 操作者 (`updated_by`) を省略可能にした未連携予定更新 (API トークン経由など)
pub async fn update_if_unlinked_with_actor<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
    input: &EventInput,
    updated_by: Option<&str>,
    updated_at: NaiveDateTime,
) -> sqlx::Result<Option<EventRow>> {
    let notifications = Notification::encode_unique(&input.notifications);
    let mentions = input
        .notification_mentions
        .as_ref()
        .map(|m| serde_json::to_value(m).expect("mentions are serializable"));
    sqlx::query_as!(
        EventRow,
        r#"
        UPDATE events
        SET name = $3, description = $4, location = $5, notifications = $6, color = $7, is_all_day = $8, start_at = $9, end_at = $10, updated_by = $11, updated_at = $12, notification_mentions = COALESCE($13::jsonb, notification_mentions)
        WHERE id = $1 AND guild_id = $2 AND deleted_at IS NULL
          AND NOT EXISTS (SELECT 1 FROM event_discord_links l WHERE l.event_id = events.id)
        RETURNING id, guild_id, name, description, location, notifications, notification_mentions, color, is_all_day, start_at, end_at, created_at, created_by, updated_by, updated_at,
                  NULL::text AS "discord_scheduled_event_id?",
                  NULL::text AS "discord_scheduled_event_entity_type?",
                  NULL::text AS "discord_scheduled_event_channel_id?"
        "#,
        id,
        guild_id,
        input.name,
        input.description,
        input.normalized_location(),
        notifications,
        input.color,
        input.is_all_day,
        input.start_at,
        input.end_at,
        updated_by,
        updated_at,
        mentions
    )
    .fetch_optional(executor)
    .await
}

/// ギルドに属する予定だけを更新する (他ギルドの ID を指定しても更新されない)。該当なしなら `None`。
/// 書き込み関数は executor を受け取るので、管理コンソールからは監査ログと同じトランザクションで呼べる。
/// 返る行の `discord_scheduled_event_id` は常に `None` ([`create`] と同じ理由)
pub async fn update<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
    input: &EventInput,
    updated_by: &str,
    updated_at: NaiveDateTime,
) -> sqlx::Result<Option<EventRow>> {
    update_with_actor(executor, guild_id, id, input, Some(updated_by), updated_at).await
}

/// 操作者 (`updated_by`) を省略可能にした予定更新 (API トークン経由など)
pub async fn update_with_actor<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
    input: &EventInput,
    updated_by: Option<&str>,
    updated_at: NaiveDateTime,
) -> sqlx::Result<Option<EventRow>> {
    let notifications = Notification::encode_unique(&input.notifications);
    let mentions = input
        .notification_mentions
        .as_ref()
        .map(|m| serde_json::to_value(m).expect("mentions are serializable"));
    sqlx::query_as!(
        EventRow,
        r#"
        UPDATE events
        SET name = $3, description = $4, location = $5, notifications = $6, color = $7, is_all_day = $8, start_at = $9, end_at = $10, updated_by = $11, updated_at = $12, notification_mentions = COALESCE($13::jsonb, notification_mentions)
        WHERE id = $1 AND guild_id = $2 AND deleted_at IS NULL
        RETURNING id, guild_id, name, description, location, notifications, notification_mentions, color, is_all_day, start_at, end_at, created_at, created_by, updated_by, updated_at,
                  NULL::text AS "discord_scheduled_event_id?",
                  NULL::text AS "discord_scheduled_event_entity_type?",
                  NULL::text AS "discord_scheduled_event_channel_id?"
        "#,
        id,
        guild_id,
        input.name,
        input.description,
        input.normalized_location(),
        notifications,
        input.color,
        input.is_all_day,
        input.start_at,
        input.end_at,
        updated_by,
        updated_at,
        mentions
    )
    .fetch_optional(executor)
    .await
}

/// ゴミ箱 (#159) の保持期間。過ぎた予定は bot の定期タスク (`tasks/trash_cleanup.rs`) が完全に消す
pub const TRASH_RETENTION_DAYS: i64 = 30;
/// ゴミ箱の一覧の 1 ページの件数 (新しい順)。続きは [`TrashCursor`] で取る
pub const TRASH_PAGE_SIZE: i64 = 50;

/// 予定をゴミ箱に入れる (#159)。入れられたら `true` (無い・既にゴミ箱なら `false`)。
///
/// 行は残すので、`ON DELETE CASCADE` に任せていた後始末のうち、消えたままでよいものをここで行う:
/// - Discord イベントとの対応付け (#94): 呼び出し側が Discord 側のイベントも消すので、復元後は未連携になる
/// - 送信待ちのプッシュ通知: 残すと削除済みの予定の通知が届いてしまう (復元後の通知は bot が改めて予約する)
///
/// 繰り返し予定の 1 回は、シリーズから切り離してから入れる (呼び出し側が先に「中止」の例外を記録しておく)。
/// シリーズの操作 (この回以降の変更・削除、各回の補充) がゴミ箱の中の回を拾わないようにするためで、
/// 復元すると単発の予定として戻る。共有リンク・添付ファイル・変更履歴は残す
pub async fn soft_delete(
    conn: &mut sqlx::PgConnection,
    guild_id: &str,
    id: i32,
    deleted_by: &str,
    deleted_at: NaiveDateTime,
) -> sqlx::Result<bool> {
    soft_delete_with_actor(conn, guild_id, id, Some(deleted_by), deleted_at).await
}

/// 操作者 (`deleted_by`) を省略可能にした論理削除 (API トークン経由など)
pub async fn soft_delete_with_actor(
    conn: &mut sqlx::PgConnection,
    guild_id: &str,
    id: i32,
    deleted_by: Option<&str>,
    deleted_at: NaiveDateTime,
) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        r#"
        UPDATE events
        SET deleted_at = $3, deleted_by = $4, series_id = NULL, original_start_at = NULL
        WHERE id = $1 AND guild_id = $2 AND deleted_at IS NULL
        "#,
        id,
        guild_id,
        deleted_at,
        deleted_by
    )
    .execute(&mut *conn)
    .await?;
    if result.rows_affected() == 0 {
        return Ok(false);
    }
    super::event_links::delete(&mut *conn, guild_id, id).await?;
    sqlx::query!(
        "DELETE FROM event_external_ids WHERE guild_id = $1 AND event_id = $2",
        guild_id,
        id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!("DELETE FROM push_outbox WHERE event_id = $1", id)
        .execute(&mut *conn)
        .await?;
    Ok(true)
}

/// ゴミ箱の予定を元に戻す (#159)。ゴミ箱に無ければ `None`。
/// 日時や通知設定は行に残っているので、元の位置にそのまま戻る
pub async fn restore<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
) -> sqlx::Result<Option<EventRow>> {
    sqlx::query_as!(
        EventRow,
        r#"
        UPDATE events
        SET deleted_at = NULL, deleted_by = NULL
        WHERE id = $1 AND guild_id = $2 AND deleted_at IS NOT NULL
        RETURNING id, guild_id, name, description, location, notifications, notification_mentions, color, is_all_day, start_at, end_at, created_at, created_by, updated_by, updated_at,
                  NULL::text AS "discord_scheduled_event_id?",
                  NULL::text AS "discord_scheduled_event_entity_type?",
                  NULL::text AS "discord_scheduled_event_channel_id?"
        "#,
        id,
        guild_id
    )
    .fetch_optional(executor)
    .await
}

/// ゴミ箱の予定を完全に消す (#159)。消せたら `true`。ゴミ箱に入っていない予定は消さない。
/// 共有リンク・添付ファイル・変更履歴は `ON DELETE CASCADE` で一緒に消える
pub async fn purge<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        "DELETE FROM events WHERE id = $1 AND guild_id = $2 AND deleted_at IS NOT NULL",
        id,
        guild_id
    )
    .execute(executor)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// 予定を行ごと消す (ゴミ箱を経由しない)。消せたら `true`。
/// 繰り返し予定の「この回以降」の削除で使う (シリーズを打ち切って後続の回をまとめて消す操作で、
/// 1 件ずつ元に戻せる形にならないため、従来どおり取り消せない削除のままにしている)
pub async fn delete_permanently<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    id: i32,
) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        "DELETE FROM events WHERE id = $1 AND guild_id = $2 AND deleted_at IS NULL",
        id,
        guild_id
    )
    .execute(executor)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// ゴミ箱の予定 (#159)
#[derive(Debug, Serialize, ToSchema)]
pub struct TrashedEvent {
    #[schema(example = 1)]
    pub id: i32,
    #[schema(example = "定例ミーティング")]
    pub name: String,
    pub is_all_day: bool,
    #[schema(example = "2026-08-22T10:00:00")]
    pub start_at: NaiveDateTime,
    #[schema(example = "2026-08-22T11:00:00")]
    pub end_at: NaiveDateTime,
    /// 削除した日時 (JST)
    #[schema(example = "2026-08-20T09:30:00")]
    pub deleted_at: NaiveDateTime,
    /// 削除した人の Discord ユーザー ID
    pub deleted_by: Option<String>,
    /// この日時 (JST) を過ぎると自動で完全に削除される
    #[schema(example = "2026-09-19T09:30:00")]
    pub expires_at: NaiveDateTime,
}

/// ゴミ箱の一覧の続きを指す位置 (前のページの最後の予定)。文字列では `<deleted_at>_<id>`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrashCursor {
    deleted_at: NaiveDateTime,
    id: i32,
}

impl TrashCursor {
    pub fn of(event: &TrashedEvent) -> Self {
        Self {
            deleted_at: event.deleted_at,
            id: event.id,
        }
    }
}

impl std::fmt::Display for TrashCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // 同じ秒に消した予定を飛ばさないよう、小数秒まで含める
        write!(
            f,
            "{}_{}",
            self.deleted_at.format("%Y-%m-%dT%H:%M:%S%.6f"),
            self.id
        )
    }
}

impl std::str::FromStr for TrashCursor {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (deleted_at, id) = value.rsplit_once('_').ok_or(())?;
        Ok(Self {
            deleted_at: NaiveDateTime::parse_from_str(deleted_at, "%Y-%m-%dT%H:%M:%S%.f")
                .map_err(|_| ())?,
            id: id.parse().map_err(|_| ())?,
        })
    }
}

/// ゴミ箱の一覧 (削除した日時の新しい順に `limit` 件)。`after` を渡すとその予定より古いものから返す
pub async fn list_trash(
    pool: &PgPool,
    guild_id: &str,
    after: Option<&TrashCursor>,
    limit: i64,
) -> sqlx::Result<Vec<TrashedEvent>> {
    sqlx::query_as!(
        TrashedEvent,
        r#"
        SELECT id, name, is_all_day, start_at, end_at, deleted_at AS "deleted_at!", deleted_by,
               deleted_at + make_interval(days => $2) AS "expires_at!"
        FROM events
        WHERE guild_id = $1 AND deleted_at IS NOT NULL
          AND ($3::timestamp IS NULL OR (deleted_at, id) < ($3, $4))
        ORDER BY deleted_at DESC, id DESC
        LIMIT $5
        "#,
        guild_id,
        TRASH_RETENTION_DAYS as i32,
        after.map(|cursor| cursor.deleted_at),
        after.map_or(0, |cursor| cursor.id),
        limit
    )
    .fetch_all(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::notifications::NotificationUnit;

    fn input() -> EventInput {
        EventInput {
            recurrence: None,
            scope: Default::default(),
            expected_series_version: None,
            name: "test".into(),
            description: None,
            location: None,
            notifications: vec![],
            notification_mentions: None,
            color: "#2196F3".into(),
            is_all_day: false,
            start_at: "2026-08-22T10:00:00".parse().unwrap(),
            end_at: "2026-08-22T11:00:00".parse().unwrap(),
            discord_scheduled_event: None,
            discord_scheduled_event_channel_id: None,
        }
    }

    #[test]
    fn valid_input_passes() {
        assert!(input().validate().is_ok());
    }

    #[test]
    fn rejects_blank_name() {
        let mut i = input();
        i.name = "   ".into();
        assert!(matches!(i.validate(), Err(ApiError::BadRequest(_))));
    }

    #[test]
    fn counts_name_length_in_chars() {
        let mut i = input();
        i.name = "あ".repeat(NAME_MAX_CHARS);
        assert!(i.validate().is_ok());
        i.name = "あ".repeat(NAME_MAX_CHARS + 1);
        assert!(i.validate().is_err());
    }

    #[test]
    fn validates_and_normalizes_location() {
        let mut i = input();
        i.location = Some(format!("  {}  ", "😀".repeat(LOCATION_MAX_CHARS)));
        assert!(i.validate().is_ok());
        assert_eq!(
            i.normalized_location(),
            Some("😀".repeat(LOCATION_MAX_CHARS).as_str())
        );
        i.location = Some("😀".repeat(LOCATION_MAX_CHARS + 1));
        assert!(i.validate().is_err());
        for location in ["javascript:alert(1)", "https://", "ftp://example.com"] {
            i.location = Some(location.into());
            assert!(i.validate().is_err(), "{location}");
        }
        i.location = Some("https://meet.example.com/room".into());
        assert!(i.validate().is_ok());
        for location in ["会議室 A", "Room: A", "Zoom: 定例会"] {
            i.location = Some(location.into());
            assert!(i.validate().is_ok(), "{location}");
        }
    }

    #[test]
    fn rejects_bad_color() {
        for color in ["2196F3", "#2196F", "#GGGGGG", "#2196F3FF"] {
            let mut i = input();
            i.color = color.into();
            assert!(i.validate().is_err(), "{color}");
        }
    }

    #[test]
    fn rejects_end_before_start() {
        let mut i = input();
        i.end_at = "2026-08-22T09:59:59".parse().unwrap();
        assert!(i.validate().is_err());
        // 同時刻は許可 (終日予定など)
        i.end_at = i.start_at;
        assert!(i.validate().is_ok());
    }

    #[test]
    fn discord_flag_requires_future_start() {
        let now = "2026-08-22T10:00:00".parse().unwrap();
        let i = input();
        // フラグが無効なら過去開始でも通る
        assert!(validate_discord_flag(&i, false, now).is_ok());
        // 開始が現在以前なら拒否 (Discord は未来の開始時刻を必須とする)
        assert!(validate_discord_flag(&i, true, now).is_err());
        assert!(validate_discord_flag(&i, true, "2026-08-22T09:59:59".parse().unwrap()).is_ok());
    }

    #[test]
    fn discord_flag_checks_the_normalized_start_for_all_day_events() {
        // 終日予定は開始日の 0:00 を Discord へ送るので、時刻部分が未来でも
        // その日の 0:00 が過ぎていれば連携できない (API を直接叩いた場合の入力)
        let mut i = input();
        i.is_all_day = true;
        i.start_at = "2026-08-22T23:00:00".parse().unwrap();
        i.end_at = "2026-08-22T23:00:00".parse().unwrap();
        let noon = "2026-08-22T12:00:00".parse().unwrap();
        assert!(validate_discord_flag(&i, true, noon).is_err());
        // 前日のうちなら通る (0:00 がまだ未来)
        let day_before = "2026-08-21T23:59:59".parse().unwrap();
        assert!(validate_discord_flag(&i, true, day_before).is_ok());
    }

    #[test]
    fn discord_flag_requires_end_after_start_for_timed_events() {
        let now = "2026-08-01T00:00:00".parse().unwrap();
        let mut i = input();
        i.end_at = i.start_at;
        // 時刻指定の同時刻は通常の検証は許すが、Discord の外部イベントは作れないので拒否
        assert!(i.validate().is_ok());
        assert!(validate_discord_flag(&i, true, now).is_err());
        // 終日予定は終了に +1 日するので同時刻でよい
        i.is_all_day = true;
        assert!(validate_discord_flag(&i, true, now).is_ok());
        // フラグが無効なら関知しない
        i.is_all_day = false;
        assert!(validate_discord_flag(&i, false, now).is_ok());
    }

    #[test]
    fn discord_flag_rejects_all_day_end_at_date_max() {
        // chrono の上限日は「翌日 0:00」が作れず変換が panic するので、検証で弾く
        let now = "2026-08-01T00:00:00".parse().unwrap();
        let mut i = input();
        i.is_all_day = true;
        i.end_at = chrono::NaiveDate::MAX.and_hms_opt(0, 0, 0).unwrap();
        assert!(i.validate().is_ok());
        assert!(validate_discord_flag(&i, true, now).is_err());
    }

    #[test]
    fn rejects_too_many_notifications() {
        let mut i = input();
        i.notifications = vec![
            Notification {
                num: 1,
                unit: NotificationUnit::Minutes
            };
            NOTIFICATIONS_MAX + 1
        ];
        assert!(i.validate().is_err());
    }

    #[test]
    fn rejects_out_of_range_notification_num_on_create() {
        let mut i = input();
        for (num, ok) in [
            (0, false),
            (NOTIFICATION_NUM_MIN, true),
            (NOTIFICATION_NUM_MAX, true),
            (NOTIFICATION_NUM_MAX + 1, false),
            (u32::MAX, false),
        ] {
            i.notifications = vec![Notification {
                num,
                unit: NotificationUnit::Weeks,
            }];
            assert_eq!(i.validate().is_ok(), ok, "{num}");
        }
    }

    #[test]
    fn keeps_existing_out_of_range_notifications_on_update() {
        let legacy = Notification {
            num: 0,
            unit: NotificationUnit::Minutes,
        };
        let previous = Notification::encode_all(&[legacy]);
        let mut i = input();
        // 変更前と同じ値域外の通知は、ドラッグ移動などで送り直されても通す
        i.notifications = vec![
            legacy,
            Notification {
                num: 30,
                unit: NotificationUnit::Minutes,
            },
        ];
        assert!(i.validate_update(&previous).is_ok());
        assert!(i.validate().is_err());
        // 変更前より多く複製するのは新しく足したのと同じなので弾く
        i.notifications = vec![legacy, legacy];
        assert!(i.validate_update(&previous).is_err());
        // unit が違えば別の通知として扱い、新しく足した値域外の値は弾く
        i.notifications = vec![Notification {
            num: 0,
            unit: NotificationUnit::Hours,
        }];
        assert!(i.validate_update(&previous).is_err());
        i.notifications = vec![Notification {
            num: 101,
            unit: NotificationUnit::Minutes,
        }];
        assert!(i.validate_update(&previous).is_err());
    }

    #[test]
    fn validates_discord_channel_id_flag_and_format() {
        let now = "2026-08-22T09:00:00".parse().unwrap();
        // 連携 OFF のときに channel_id を指定するとエラー
        let mut i = input();
        i.discord_scheduled_event = Some(false);
        i.discord_scheduled_event_channel_id = Some(Some("400000000000000004".into()));
        assert!(validate_discord_flag(&i, false, now).is_err());

        // 連携 ON でも非 Snowflake はエラー
        i.discord_scheduled_event = Some(true);
        i.discord_scheduled_event_channel_id = Some(Some("not-a-snowflake".into()));
        assert!(validate_discord_flag(&i, true, now).is_err());

        // 正常な Snowflake は通る
        i.discord_scheduled_event_channel_id = Some(Some("400000000000000004".into()));
        assert!(validate_discord_flag(&i, true, now).is_ok());

        // JSON 省略 (None) vs 明示 null (Some(None)) の区別
        let omitted: EventInput = serde_json::from_value(serde_json::json!({
            "name": "a", "color": "#2196F3",
            "start_at": "2026-08-22T10:00:00", "end_at": "2026-08-22T11:00:00"
        }))
        .unwrap();
        assert_eq!(omitted.discord_scheduled_event_channel_id, None);
        assert_eq!(
            omitted.resolved_discord_channel_id(Some("123")),
            Some("123")
        );

        let explicit_null: EventInput = serde_json::from_value(serde_json::json!({
            "name": "a", "color": "#2196F3",
            "start_at": "2026-08-22T10:00:00", "end_at": "2026-08-22T11:00:00",
            "discord_scheduled_event_channel_id": null
        }))
        .unwrap();
        assert_eq!(explicit_null.discord_scheduled_event_channel_id, Some(None));
        assert_eq!(explicit_null.resolved_discord_channel_id(Some("123")), None);

        // API トークンの冪等性ハッシュで「省略」と「明示 null」を区別できること
        let omitted_json = serde_json::to_value(&omitted).unwrap();
        let explicit_null_json = serde_json::to_value(&explicit_null).unwrap();
        assert!(
            omitted_json
                .as_object()
                .unwrap()
                .get("discord_scheduled_event_channel_id")
                .is_none()
        );
        assert_eq!(
            explicit_null_json
                .as_object()
                .unwrap()
                .get("discord_scheduled_event_channel_id"),
            Some(&serde_json::Value::Null)
        );
        assert_ne!(omitted_json, explicit_null_json);
    }
}
