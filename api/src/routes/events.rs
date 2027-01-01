use std::collections::{HashMap, HashSet};

use actix_web::{HttpResponse, delete, get, post, put, web};
use chrono::{Duration, NaiveDateTime};
use futures_util::{StreamExt as _, TryStreamExt as _, stream};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use utoipa::{IntoParams, ToSchema};

use super::GuildMember;
use crate::{
    attachments::AttachmentStorage,
    auth::AuthUser,
    discord::{
        DiscordClient, DiscordError, DiscordEventEntityType, EventChannelPermission, MemberAccess,
        discord_error_code, is_snowflake,
        scheduled_events::{ScheduledEventPayload, ScheduledEventTarget},
    },
    error::{ApiError, ErrorBody},
    event_history::{self, Action, Source},
    models::{
        attachments,
        event_history::{self as history_model, EventHistoryEntry},
        event_links,
        events::{self, Event, EventInput, SearchScope, TrashCursor, TrashedEvent},
        guilds, now_jst,
    },
    state::AppState,
};

/// 一度に取得できる期間の上限 (FullCalendar の月表示は最大 6 週間)
const MAX_RANGE_DAYS: i64 = 400;

/// 横断カレンダー (#98) で一度に問い合わせられるギルド数の上限。
/// `/guilds/joined` と同じ根拠 (Discord のユーザーあたり参加上限は 200)
pub(crate) const JOINED_MAX_IDS: usize = 200;

/// 横断カレンダー (#98) でメンバー確認のために同時に Discord へ問い合わせるギルド数。
/// キャッシュが冷えていると 1 ギルドにつき最大 2 回 (ギルド情報 + メンバー情報) 呼ぶので、
/// 期間内に予定のあるギルドが多い利用者でもレート制限に当たりにくいよう絞る (2 回目以降はキャッシュで済む)
pub(crate) const MEMBER_ACCESS_CONCURRENCY: usize = 4;

/// 予定の更新で、状態を読み直してやり直す回数の上限 (#94)。
/// 同じ予定への更新は予定単位のロックで直列化しているので、やり直しが要るのは
/// ロックの外 (別プロセスの api、管理コンソール、Discord 側の手動操作) から
/// 対応付けが変わったときだけ。何度も割り込まれるのは考えにくいので少なめでよい
pub(crate) const UPDATE_SYNC_ATTEMPTS: u32 = 4;

#[derive(Deserialize, IntoParams)]
pub struct ListQuery {
    /// 取得範囲の開始 (JST、この時刻を含む)
    #[param(example = "2026-08-01T00:00:00")]
    pub start: NaiveDateTime,
    /// 取得範囲の終了 (JST、この時刻を含まない)
    #[param(example = "2026-09-01T00:00:00")]
    pub end: NaiveDateTime,
}

impl ListQuery {
    /// 範囲の向きと長さを確認する (管理コンソールの一覧でも同じ条件を使う)
    pub fn validate(&self) -> Result<(), ApiError> {
        validate_range(self.start, self.end)
    }
}

/// 取得範囲の向きと長さの確認。横断カレンダー (#98) のクエリも同じ条件にする
fn validate_range(start: NaiveDateTime, end: NaiveDateTime) -> Result<(), ApiError> {
    if end <= start {
        return Err(ApiError::BadRequest("end must be after start".into()));
    }
    if end - start > Duration::days(MAX_RANGE_DAYS) {
        return Err(ApiError::BadRequest(format!(
            "range must be at most {MAX_RANGE_DAYS} days"
        )));
    }
    Ok(())
}

#[derive(Deserialize, IntoParams)]
pub struct JoinedListQuery {
    /// カンマ区切りのギルド ID (Bot 参加済みのもの。web が `/guilds/joined` で絞った結果を渡す)
    #[param(example = "782502586817314816,123456789012345678")]
    pub guild_ids: String,
    /// 取得範囲の開始 (JST、この時刻を含む)
    #[param(example = "2026-08-01T00:00:00")]
    pub start: NaiveDateTime,
    /// 取得範囲の終了 (JST、この時刻を含まない)
    #[param(example = "2026-09-01T00:00:00")]
    pub end: NaiveDateTime,
}

/// カンマ区切りのギルド ID を解析する (`/guilds/joined` と横断カレンダー #98 で共通)。
/// 空要素は捨て、重複は最初の 1 つだけ残す (並びは保つ)。
/// Snowflake でない値と [`JOINED_MAX_IDS`] を超える個数は 400
pub(crate) fn parse_guild_ids(raw: &str) -> Result<Vec<String>, ApiError> {
    let mut ids: Vec<String> = Vec::new();
    for id in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !is_snowflake(id) {
            return Err(ApiError::BadRequest(
                "guild_ids must be comma-separated snowflakes".into(),
            ));
        }
        if !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }
    if ids.len() > JOINED_MAX_IDS {
        return Err(ApiError::BadRequest(format!(
            "at most {JOINED_MAX_IDS} guild_ids are allowed"
        )));
    }
    Ok(ids)
}

#[derive(Deserialize, IntoParams)]
pub struct EventPath {
    /// ギルド ID (認可は `GuildMember` が行うのでここでは読まない。OpenAPI 用)
    #[allow(dead_code)]
    pub guild_id: String,
    /// 予定 ID
    pub event_id: i32,
}

/// 参加している複数ギルドの予定をまとめて返す (横断カレンダー #98)。
///
/// 認可は単独カレンダー ([`GuildMember`]) と同じ「Bot が参加していて、かつ呼び出したユーザーがメンバー」を
/// ギルドごとに確かめる。api は利用者の参加ギルド一覧を自力で取れない (利用者の OAuth トークンは web にしか無い)
/// ので、候補の ID は web から受け取り、ここで絞る。非メンバー / Bot 未参加のギルドの予定は黙って除外する
/// (単独カレンダーの 403 に相当。web が持つ参加状況が古いときに起きる)。
/// restricted モードは編集だけを制限し閲覧には関わらないので、ここでは見ない。
///
/// 補充はDBへの書き込みを伴うため、候補ギルドすべての認可を先に確認する。
/// Discordの既存キャッシュと並列数制限を使う。
/// Discord への問い合わせが 1 つでも失敗したら全体を失敗にする (そのギルドだけ黙って抜くと
/// 「予定が無い」ように見えてしまう。web は再試行を案内する)
#[utoipa::path(
    tag = "events",
    params(JoinedListQuery),
    responses(
        (status = 200, body = Vec<Event>),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 502, description = "Discord に問い合わせられなかった", body = ErrorBody),
        (status = 503, description = "Discord のレート制限", body = ErrorBody),
    )
)]
#[get("/@me")]
pub async fn list_joined(
    user: AuthUser,
    query: web::Query<JoinedListQuery>,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<Event>>, ApiError> {
    validate_range(query.start, query.end)?;
    let candidates = parse_guild_ids(&query.guild_ids)?;
    if candidates.is_empty() {
        return Ok(web::Json(Vec::new()));
    }

    // メンバー確認を並列に行う (結果の順序は問わない。予定の並びは SQL 側で決まっている)
    let discord = &state.discord;
    let user_id = &user.discord_user_id;
    let checked: Vec<Option<(String, MemberAccess)>> = stream::iter(candidates)
        .map(|guild_id| async move {
            discord
                .member_access(&guild_id, user_id)
                .await
                .map(|access| access.map(|a| (guild_id, a)))
        })
        .buffer_unordered(MEMBER_ACCESS_CONCURRENCY)
        .try_collect()
        .await?;
    let skipped = checked.iter().filter(|id| id.is_none()).count();
    let allowed_access: HashMap<String, MemberAccess> = checked.into_iter().flatten().collect();
    if skipped > 0 {
        tracing::debug!(
            user_id = %user.discord_user_id,
            skipped,
            "skipped guilds the user cannot view in the joined events list"
        );
    }

    let allowed: Vec<String> = allowed_access.keys().cloned().collect();
    crate::recurring_events::ensure_ranges(&state.pool, &allowed, query.start, query.end).await?;
    let rows = events::list_between_guilds(&state.pool, &allowed, query.start, query.end).await?;
    let mut events = crate::recurring::decorate_all(&state.pool, rows).await?;
    redact_joined_event_channels(&state.discord, &allowed_access, &mut events).await;
    Ok(web::Json(events))
}

/// 期間に重なる予定の一覧
#[utoipa::path(
    tag = "events",
    params(("guild_id" = String, Path, description = "ギルド ID"), ListQuery),
    responses(
        (status = 200, body = Vec<Event>),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
    )
)]
#[get("/{guild_id}")]
pub async fn list(
    member: GuildMember,
    query: web::Query<ListQuery>,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<Event>>, ApiError> {
    query.validate()?;
    crate::recurring_events::ensure_range(&state.pool, member.guild_id(), query.start, query.end)
        .await?;
    let rows = events::list_between(&state.pool, member.guild_id(), query.start, query.end).await?;
    let mut events = crate::recurring::decorate_all(&state.pool, rows).await?;
    redact_event_channels(
        &state.discord,
        member.guild_id(),
        &member.access,
        &mut events,
    )
    .await;
    Ok(web::Json(events))
}

#[derive(Deserialize, IntoParams)]
pub struct SearchQuery {
    /// キーワード (前後の空白を除いて 1〜100 文字。タイトル・説明・場所の部分一致で、大文字・小文字は区別しない)
    #[param(example = "定例")]
    pub q: String,
    /// 検索する予定の範囲 (省略時は未来)
    #[serde(default)]
    #[param(inline)]
    pub scope: SearchScope,
}

impl SearchQuery {
    /// 検証済みのキーワード
    fn keyword(&self) -> Result<&str, ApiError> {
        let keyword = self.q.trim();
        if keyword.is_empty() {
            return Err(ApiError::BadRequest("q is required".into()));
        }
        if keyword.chars().count() > events::SEARCH_KEYWORD_MAX_CHARS {
            return Err(ApiError::BadRequest(format!(
                "q must be at most {} characters",
                events::SEARCH_KEYWORD_MAX_CHARS
            )));
        }
        // Postgres の text は NUL を持てず、そのまま渡すと 500 になる
        if keyword.contains('\0') {
            return Err(ApiError::BadRequest(
                "q must not contain NUL characters".into(),
            ));
        }
        Ok(keyword)
    }
}

/// 予定検索 (#488) の結果
#[derive(Debug, Serialize, ToSchema)]
pub struct SearchResult {
    /// 過去は新しい順、それ以外は開始日時順
    pub events: Vec<Event>,
    /// 上限 ([`events::SEARCH_LIMIT`] 件) を超えて切り詰めたか
    pub truncated: bool,
}

/// サーバー内の全期間の予定をキーワードで検索する (#488)。
/// 閲覧は予定の一覧と同じくメンバー全員。範囲・上限・繰り返し予定の扱いは Bot の `/search` と揃える
/// (web は場所も対象にする)
#[utoipa::path(
    tag = "events",
    params(("guild_id" = String, Path, description = "ギルド ID"), SearchQuery),
    responses(
        (status = 200, body = SearchResult),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
    )
)]
#[get("/{guild_id}/search")]
pub async fn search(
    member: GuildMember,
    query: web::Query<SearchQuery>,
    state: web::Data<AppState>,
) -> Result<web::Json<SearchResult>, ApiError> {
    let keyword = query.keyword()?;
    let guild_id = member.guild_id();
    let now = now_jst();
    crate::recurring_events::ensure_range(
        &state.pool,
        guild_id,
        now - Duration::days(crate::recurrence::LOOKBACK_DAYS),
        now + Duration::days(crate::recurrence::LOOKAHEAD_DAYS),
    )
    .await?;
    // 上限を超えたかを知るために 1 件多く読む
    let mut rows = events::search(
        &state.pool,
        guild_id,
        keyword,
        query.scope,
        now,
        events::SEARCH_LIMIT + 1,
    )
    .await?;
    let truncated = rows.len() as i64 > events::SEARCH_LIMIT;
    rows.truncate(events::SEARCH_LIMIT as usize);
    let mut events = crate::recurring::decorate_all(&state.pool, rows).await?;
    redact_event_channels(&state.discord, guild_id, &member.access, &mut events).await;
    Ok(web::Json(SearchResult { events, truncated }))
}

/// 予定の作成
#[utoipa::path(
    tag = "events",
    params(("guild_id" = String, Path, description = "ギルド ID")),
    request_body = EventInput,
    responses(
        (status = 201, body = Event),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / restricted モードで権限なし", body = ErrorBody),
    )
)]
#[post("/{guild_id}")]
pub async fn create(
    member: GuildMember,
    body: web::Json<EventInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let event = create_for_member(&member, &body, &state, None).await?;
    Ok(HttpResponse::Created().json(event))
}

/// 日程調整の確定も通常作成と同じ検証・Discord補償・Webhookを通す。
pub(crate) async fn create_for_member(
    member: &GuildMember,
    body: &EventInput,
    state: &AppState,
    confirmation: Option<&crate::models::polls::Confirmation>,
) -> Result<Event, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, member).await?;
    body.validate()?;
    crate::models::notification_mentions::validate_targets(
        &state.discord,
        member.guild_id(),
        Some(&member.user.discord_user_id),
        body.notification_mentions.as_deref(),
    )
    .await?;
    // 作成では省略 (フラグを知らない古いクライアント) は「作らない」として扱う
    let discord_scheduled_event = body.discord_scheduled_event.unwrap_or(false);
    events::validate_discord_flag(body, discord_scheduled_event, now_jst())?;
    let guild_id = member.guild_id();
    let discord_target = if discord_scheduled_event {
        let channel_id = body.resolved_discord_channel_id(None);
        Some(
            resolve_discord_target(
                &state.discord,
                guild_id,
                channel_id,
                Some(&member.user.discord_user_id),
                true,
            )
            .await?,
        )
    } else {
        None
    };
    if let Some(confirmation) = confirmation {
        let mut tx = state.pool.begin().await?;
        crate::models::polls::validate_confirmation(&mut tx, guild_id, confirmation, body).await?;
        tx.commit().await?;
    }

    if !discord_scheduled_event {
        let mut tx = state.pool.begin().await?;
        let row = events::create(
            &mut *tx,
            guild_id,
            body,
            now_jst(),
            &member.user.discord_user_id,
        )
        .await?;
        crate::recurring::attach_created(
            &mut tx,
            guild_id,
            row.id,
            body,
            &member.user.discord_user_id,
        )
        .await?;
        event_history::record(
            &mut tx,
            guild_id,
            row.id,
            Some(&member.user.discord_user_id),
            Source::Web,
            Action::Create,
            None,
        )
        .await?;
        let event = crate::recurring::decorate(&mut tx, Event::from(row)).await?;
        crate::webhook_outbox::enqueue(
            &mut tx,
            guild_id,
            event.id,
            "event.created",
            &member.user.discord_user_id,
        )
        .await?;
        if let Some(confirmation) = confirmation {
            crate::models::polls::confirm(
                &mut tx,
                guild_id,
                confirmation,
                body,
                event.id,
                &member.user.discord_user_id,
            )
            .await?;
        }
        tx.commit().await?;
        tracing::info!(guild_id, event_id = event.id, user_id = %member.user.discord_user_id, "event created");
        return Ok(event);
    }

    // Discord 連携あり (#94): 先に Discord にイベントを作り、成功したら短いトランザクションで
    // 予定と対応付けを保存する (DB 接続を握ったまま最大 10 秒の外部呼び出しを待つと、Discord の
    // 遅延時に少ないプールが埋まってしまう)。Discord 側が失敗したら予定も作らず全体を失敗にし、
    // DB 側が失敗したら作ってしまったイベントを後始末する
    let target = discord_target.expect("discord_target is Some when discord_scheduled_event");
    let scheduled_event_id = state
        .discord
        .create_scheduled_event(
            guild_id,
            &payload_for(&state.site_base_url, guild_id, body, &target),
        )
        .await
        .map_err(|err| describe_create_error(guild_id, &body.name, err))?;
    let result: Result<events::EventRow, ApiError> = async {
        let mut tx = state.pool.begin().await?;
        // 管理コンソールの全予定削除と排他する (新しい行は行ロックでは待たせられないため、
        // ギルド単位の勧告ロックで、削除側が控えた対応付けの一覧からこの連携が漏れないようにする)
        event_links::lock_guild(&mut *tx, guild_id).await?;
        let row = events::create(
            &mut *tx,
            guild_id,
            body,
            now_jst(),
            &member.user.discord_user_id,
        )
        .await?;
        event_links::insert(
            &mut *tx,
            guild_id,
            row.id,
            &scheduled_event_id,
            target.entity_type,
            target.channel_id.as_deref(),
            now_jst(),
        )
        .await?;
        event_history::record(
            &mut tx,
            guild_id,
            row.id,
            Some(&member.user.discord_user_id),
            Source::Web,
            Action::Create,
            None,
        )
        .await?;
        crate::webhook_outbox::enqueue(
            &mut tx,
            guild_id,
            row.id,
            "event.created",
            &member.user.discord_user_id,
        )
        .await?;
        if let Some(confirmation) = confirmation {
            crate::models::polls::confirm(
                &mut tx,
                guild_id,
                confirmation,
                body,
                row.id,
                &member.user.discord_user_id,
            )
            .await?;
        }
        tx.commit().await?;
        Ok(row)
    }
    .await;
    let mut row = match result {
        Ok(row) => row,
        Err(err) => {
            // COMMIT の応答だけ失われて実は保存されていることがあるので、確かめてから消す
            cleanup_unsaved_scheduled_event(state, guild_id, &scheduled_event_id).await;
            return Err(err);
        }
    };
    row.discord_scheduled_event_id = Some(scheduled_event_id);
    row.discord_scheduled_event_entity_type = Some(target.entity_type.as_str().to_owned());
    row.discord_scheduled_event_channel_id = target.channel_id;
    tracing::info!(guild_id, event_id = row.id, user_id = %member.user.discord_user_id, "event created with a discord scheduled event");
    Ok(Event::from(row))
}

/// 予定の更新 (全フィールド置き換え)
#[utoipa::path(
    tag = "events",
    params(EventPath),
    request_body = EventInput,
    responses(
        (status = 200, body = Event),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / restricted モードで権限なし", body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, description = "同じ予定への並行更新とぶつかった (やり直せば通る)", body = ErrorBody),
    )
)]
#[put("/{guild_id}/{event_id}")]
pub async fn update(
    member: GuildMember,
    path: web::Path<EventPath>,
    body: web::Json<EventInput>,
    state: web::Data<AppState>,
    storage: web::Data<AttachmentStorage>,
) -> Result<web::Json<Event>, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, &member).await?;
    crate::mcp::ensure_resolved(&state.pool, member.guild_id(), path.event_id).await?;
    let guild_id = member.guild_id();

    // 同じ予定への更新は、連携の有無に関わらず最初から直列化する (#94)。
    // 連携が絡む更新では Discord への反映と commit の順序を揃えるため、連携なしの更新でも
    // 「未連携と読んだ後に別リクエストが連携を足す」競合を防ぐために要る
    // (UPDATE 文の副問い合わせは行ロックを待つ間も文開始時のスナップショットを見るので、
    // SQL の条件だけでは新しい対応付けに気付けない)。
    // ロックは api のプロセス内の軽いもの (`AppState::event_update_locks`) で、DB 接続は握らない
    let _event_lock = state.event_update_locks.lock(path.event_id).await;

    // 変更前の状態をロックせずに読み、Discord への反映を分岐する。
    // DB 接続を握ったまま最大 10 秒の外部呼び出しを待たないため、Discord の操作は
    // トランザクションの外で先に済ませ、書き込み時にロックを取り直して実際の対応付けと
    // 突き合わせる。突き合わせがずれていたら (プロセス外からの変更)、割り込んだ側の
    // commit 後の後始末がこの更新の対応先を消しうるので、書き込まずに最初からやり直す
    for _ in 0..UPDATE_SYNC_ATTEMPTS {
        let old = events::find_by_id(&state.pool, guild_id, path.event_id)
            .await?
            .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
        // 変更前から残っている値域外の通知は通す (#46)。変更前の値が要るのでここで検証する
        body.validate_update(&old.notifications)?;
        let mut body = body.0.clone();
        // 省略された対象は変更前の値を明示して保存する。
        // 並行更新でメンション先が変わっても、未検証の値を COALESCE で引き継がない。
        body.notification_mentions.get_or_insert_with(|| {
            serde_json::from_value(old.notification_mentions.clone()).unwrap_or_default()
        });
        // 変更前から付いていたメンションは操作者の権限で検証し直さない (#459)。
        // 新しく付くものだけを検証するので、権限の無い人が @everyone などを足すことはできない。
        // ロックせずに読むが、同じギルドの予定への書き込みは `lock_writer` で直列化しているので、
        // 書き込みまでの間に他から変わることはない (変更前の値 `old` と同じ前提)
        let retained = {
            let mut conn = state.pool.acquire().await?;
            crate::recurring::retained_mentions(&mut conn, guild_id, path.event_id, &body).await?
        };
        crate::models::notification_mentions::validate_update_targets(
            &state.discord,
            guild_id,
            Some(&member.user.discord_user_id),
            body.notification_mentions.as_deref(),
            &retained,
        )
        .await?;

        {
            let mut tx = state.pool.begin().await?;
            let previous_series =
                crate::recurring_events::info(&mut tx, guild_id, path.event_id).await?;
            // 同じギルドへの書き込みは `lock_writer` で直列化しているので、ロックせずに読んでよい。
            // 「この回以降」は後続の回もまとめて変わるので、変わりうる回すべての変更前を読んでおく
            let affected =
                crate::recurring::affected_ids(&mut tx, guild_id, path.event_id, body.scope)
                    .await?;
            let befores = event_history::snapshots(&mut tx, guild_id, &affected).await?;
            if let Some(row) = crate::recurring::update(
                &mut tx,
                guild_id,
                path.event_id,
                &body,
                &member.user.discord_user_id,
            )
            .await?
            {
                event_history::record_many(
                    &mut tx,
                    guild_id,
                    &with_befores(befores),
                    Some(&member.user.discord_user_id),
                    Source::Web,
                    Action::Update,
                )
                .await?;
                crate::webhook_outbox::enqueue_with_scope(
                    &mut tx,
                    guild_id,
                    row.id,
                    "event.updated",
                    &member.user.discord_user_id,
                    Some(if body.scope == crate::recurring::ChangeScope::Future {
                        "future"
                    } else {
                        "this"
                    }),
                    previous_series.as_ref(),
                )
                .await?;

                let event = crate::recurring::decorate(&mut tx, Event::from(row)).await?;
                tx.commit().await?;
                return Ok(web::Json(event));
            }
        }

        // 更新では省略 (フラグを知らない古いクライアント) は「現在の連携状態を保持」として扱う
        // (既定 false にすると、古いタブからの編集・ドラッグで既存の連携が意図せず外れてしまう)
        let discord_scheduled_event = body
            .discord_scheduled_event
            .unwrap_or(old.discord_scheduled_event_id.is_some());
        events::validate_discord_flag(&body, discord_scheduled_event, now_jst())?;
        // 連携を**増やす**操作・**開催場所を切り替える**操作には変更先の作成権限を要求し、
        // チャンネル連携済み予定の変更・移動・解除には変更元チャンネルの変更権限も要求する (#94, #325)
        let effective_channel_id = if discord_scheduled_event {
            body.resolved_discord_channel_id(old.discord_scheduled_event_channel_id.as_deref())
        } else {
            None
        };
        let desired_target = authorize_discord_update(
            &state.discord,
            guild_id,
            old.discord_scheduled_event_id.is_some(),
            old.discord_scheduled_event_channel_id.as_deref(),
            discord_scheduled_event,
            effective_channel_id,
            &member.user.discord_user_id,
        )
        .await?;

        // 連携なしの通常更新 (最頻パス) は 1 文で済ませる。読んでから書くまでに別リクエストが
        // 連携を足していたら更新は起きない (`update_if_unlinked` が `None`) ので、
        // 連携ありの経路でやり直す (そのまま書くと、連携先に反映されない値が入ってしまう)
        if old.discord_scheduled_event_id.is_none() && !discord_scheduled_event {
            let mut tx = state.pool.begin().await?;
            let before = event_history::snapshot(&mut tx, guild_id, path.event_id).await?;
            if let Some(row) = events::update_if_unlinked(
                &mut *tx,
                guild_id,
                path.event_id,
                &body,
                &member.user.discord_user_id,
                now_jst(),
            )
            .await?
            {
                event_history::record(
                    &mut tx,
                    guild_id,
                    row.id,
                    Some(&member.user.discord_user_id),
                    Source::Web,
                    Action::Update,
                    before.as_ref(),
                )
                .await?;
                crate::webhook_outbox::enqueue(
                    &mut tx,
                    guild_id,
                    row.id,
                    "event.updated",
                    &member.user.discord_user_id,
                )
                .await?;
                tx.commit().await?;
                tracing::info!(guild_id, event_id = row.id, user_id = %member.user.discord_user_id, "event updated");
                return Ok(web::Json(Event::from(row)));
            }
            tx.rollback().await?;
            // 予定自体が消えていたなら 404、連携が増えていたならやり直し
            if events::find_by_id(&state.pool, guild_id, path.event_id)
                .await?
                .is_none()
            {
                return Err(ApiError::NotFound("event not found".into()));
            }
            tracing::info!(
                guild_id,
                event_id = path.event_id,
                "retrying an event update: a discord link appeared"
            );
            continue;
        }

        // Discord 側を先に「あるべき状態」にする。失敗したら予定には一切触れず全体を失敗にする。
        // desired = この更新後に紐付いているべき scheduled_event_id (None = 連携なし)、
        // created_now = この更新で新しく作った Discord イベント (DB 失敗・やり直し時の後始末対象)
        let (desired, created_now): (Option<String>, Option<String>) =
            match (&old.discord_scheduled_event_id, &desired_target) {
                (None, Some(target)) => {
                    // 連携を外していた間もカバーの選択は残っているので、作るときに付ける (#403)
                    let payload = payload_for(&state.site_base_url, guild_id, &body, target)
                        .with_image(cover_image(&state, &storage, guild_id, path.event_id).await);
                    let id = state
                        .discord
                        .create_scheduled_event(guild_id, &payload)
                        .await
                        .map_err(|err| describe_create_error(guild_id, &body.name, err))?;
                    (Some(id.clone()), Some(id))
                }
                (Some(current), Some(target)) => {
                    let payload = payload_for(&state.site_base_url, guild_id, &body, target);
                    let modified = match state
                        .discord
                        .modify_scheduled_event(guild_id, current, &payload)
                        .await
                    {
                        Ok(modified) => modified,
                        Err(err) => {
                            // 応答を受け取れなかっただけで Discord 側には適用済みかもしれないので、
                            // 変更前の値に戻しておく (適用されていなければ同じ値を書くだけで無害)
                            undo_scheduled_event_changes(
                                &state,
                                guild_id,
                                path.event_id,
                                &body,
                                &None,
                                &Some(current.clone()),
                                desired_target.as_ref(),
                                &old,
                            )
                            .await;
                            return Err(describe_scheduled_event_error(err));
                        }
                    };
                    if modified {
                        (Some(current.clone()), None)
                    } else {
                        // Discord 側で手動削除されていた: フラグが有効 = あるべき状態なので作り直す。
                        // 作り直しも Discord にイベントを作る操作なので、新規連携と同じ権限を要る
                        // (対応付けが残っているだけで権限チェックを免れると、Bot 経由で作れてしまう)
                        resolve_discord_target(
                            &state.discord,
                            guild_id,
                            target.channel_id.as_deref(),
                            Some(&member.user.discord_user_id),
                            true,
                        )
                        .await?;
                        let payload = payload.with_image(
                            cover_image(&state, &storage, guild_id, path.event_id).await,
                        );
                        let id = state
                            .discord
                            .create_scheduled_event(guild_id, &payload)
                            .await
                            .map_err(|err| describe_create_error(guild_id, &body.name, err))?;
                        (Some(id.clone()), Some(id))
                    }
                }
                // 連携を外す。Discord 側の削除は commit 後にベストエフォートで行う
                (Some(_), None) => (None, None),
                (None, None) => unreachable!("handled above"),
            };

        // 短いトランザクションで、対応付けが分岐の起点から変わっていないことを確かめてから
        // (変わっていたら `None` = やり直し)、値を更新して対応付けを desired に合わせる
        let tx_result: Result<Option<(events::EventRow, Option<String>)>, ApiError> = async {
            let mut tx = state.pool.begin().await?;
            // 管理コンソールの全予定削除と排他する (routes/admin_ops.rs のロック順と揃える)
            event_links::lock_guild(&mut *tx, guild_id).await?;
            let current = events::find_by_id_for_update(&mut tx, guild_id, path.event_id)
                .await?
                .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
            if current.discord_scheduled_event_id != old.discord_scheduled_event_id
                || current.discord_scheduled_event_entity_type
                    != old.discord_scheduled_event_entity_type
                || current.discord_scheduled_event_channel_id
                    != old.discord_scheduled_event_channel_id
            {
                return Ok(None);
            }
            let before = event_history::snapshot(&mut tx, guild_id, path.event_id).await?;
            let mut row = events::update(
                &mut *tx,
                guild_id,
                path.event_id,
                &body,
                &member.user.discord_user_id,
                now_jst(),
            )
            .await?
            .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
            // 突き合わせ済みなので current の対応付けは old と同じ。desired との差分だけ書く
            let mut replaced: Option<String> = None;
            match (
                &current.discord_scheduled_event_id,
                &desired,
                &desired_target,
            ) {
                (None, Some(sid), Some(target)) => {
                    event_links::insert(
                        &mut *tx,
                        guild_id,
                        row.id,
                        sid,
                        target.entity_type,
                        target.channel_id.as_deref(),
                        now_jst(),
                    )
                    .await?;
                }
                (Some(existing), Some(sid), Some(target)) => {
                    let target_changed = current.discord_entity_type() != Some(target.entity_type)
                        || current.discord_scheduled_event_channel_id != target.channel_id;
                    if existing != sid || target_changed {
                        event_links::update(
                            &mut *tx,
                            guild_id,
                            row.id,
                            sid,
                            target.entity_type,
                            target.channel_id.as_deref(),
                        )
                        .await?;
                    }
                    if existing != sid {
                        replaced = Some(existing.clone());
                    }
                }
                (Some(existing), None, None) => {
                    event_links::delete(&mut *tx, guild_id, row.id).await?;
                    // Discord 側も消す。開始済みかどうかでは分けない: DB の start_at は
                    // Discord に同期していない変更 (管理コンソールの編集) でずれることがあり、
                    // 「開始前だけ消す」判定に使うと未来のイベントを取り残してしまう
                    replaced = Some(existing.clone());
                }
                _ => {}
            }
            event_history::record(
                &mut tx,
                guild_id,
                row.id,
                Some(&member.user.discord_user_id),
                Source::Web,
                Action::Update,
                before.as_ref(),
            )
            .await?;
            crate::webhook_outbox::enqueue(
                &mut tx,
                guild_id,
                row.id,
                "event.updated",
                &member.user.discord_user_id,
            )
            .await?;
            tx.commit().await?;
            row.discord_scheduled_event_id = desired.clone();
            row.discord_scheduled_event_entity_type = desired_target
                .as_ref()
                .map(|t| t.entity_type.as_str().to_owned());
            row.discord_scheduled_event_channel_id =
                desired_target.as_ref().and_then(|t| t.channel_id.clone());
            Ok(Some((row, replaced)))
        }
        .await;
        match tx_result {
            Ok(Some((row, replaced))) => {
                // 置き換え・解除で不要になったイベントの後始末 (ベストエフォート。
                // Bot が権限を失った後でも連携の解除まで塞がず、取り残しは Discord 側で手動削除できる)
                if let Some(sid) = &replaced {
                    cleanup_scheduled_event(&state.discord, guild_id, sid).await;
                }
                tracing::info!(guild_id, event_id = row.id, user_id = %member.user.discord_user_id, "event updated");
                return Ok(web::Json(Event::from(row)));
            }
            // 並行更新に割り込まれた: Discord への反映を取り消してやり直す
            Ok(None) => {
                undo_scheduled_event_changes(
                    &state,
                    guild_id,
                    path.event_id,
                    &body,
                    &created_now,
                    &desired,
                    desired_target.as_ref(),
                    &old,
                )
                .await;
                tracing::info!(
                    guild_id,
                    event_id = path.event_id,
                    "retrying an event update due to a concurrent link change"
                );
            }
            Err(err) => {
                undo_scheduled_event_changes(
                    &state,
                    guild_id,
                    path.event_id,
                    &body,
                    &created_now,
                    &desired,
                    desired_target.as_ref(),
                    &old,
                )
                .await;
                return Err(err);
            }
        }
    }
    Err(ApiError::Conflict(
        "the event was updated concurrently, please retry".into(),
    ))
}

/// 予定の削除。ゴミ箱 (#159) に入れるだけで、[`restore`] で元に戻せる。
///
/// 繰り返し予定の「この回以降」(`scope=future`) だけは従来どおり行ごと消し、元に戻せない
/// (シリーズを打ち切って後続の回をまとめて消す操作のため)
#[utoipa::path(
    tag = "events",
    params(EventPath, crate::recurring::DeleteOptions),
    responses(
        (status = 204),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / restricted モードで権限なし", body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
#[delete("/{guild_id}/{event_id}")]
pub async fn delete(
    member: GuildMember,
    path: web::Path<EventPath>,
    options: web::Query<crate::recurring::DeleteOptions>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, &member).await?;
    crate::mcp::ensure_resolved(&state.pool, member.guild_id(), path.event_id).await?;
    let guild_id = member.guild_id();

    // チャンネル連携済みの予定を削除する前に、変更元チャンネルでの変更権限を最新情報で確認する (#325)
    if let Some(existing) = events::find_by_id(&state.pool, guild_id, path.event_id).await?
        && existing.discord_scheduled_event_id.is_some()
        && let Some(channel_id) = existing.discord_scheduled_event_channel_id.as_deref()
    {
        ensure_can_modify_channel_event(
            &state.discord,
            guild_id,
            channel_id,
            &member.user.discord_user_id,
            true,
        )
        .await?;
    }

    // 対応付け (#94) を読んでから消すため、行をロックして削除する
    let mut tx = state.pool.begin().await?;
    let row = events::find_by_id_for_update(&mut tx, guild_id, path.event_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
    let before = event_history::snapshot(&mut tx, guild_id, path.event_id).await?;
    crate::webhook_outbox::enqueue_with_scope(
        &mut tx,
        guild_id,
        path.event_id,
        "event.deleted",
        &member.user.discord_user_id,
        Some(if options.scope == crate::recurring::ChangeScope::Future {
            "future"
        } else {
            "this"
        }),
        None,
    )
    .await?;

    if crate::recurring::before_delete(&mut tx, guild_id, path.event_id, &options).await? {
        // 「この回以降」: 変更履歴 (#165) も予定の行と一緒に `ON DELETE CASCADE` で消えるので残さない
        events::delete_permanently(&mut *tx, guild_id, path.event_id).await?;
    } else {
        events::soft_delete(
            &mut tx,
            guild_id,
            path.event_id,
            &member.user.discord_user_id,
            now_jst(),
        )
        .await?;
        event_history::record(
            &mut tx,
            guild_id,
            path.event_id,
            Some(&member.user.discord_user_id),
            Source::Web,
            Action::Delete,
            before.as_ref(),
        )
        .await?;
    }
    if let Err(err) = tx.commit().await {
        // COMMIT の応答だけ失われて、実際には消えていることがある。その場合に何もしないと
        // 予定は消えたのに Discord のイベントだけ残り、再試行しても 404 で ID を回収できない。
        // 別の接続で消えたことを確かめられたときだけ Discord 側も片付ける
        if let Some(scheduled_event_id) = &row.discord_scheduled_event_id
            && matches!(
                events::find_by_id(&state.pool, guild_id, path.event_id).await,
                Ok(None)
            )
        {
            tracing::warn!(
                guild_id,
                event_id = path.event_id,
                "the event was deleted after all (the commit result was lost): cleaning up the scheduled event"
            );
            cleanup_scheduled_event(&state.discord, guild_id, scheduled_event_id).await;
        }
        return Err(err.into());
    }
    if let Some(scheduled_event_id) = &row.discord_scheduled_event_id {
        // 予定を消したら Discord のイベントも消す (開始済みかどうかでは分けない。
        // DB の start_at は Discord に同期していない変更でずれることがあり、判定に使えない)。
        // ベストエフォート: Discord 側の失敗で予定の削除を詰まらせない
        // (Bot が権限を失っていても削除はできる。取り残したイベントは Discord 側で手動削除できる)。
        // ゴミ箱から復元しても Discord のイベントは作り直さない (復元後は未連携。
        // 作り直しには復元する人の「イベントの作成」権限が要り、開始済みの日時では Discord が受け付けないため)
        cleanup_scheduled_event(&state.discord, guild_id, scheduled_event_id).await;
    }
    tracing::info!(guild_id, event_id = path.event_id, user_id = %member.user.discord_user_id, "event deleted");
    Ok(HttpResponse::NoContent().finish())
}

/// ゴミ箱の予定を元に戻す (#159)。権限は削除と同じ (restricted モードなら管理権限か編集ロール)。
///
/// 日時・通知設定・共有リンク・添付ファイルは残っているので、元の位置にそのまま戻る。
/// Discord イベントとの連携は解除された状態で戻る (必要なら編集で連携し直す)。
/// 繰り返し予定の 1 回は、繰り返しから外れた単発の予定として戻る
#[utoipa::path(
    tag = "events",
    params(EventPath),
    responses(
        (status = 200, body = Event),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / restricted モードで権限なし", body = ErrorBody),
        (status = 404, description = "ゴミ箱に無い (復元済み・完全に削除済みを含む)", body = ErrorBody),
    )
)]
#[post("/{guild_id}/{event_id}/restore")]
pub async fn restore(
    member: GuildMember,
    path: web::Path<EventPath>,
    state: web::Data<AppState>,
) -> Result<web::Json<Event>, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, &member).await?;
    crate::mcp::ensure_resolved(&state.pool, member.guild_id(), path.event_id).await?;
    let guild_id = member.guild_id();

    let mut tx = state.pool.begin().await?;
    let row = events::restore(&mut *tx, guild_id, path.event_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("event not found in the trash".into()))?;
    // before は入れない (削除前の値は直前の「削除」の行に残っている。after に戻した内容が入る)
    event_history::record(
        &mut tx,
        guild_id,
        row.id,
        Some(&member.user.discord_user_id),
        Source::Web,
        Action::Restore,
        None,
    )
    .await?;
    // Webhook の受け手は削除で `event.deleted` を受け取っているので、戻ったことは作成として伝える
    crate::webhook_outbox::enqueue(
        &mut tx,
        guild_id,
        row.id,
        "event.created",
        &member.user.discord_user_id,
    )
    .await?;
    tx.commit().await?;
    tracing::info!(guild_id, event_id = row.id, user_id = %member.user.discord_user_id, "event restored");
    Ok(web::Json(Event::from(row)))
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct TrashQuery {
    /// 続きを取るときに、前のページの `next_cursor` を渡す
    cursor: Option<String>,
}

/// ゴミ箱の一覧の 1 ページ
#[derive(Debug, Serialize, ToSchema)]
pub struct TrashPage {
    pub events: Vec<TrashedEvent>,
    /// 続きがあるときだけ入る。`cursor` に渡すと次のページが返る
    pub next_cursor: Option<String>,
}

/// ゴミ箱の一覧 (#159)。削除した日時の新しい順に 1 ページ ([`events::TRASH_PAGE_SIZE`] 件) ずつ返す。
/// 管理権限 (`can_manage_server`) が要る
#[utoipa::path(
    tag = "events",
    params(("guild_id" = String, Path, description = "ギルド ID"), TrashQuery),
    responses(
        (status = 200, body = TrashPage),
        (status = 400, description = "cursor が不正", body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / 管理権限なし", body = ErrorBody),
    )
)]
#[get("/{guild_id}/trash")]
pub async fn trash(
    member: GuildMember,
    state: web::Data<AppState>,
    query: web::Query<TrashQuery>,
) -> Result<web::Json<TrashPage>, ApiError> {
    ensure_can_manage_trash(&member)?;
    let cursor = query
        .cursor
        .as_deref()
        .map(str::parse::<TrashCursor>)
        .transpose()
        .map_err(|()| ApiError::BadRequest("invalid cursor".to_owned()))?;
    // 続きがあるかを知るために 1 件多く読む
    let mut events = events::list_trash(
        &state.pool,
        member.guild_id(),
        cursor.as_ref(),
        events::TRASH_PAGE_SIZE + 1,
    )
    .await?;
    let has_more = events.len() as i64 > events::TRASH_PAGE_SIZE;
    events.truncate(events::TRASH_PAGE_SIZE as usize);
    let next_cursor = events
        .last()
        .filter(|_| has_more)
        .map(|event| TrashCursor::of(event).to_string());
    Ok(web::Json(TrashPage {
        events,
        next_cursor,
    }))
}

/// ゴミ箱の予定を完全に削除する (#159)。元に戻せない。管理権限 (`can_manage_server`) が要る。
/// ゴミ箱に入っていない予定は対象外 (404)
#[utoipa::path(
    tag = "events",
    params(EventPath),
    responses(
        (status = 204),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / 管理権限なし", body = ErrorBody),
        (status = 404, description = "ゴミ箱に無い", body = ErrorBody),
    )
)]
#[delete("/{guild_id}/{event_id}/purge")]
pub async fn purge(
    member: GuildMember,
    path: web::Path<EventPath>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    ensure_can_manage_trash(&member)?;
    let guild_id = member.guild_id();
    let _writer = event_links::lock_writer(&state.pool, guild_id).await?;
    if !events::purge(&state.pool, guild_id, path.event_id).await? {
        return Err(ApiError::NotFound("event not found in the trash".into()));
    }
    tracing::info!(guild_id, event_id = path.event_id, user_id = %member.user.discord_user_id, "trashed event purged");
    Ok(HttpResponse::NoContent().finish())
}

/// ゴミ箱の一覧と完全削除は、restricted モードかどうかに関わらず管理権限を要求する (#159)。
/// 一覧には他の人が消した予定も並び、完全削除は取り消せないため
fn ensure_can_manage_trash(member: &GuildMember) -> Result<(), ApiError> {
    if !member.permissions().can_manage_server() {
        return Err(ApiError::Forbidden(
            "manage permissions are required to manage the trash".into(),
        ));
    }
    Ok(())
}

/// [`event_history::snapshots`] の結果を [`event_history::record_many`] に渡す形にする
pub(crate) fn with_befores(
    befores: Vec<(i32, serde_json::Value)>,
) -> Vec<(i32, Option<serde_json::Value>)> {
    befores
        .into_iter()
        .map(|(id, before)| (id, Some(before)))
        .collect()
}

/// 予定 1 件の今の内容 (#542)。通知などのリンクを開いたときに、リンクを作った後に日時が変わっていても
/// 今の日時へ案内するために使う。
/// 閲覧は一覧と同じくメンバー全員。`guild_id` と `event_id` の組で絞るので、他ギルドの予定 ID を指定しても 404 になる。
/// ゴミ箱 (#159) の中の予定も 404 で、削除済みか元から無いかは応答では分けない
#[utoipa::path(
    tag = "events",
    params(EventPath),
    responses(
        (status = 200, body = Event),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
#[get("/{guild_id}/{event_id}")]
pub async fn detail(
    member: GuildMember,
    path: web::Path<EventPath>,
    state: web::Data<AppState>,
) -> Result<web::Json<Event>, ApiError> {
    let guild_id = member.guild_id();
    let row = events::find_by_id(&state.pool, guild_id, path.event_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
    // 一覧と同じ形で返す (繰り返しの情報を付け、見えないチャンネルの ID は伏せる)
    let mut event = crate::recurring::decorate_all(&state.pool, vec![row])
        .await?
        .pop()
        .ok_or_else(|| anyhow::anyhow!("decorate_all returned no event"))?;
    redact_event_channels(
        &state.discord,
        guild_id,
        &member.access,
        std::slice::from_mut(&mut event),
    )
    .await;
    Ok(web::Json(event))
}

/// 予定の変更履歴 (#165)。新しい順に最大 50 件。
/// 閲覧は予定と同じくメンバー全員 (restricted モードは編集だけを制限する)。
/// `guild_id` と `event_id` の組で絞るので、他ギルドの予定 ID を指定しても 404 になる
/// ゴミ箱 (#159) の中の予定は 404 (復元すると、削除・復元の行も含めて読めるようになる)
#[utoipa::path(
    tag = "events",
    params(EventPath),
    responses(
        (status = 200, body = Vec<EventHistoryEntry>),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
#[get("/{guild_id}/{event_id}/history")]
pub async fn history(
    member: GuildMember,
    path: web::Path<EventPath>,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<EventHistoryEntry>>, ApiError> {
    let guild_id = member.guild_id();
    if events::find_by_id(&state.pool, guild_id, path.event_id)
        .await?
        .is_none()
    {
        return Err(ApiError::NotFound("event not found".into()));
    }
    let mut entries = history_model::list(&state.pool, guild_id, path.event_id).await?;
    redact_history_channels(&state.discord, guild_id, &member.access, &mut entries).await;
    Ok(web::Json(entries))
}

/// restricted モードのギルドでは管理権限または編集ロールを持つユーザーが予定を編集できる。
/// 旧実装はこの判定をクライアント側だけで行っていたが、サーバー側で強制する
pub(crate) async fn ensure_can_edit(pool: &PgPool, member: &GuildMember) -> Result<(), ApiError> {
    let config = guilds::get_config(pool, member.guild_id()).await?;
    if !config.can_edit_events(
        member.permissions().can_manage_server(),
        &member.access.roles,
    ) {
        return Err(ApiError::Forbidden(
            "this guild restricts editing events to users with manage permissions or an editor role".into(),
        ));
    }
    Ok(())
}

/// Discord スケジュールイベントの検証済み開催先 (#325)
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedDiscordTarget {
    pub entity_type: DiscordEventEntityType,
    pub channel_id: Option<String>,
}

impl ResolvedDiscordTarget {
    pub fn as_target<'a>(&'a self, location: Option<&'a str>) -> ScheduledEventTarget<'a> {
        match (self.entity_type, self.channel_id.as_deref()) {
            (DiscordEventEntityType::Voice, Some(channel_id)) => {
                ScheduledEventTarget::Voice { channel_id }
            }
            (DiscordEventEntityType::Stage, Some(channel_id)) => {
                ScheduledEventTarget::Stage { channel_id }
            }
            _ => ScheduledEventTarget::External { location },
        }
    }
}

fn format_missing_channel_permissions(perms: &[EventChannelPermission]) -> String {
    perms
        .iter()
        .map(|p| p.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

fn map_resolve_channel_error(err: DiscordError) -> ApiError {
    match err {
        DiscordError::GuildGone => {
            ApiError::BotPermission("the bot is no longer in this guild".into())
        }
        other => other.into(),
    }
}

fn check_create_channel_permissions(
    resolved: &crate::discord::ResolvedEventChannel,
    require_actor_create: bool,
    require_bot_create: bool,
) -> Result<ResolvedDiscordTarget, ApiError> {
    if require_actor_create {
        if !resolved.user_is_member {
            return Err(ApiError::Forbidden(
                "the Create Events permission is required to link an event to Discord".into(),
            ));
        }
        if !resolved.user_can_view {
            return Err(ApiError::BadRequest(
                "the selected Discord channel was not found or is not a voice/stage channel".into(),
            ));
        }
        if !resolved.user_missing_permissions.is_empty() {
            return Err(ApiError::Forbidden(format!(
                "missing Discord channel permissions: {}",
                format_missing_channel_permissions(&resolved.user_missing_permissions)
            )));
        }
    }
    if require_bot_create {
        if !resolved.bot_missing_permissions.is_empty() {
            return Err(ApiError::BotPermission(format!(
                "the bot lacks required permissions in the selected channel: {}",
                format_missing_channel_permissions(&resolved.bot_missing_permissions)
            )));
        }
    } else if !resolved.bot_can_modify {
        return Err(ApiError::BotPermission(format!(
            "the bot lacks required permissions in the selected channel: {}",
            format_missing_channel_permissions(&resolved.bot_missing_permissions)
        )));
    }
    Ok(ResolvedDiscordTarget {
        entity_type: DiscordEventEntityType::from_channel_kind(resolved.kind),
        channel_id: Some(resolved.id.clone()),
    })
}

/// 予定の Discord イベント開催先を最新情報で解決し、操作者と Bot の権限を検証する (#94, #325)。
///
/// - 外部イベント (`channel_id == None`): `require_actor_create` が真なら操作者の最新ギルド `CREATE_EVENTS` を検証。
/// - チャンネルイベント (`channel_id == Some(id)`): キャッシュを使わず最新のチャンネル・上書き・ロールを取得し、
///   種別 (ボイス/ステージ) と Bot 権限を検証。`require_actor_create` が真なら操作者のチャンネル作成権限も検証する
///   (操作者に見えないチャンネルは存在確認オラクルを避けるため不在と同じ 400 にする)
pub(crate) async fn resolve_discord_target(
    discord: &DiscordClient,
    guild_id: &str,
    channel_id: Option<&str>,
    actor_user_id: Option<&str>,
    require_actor_create: bool,
) -> Result<ResolvedDiscordTarget, ApiError> {
    let Some(channel_id) = channel_id else {
        if require_actor_create && let Some(user_id) = actor_user_id {
            let access = discord
                .fresh_member_access(guild_id, user_id)
                .await
                .map_err(map_resolve_channel_error)?
                .ok_or_else(|| {
                    ApiError::Forbidden(
                        "the Create Events permission is required to link an event to Discord"
                            .into(),
                    )
                })?;
            if !access.permissions.create_events() {
                return Err(ApiError::Forbidden(
                    "the Create Events permission is required to link an event to Discord".into(),
                ));
            }
        }
        return Ok(ResolvedDiscordTarget {
            entity_type: DiscordEventEntityType::External,
            channel_id: None,
        });
    };
    let viewer = if require_actor_create {
        actor_user_id
    } else {
        None
    };
    let resolved = discord
        .resolve_event_channel(guild_id, channel_id, viewer)
        .await
        .map_err(map_resolve_channel_error)?;
    let Some(resolved) = resolved else {
        return Err(ApiError::BadRequest(
            "the selected Discord channel was not found or is not a voice/stage channel".into(),
        ));
    };
    check_create_channel_permissions(&resolved, require_actor_create, require_actor_create)
}

/// 既存のチャンネル連携済み Discord イベントを変更・移動・解除・削除する前に、
/// 操作者が変更元チャンネルで必要な権限を持つことを最新情報で確認する (#325)。
/// チャンネルが Discord 上で既に削除されている場合は通す (移動・解除・削除で詰まらないため)。
/// `allow_guild_gone` は連携解除・削除用で、Bot が既にギルドに居ない場合に通す
pub(crate) async fn ensure_can_modify_channel_event(
    discord: &DiscordClient,
    guild_id: &str,
    channel_id: &str,
    actor_user_id: &str,
    allow_guild_gone: bool,
) -> Result<(), ApiError> {
    let resolved = match discord
        .resolve_event_channel(guild_id, channel_id, Some(actor_user_id))
        .await
    {
        Ok(resolved) => resolved,
        Err(DiscordError::GuildGone) if allow_guild_gone => return Ok(()),
        Err(err) => return Err(map_resolve_channel_error(err)),
    };
    if let Some(resolved) = resolved
        && !resolved.user_can_modify
    {
        return Err(ApiError::Forbidden(
            "missing Discord channel permissions to modify this linked Discord event".into(),
        ));
    }
    Ok(())
}

/// 予定更新における Discord イベント連携の認可と開催先解決を一括で行う (#94, #325)。
///
/// - 変更元がチャンネル連携済みのときは、同じチャンネルでの編集・別場所への移動・連携解除の
///   いずれでも変更元チャンネルでの操作者権限を最新情報で確認する
/// - 変更先が新規連携・移動のときは、変更先の作成権限と Bot 権限も最新情報で確認する
/// - 変更元と変更先がともにチャンネルのときは 1 回の最新取得でまとめて確認する
#[allow(clippy::too_many_arguments)]
pub(crate) async fn authorize_discord_update(
    discord: &DiscordClient,
    guild_id: &str,
    old_linked: bool,
    old_channel_id: Option<&str>,
    desired: bool,
    desired_channel_id: Option<&str>,
    actor_user_id: &str,
) -> Result<Option<ResolvedDiscordTarget>, ApiError> {
    if !desired {
        if old_linked && let Some(old_cid) = old_channel_id {
            ensure_can_modify_channel_event(discord, guild_id, old_cid, actor_user_id, true)
                .await?;
        }
        return Ok(None);
    }

    match (old_linked, old_channel_id, desired_channel_id) {
        (true, Some(old_cid), Some(new_cid)) => {
            let map = discord
                .resolve_event_channels_fresh(guild_id, &[old_cid, new_cid], Some(actor_user_id))
                .await
                .map_err(map_resolve_channel_error)?;
            if let Some(src) = map.get(old_cid)
                && !src.user_can_modify
            {
                return Err(ApiError::Forbidden(
                    "missing Discord channel permissions to modify this linked Discord event"
                        .into(),
                ));
            }
            let Some(dst) = map.get(new_cid) else {
                return Err(ApiError::BadRequest(
                    "the selected Discord channel was not found or is not a voice/stage channel"
                        .into(),
                ));
            };
            let target_changed = old_cid != new_cid;
            Ok(Some(check_create_channel_permissions(
                dst,
                target_changed,
                target_changed,
            )?))
        }
        (true, Some(old_cid), None) => {
            ensure_can_modify_channel_event(discord, guild_id, old_cid, actor_user_id, false)
                .await?;
            Ok(Some(
                resolve_discord_target(discord, guild_id, None, Some(actor_user_id), true).await?,
            ))
        }
        _ => {
            let target_changed = !old_linked || desired_channel_id != old_channel_id;
            Ok(Some(
                resolve_discord_target(
                    discord,
                    guild_id,
                    desired_channel_id,
                    Some(actor_user_id),
                    target_changed,
                )
                .await?,
            ))
        }
    }
}

/// 予定一覧のレスポンスから、閲覧者に `VIEW_CHANNEL` のない非公開チャンネル ID を伏せる (#325)。
/// 確認に失敗した場合はフェイルクローズでチャンネル ID を伏せる
pub(crate) async fn redact_event_channels(
    discord: &DiscordClient,
    guild_id: &str,
    viewer: &MemberAccess,
    events: &mut [Event],
) {
    if !events
        .iter()
        .any(|e| e.discord_scheduled_event_channel_id.is_some())
    {
        return;
    }
    let visible = fetch_visible_channel_ids_or_empty(discord, guild_id, viewer).await;
    for event in events {
        if let Some(cid) = event.discord_scheduled_event_channel_id.as_deref()
            && !visible.contains(cid)
        {
            event.discord_scheduled_event_channel_id = None;
        }
    }
}

async fn redact_joined_event_channels(
    discord: &DiscordClient,
    allowed_access: &HashMap<String, MemberAccess>,
    events: &mut [Event],
) {
    let guilds_needing_check: HashSet<String> = events
        .iter()
        .filter(|e| e.discord_scheduled_event_channel_id.is_some())
        .map(|e| e.guild_id.clone())
        .collect();
    if guilds_needing_check.is_empty() {
        return;
    }
    let mut visible_by_guild: HashMap<String, HashSet<String>> = HashMap::new();
    for guild_id in guilds_needing_check {
        let visible = match allowed_access.get(&guild_id) {
            Some(access) => fetch_visible_channel_ids_or_empty(discord, &guild_id, access).await,
            None => HashSet::new(),
        };
        visible_by_guild.insert(guild_id, visible);
    }
    for event in events {
        if let Some(cid) = event.discord_scheduled_event_channel_id.as_deref() {
            let visible = visible_by_guild
                .get(&event.guild_id)
                .is_some_and(|set| set.contains(cid));
            if !visible {
                event.discord_scheduled_event_channel_id = None;
            }
        }
    }
}

/// 変更履歴スナップショットの `discord_channel_id` から、閲覧できない非公開チャンネル ID を伏せる (#325)
async fn redact_history_channels(
    discord: &DiscordClient,
    guild_id: &str,
    viewer: &MemberAccess,
    entries: &mut [EventHistoryEntry],
) {
    let has_channel = |v: &Option<serde_json::Value>| {
        v.as_ref()
            .and_then(|obj| obj.get("discord_channel_id"))
            .and_then(serde_json::Value::as_str)
            .is_some()
    };
    if !entries
        .iter()
        .any(|e| has_channel(&e.before) || has_channel(&e.after))
    {
        return;
    }
    let visible = fetch_visible_channel_ids_or_empty(discord, guild_id, viewer).await;
    let redact_snapshot = |v: &mut Option<serde_json::Value>| {
        if let Some(serde_json::Value::Object(map)) = v
            && let Some(serde_json::Value::String(cid)) = map.get("discord_channel_id")
            && !visible.contains(cid.as_str())
        {
            map.insert("discord_channel_id".to_owned(), serde_json::Value::Null);
        }
    };
    for entry in entries {
        redact_snapshot(&mut entry.before);
        redact_snapshot(&mut entry.after);
    }
}

pub(crate) async fn fetch_visible_channel_ids_or_empty(
    discord: &DiscordClient,
    guild_id: &str,
    viewer: &MemberAccess,
) -> HashSet<String> {
    match discord.visible_event_channel_ids(guild_id, viewer).await {
        Ok(ids) => ids,
        Err(err) => {
            tracing::warn!(
                guild_id,
                error = %err,
                "could not resolve visible Discord channels; redacting channel IDs"
            );
            HashSet::new()
        }
    }
}

/// 予定の値から Discord スケジュールイベントのボディを組み立てる (#94, #325)
pub(crate) fn payload_for(
    site_base_url: &str,
    guild_id: &str,
    input: &EventInput,
    target: &ResolvedDiscordTarget,
) -> ScheduledEventPayload {
    ScheduledEventPayload::new(
        site_base_url,
        guild_id,
        &input.name,
        input.description.as_deref(),
        input.is_all_day,
        input.start_at,
        input.end_at,
        target.as_target(input.normalized_location()),
    )
}

/// 予定のカバー画像 (#403) を Discord に送る形で取り出す。Discord イベントを新しく作るときに使う。
/// 読み出せなかったら画像なしで作る (カバーのために連携そのものを失敗させない。
/// カバーは添付欄から設定し直せる)
pub(crate) async fn cover_image(
    state: &AppState,
    storage: &AttachmentStorage,
    guild_id: &str,
    event_id: i32,
) -> Option<String> {
    let result = async {
        let Some(row) = attachments::find_cover(&state.pool, guild_id, event_id).await? else {
            return Ok(None);
        };
        storage.get()?.cover_data_uri(&row).await.map(Some)
    }
    .await;
    result.unwrap_or_else(|err: ApiError| {
        tracing::warn!(
            guild_id,
            event_id,
            kind = err.kind(),
            "creating a scheduled event without its cover image"
        );
        None
    })
}

/// スケジュールイベント操作の Discord エラーを利用者に返せる形に変換する。
/// 403 は Bot の「イベントの作成」権限の不足 (再招待で直る)、
/// 400 は Discord 側が受け付けない内容 (開始済みイベントの日時変更など)。
/// それ以外は既存の変換のまま (429 → 503、他 → 502)
pub(crate) fn describe_scheduled_event_error(err: DiscordError) -> ApiError {
    match &err {
        // Bot が退出・追放されている (#122)。直し方は権限不足と同じ「招待し直す」なので
        // 同じ種別で返す (web はこの種別で権限を取り直し、チェックボックスを無効にする)
        DiscordError::GuildGone => {
            ApiError::BotPermission("the bot is no longer in this guild".into())
        }
        // 指定したチャンネルが削除された・Bot から見えなくなった (#325)
        DiscordError::UnknownChannel => ApiError::BadRequest(
            "the selected Discord channel was not found or has been deleted".into(),
        ),
        DiscordError::Status { status, .. } if *status == reqwest::StatusCode::FORBIDDEN => {
            // 利用者自身の権限不足 (Forbidden) と区別する: 直すには Bot の再招待またはチャンネル権限が要る。
            // 権限のキャッシュが古いと、UI で有効なまま保存時にここへ来ることがある
            ApiError::BotPermission(
                "the bot lacks the Create Events permission in this guild".into(),
            )
        }
        DiscordError::Status { status, body } if *status == reqwest::StatusCode::BAD_REQUEST => {
            if discord_error_code(body) == Some(180000) {
                ApiError::BadRequest(
                    "Discord does not allow editing an active or finished scheduled event".into(),
                )
            } else {
                ApiError::BadRequest("Discord did not accept the scheduled event".into())
            }
        }
        _ => err.into(),
    }
}

/// スケジュールイベントの**作成**が失敗したときのエラー変換 (#94)。
///
/// Discord から応答を受け取れなかった場合 (接続の切断・タイムアウト)、要求自体は受理されていて
/// イベントだけが残っている可能性がある。採番された ID が分からないので api からは消せず、
/// 利用者には失敗として返すしかないため、後から手作業で片付けられるようログに残す
/// (HTTP のステータスが返ってきた失敗は結果が確定しているので、この扱いはしない)
pub(crate) fn describe_create_error(guild_id: &str, name: &str, err: DiscordError) -> ApiError {
    if matches!(err, DiscordError::Http(_)) {
        tracing::warn!(guild_id, name, error = %err, "could not confirm whether a scheduled event was created: it may be left in discord");
    }
    describe_scheduled_event_error(err)
}

/// 保存できなかったつもりの Discord イベントを消す (#94)。
///
/// `COMMIT` の応答を受け取れなかった場合、DB 側では確定していることがある。そのまま消すと
/// 保存された予定が「消えた Discord イベント」を指してしまうので、**別の接続で対応付けを
/// 確かめてから**消す。確かめられないときは消さない (孤児のイベントが残る方が、
/// DB が実在しない ID を指すより直しやすい)
pub(crate) async fn cleanup_unsaved_scheduled_event(
    state: &AppState,
    guild_id: &str,
    scheduled_event_id: &str,
) {
    match event_links::exists_by_scheduled_event_id(&state.pool, guild_id, scheduled_event_id).await
    {
        Ok(false) => cleanup_scheduled_event(&state.discord, guild_id, scheduled_event_id).await,
        Ok(true) => {
            tracing::warn!(
                guild_id,
                scheduled_event_id,
                "the event was saved after all (the commit result was lost): keeping the scheduled event"
            );
        }
        Err(err) => {
            tracing::warn!(guild_id, scheduled_event_id, error = %err, "could not check whether the link was saved: leaving the scheduled event in discord");
        }
    }
}

/// この更新の内容が DB に入っているか (`COMMIT` の応答が失われたときの照合、#94)。
/// 値と対応付けの両方がこの更新の結果と一致していれば「確定していた」とみなす
/// (一致しなければ、確定していないか、後から別の更新が入っている)
async fn update_was_applied(
    state: &AppState,
    guild_id: &str,
    event_id: i32,
    input: &EventInput,
    desired: &Option<String>,
    desired_target: Option<&ResolvedDiscordTarget>,
) -> sqlx::Result<bool> {
    let Some(row) = events::find_by_id(&state.pool, guild_id, event_id).await? else {
        return Ok(false);
    };
    Ok(row.name == input.name
        && row.description == input.description
        && row.location.as_deref() == input.normalized_location()
        && row.color == input.color
        && row.is_all_day == input.is_all_day
        && row.start_at == input.start_at
        && row.end_at == input.end_at
        && row.discord_scheduled_event_id == *desired
        && row.discord_entity_type() == desired_target.map(|t| t.entity_type)
        && row.discord_scheduled_event_channel_id.as_deref()
            == desired_target.and_then(|t| t.channel_id.as_deref()))
}

/// 予定を保存できなかったときに、先に済ませた Discord への反映を取り消す (#94。すべてベストエフォート)。
///
/// - `created_now` (この試行で作ったイベント) は削除する
/// - 既存のイベントに変更 (PATCH) を送っていたなら、変更前の値で PATCH し直す
///   (これをしないと、予定は元の値のまま Discord だけ新しい内容になって食い違う)
///
/// どちらも、`COMMIT` の応答だけ失われて実際には保存されている場合があるので、
/// **別の接続で保存されていないことを確かめてから**行う (確かめられないときは触らない)。
/// 取り消し自体が失敗したときは warn ログだけ残す (次の編集で改めて反映される)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn undo_scheduled_event_changes(
    state: &AppState,
    guild_id: &str,
    event_id: i32,
    input: &EventInput,
    created_now: &Option<String>,
    desired: &Option<String>,
    desired_target: Option<&ResolvedDiscordTarget>,
    before: &events::EventRow,
) {
    if let Some(sid) = created_now {
        cleanup_unsaved_scheduled_event(state, guild_id, sid).await;
        return;
    }
    // 作っていないのに desired があるのは、既存のイベントを変更 (PATCH) した場合だけ
    let Some(sid) = desired else { return };
    // 実は保存されていたなら、戻すと DB (新しい内容) と Discord (古い内容) が食い違う
    match update_was_applied(state, guild_id, event_id, input, desired, desired_target).await {
        Ok(true) => {
            tracing::warn!(guild_id, event_id, scheduled_event_id = %sid, "the event was updated after all (the commit result was lost): keeping the scheduled event as is");
            return;
        }
        Err(err) => {
            tracing::warn!(guild_id, event_id, scheduled_event_id = %sid, error = %err, "could not check whether the update was applied: leaving the scheduled event as is");
            return;
        }
        Ok(false) => {}
    }
    // 終日予定は終了日の翌日を送るので、翌日が無い値は組み立てられない
    // (`validate_discord_flag` が弾いた値が管理コンソール経由などで残っていた場合の保険)
    if before.is_all_day && before.end_at.date().succ_opt().is_none() {
        tracing::warn!(guild_id, scheduled_event_id = %sid, "skipped restoring a scheduled event: the end date cannot be converted");
        return;
    }
    let payload = ScheduledEventPayload::new(
        &state.site_base_url,
        guild_id,
        &before.name,
        before.description.as_deref(),
        before.is_all_day,
        before.start_at,
        before.end_at,
        ScheduledEventTarget::from_stored(
            before.discord_entity_type(),
            before.discord_scheduled_event_channel_id.as_deref(),
            before.location.as_deref(),
        ),
    );
    if let Err(err) = state
        .discord
        .modify_scheduled_event(guild_id, sid, &payload)
        .await
    {
        tracing::warn!(guild_id, scheduled_event_id = %sid, error = %err, "failed to restore a scheduled event to its previous values");
    }
}

/// Discord スケジュールイベントのベストエフォートの削除 (失敗はログに残すだけ)。
/// DB 側の失敗で対応付けを保存できなかったときの後始末と、連携の解除・予定の削除に伴う
/// Discord 側の削除 (どちらも Discord 側の失敗で操作全体を止めない) に使う。
/// 取り残したイベントは Discord 側で手動削除できる
pub(crate) async fn cleanup_scheduled_event(
    discord: &DiscordClient,
    guild_id: &str,
    scheduled_event_id: &str,
) {
    if let Err(err) = discord
        .delete_scheduled_event(guild_id, scheduled_event_id)
        .await
    {
        tracing::warn!(guild_id, scheduled_event_id, error = %err, "failed to clean up an orphan scheduled event");
    }
}

#[cfg(test)]
mod tests {
    use super::{JOINED_MAX_IDS, parse_guild_ids};
    use crate::error::ApiError;

    #[test]
    fn parse_guild_ids_trims_and_dedupes_in_order() {
        let ids = parse_guild_ids(" 200000000000000002, 200000000000000001 ,,200000000000000002")
            .unwrap();
        assert_eq!(ids, ["200000000000000002", "200000000000000001"]);
    }

    #[test]
    fn parse_guild_ids_accepts_empty() {
        assert!(parse_guild_ids("").unwrap().is_empty());
        assert!(parse_guild_ids(" , ").unwrap().is_empty());
    }

    #[test]
    fn parse_guild_ids_rejects_non_snowflakes() {
        for raw in ["abc", "200000000000000001,@me", "1/2", "-1"] {
            assert!(
                matches!(parse_guild_ids(raw), Err(ApiError::BadRequest(_))),
                "{raw}"
            );
        }
    }

    #[test]
    fn parse_guild_ids_rejects_too_many() {
        let ok = (0..JOINED_MAX_IDS)
            .map(|i| format!("2{i:017}"))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(parse_guild_ids(&ok).unwrap().len(), JOINED_MAX_IDS);
        // 重複は数に入れない
        let dup = format!("{ok},200000000000000000");
        assert_eq!(parse_guild_ids(&dup).unwrap().len(), JOINED_MAX_IDS);
        let too_many = format!("{ok},300000000000000000");
        assert!(matches!(
            parse_guild_ids(&too_many),
            Err(ApiError::BadRequest(_))
        ));
    }
}
