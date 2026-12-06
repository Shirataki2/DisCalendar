//! Webの繰り返し操作。外部サービスへの同期を伴わず、シリーズと各回を同時に確定する。
use crate::{
    error::ApiError,
    models::{
        events::{self, Event, EventInput, EventRow},
        notification_mentions::NotificationMention,
        now_jst,
    },
    recurrence::{self, Ending, Rule},
    recurring_events::{self as store, Series},
};
use actix_web::post;
use chrono::{Datelike, Duration, NaiveDateTime};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChangeScope {
    #[default]
    This,
    Future,
}

#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
pub struct DeleteOptions {
    #[serde(default)]
    pub scope: ChangeScope,
    pub expected_series_version: Option<i32>,
}

pub fn validate(input: &EventInput) -> Result<(), ApiError> {
    if let Some(rule) = input.recurrence.as_ref().filter(|r| r.enabled()) {
        rule.rrule(input.start_at).map_err(ApiError::BadRequest)?;
        validate_recurring_fields(input)?;
    }
    Ok(())
}

pub fn validate_recurring_fields(input: &EventInput) -> Result<(), ApiError> {
    if input.is_all_day
        && (input.start_at.time() != chrono::NaiveTime::MIN
            || input.end_at.time() != chrono::NaiveTime::MIN)
    {
        return Err(ApiError::BadRequest(
            "終日の繰り返し予定は開始・終了を0時で指定してください".into(),
        ));
    }
    if input.discord_scheduled_event == Some(true)
        || matches!(input.discord_scheduled_event_channel_id, Some(Some(_)))
    {
        return Err(ApiError::BadRequest(
            "繰り返し予定はDiscordイベントと連携できません".into(),
        ));
    }
    crate::models::notifications::Notification::validate_list(
        &input.notifications,
        "notifications",
        events::NOTIFICATIONS_MAX,
    )
}

pub async fn decorate(conn: &mut PgConnection, mut event: Event) -> Result<Event, ApiError> {
    event.recurrence = store::info(conn, &event.guild_id, event.id).await?;
    Ok(event)
}

pub async fn decorate_all(
    pool: &sqlx::PgPool,
    rows: Vec<EventRow>,
) -> Result<Vec<Event>, ApiError> {
    let ids: Vec<i32> = rows.iter().map(|r| r.id).collect();
    let metadata: Vec<(i32, sqlx::types::Json<store::Info>)> = sqlx::query_as("SELECT e.id,jsonb_build_object('series_id',s.id,'original_start_at',e.original_start_at,'is_exception',EXISTS(SELECT 1 FROM event_series_exceptions x WHERE x.event_id=e.id),'rule',s.recurrence,'version',s.version) FROM events e JOIN event_series s ON s.id=e.series_id AND s.guild_id=e.guild_id WHERE e.id=ANY($1)")
        .bind(&ids).fetch_all(pool).await?;
    let mut metadata: std::collections::HashMap<_, _> = metadata
        .into_iter()
        .map(|(id, info)| (id, info.0))
        .collect();
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut event = Event::from(row);
            event.recurrence = metadata.remove(&event.id);
            event
        })
        .collect())
}

fn template(input: &EventInput) -> Result<serde_json::Value, ApiError> {
    let mut value = serde_json::to_value(input).map_err(anyhow::Error::from)?;
    value["location"] = serde_json::json!(input.normalized_location());
    for key in [
        "recurrence_rule",
        "scope",
        "expected_series_version",
        "discord_scheduled_event",
        "discord_scheduled_event_channel_id",
    ] {
        value.as_object_mut().unwrap().remove(key);
    }
    Ok(value)
}

pub async fn attach_created(
    conn: &mut PgConnection,
    guild: &str,
    event: i32,
    input: &EventInput,
    actor: &str,
) -> Result<(), ApiError> {
    attach_created_with_actor(conn, guild, event, input, Some(actor)).await
}

pub async fn attach_created_with_actor(
    conn: &mut PgConnection,
    guild: &str,
    event: i32,
    input: &EventInput,
    actor: Option<&str>,
) -> Result<(), ApiError> {
    let Some(rule) = input.recurrence.as_ref().filter(|r| r.enabled()) else {
        return Ok(());
    };
    validate(input)?;
    let created_at = sqlx::query_scalar::<_, NaiveDateTime>(
        "SELECT created_at FROM events WHERE guild_id=$1 AND id=$2",
    )
    .bind(guild)
    .bind(event)
    .fetch_one(&mut *conn)
    .await?;
    let series = store::create_series(
        conn,
        guild,
        template(input)?,
        rule,
        input.start_at,
        input.end_at,
        actor,
        created_at,
    )
    .await?;
    sqlx::query(
        "UPDATE events SET series_id=$1,original_start_at=start_at,generated_from_series=true WHERE guild_id=$2 AND id=$3",
    )
    .bind(series.id)
    .bind(guild)
    .bind(event)
    .execute(&mut *conn)
    .await?;
    let now = now_jst();
    store::fill(
        conn,
        &series,
        now,
        now + Duration::days(recurrence::LOOKAHEAD_DAYS + 1),
    )
    .await?;
    Ok(())
}

fn check_version(series: &Series, expected: Option<i32>) -> Result<(), ApiError> {
    if expected != Some(series.version) {
        return Err(ApiError::Conflict(
            "繰り返し予定が変更されました。再取得してから操作してください".into(),
        ));
    }
    Ok(())
}

fn remaining_count(series: &Series, original: NaiveDateTime, count: u32) -> Result<u32, ApiError> {
    let consumed = recurrence::between(&series.rrule, series.start_at, series.start_at, original)
        .map_err(ApiError::BadRequest)?
        .len() as u32;
    Ok(count.saturating_sub(consumed).max(1))
}

/// [`update`] で値が変わりうる予定 (変更履歴 #165 の記録先)。
/// 「この回以降」なら同じシリーズの対象回以降のすべての回、それ以外は対象の回だけ。
/// [`update`] の前に読み、更新前のスナップショットを取るのに使う
pub async fn affected_ids(
    conn: &mut PgConnection,
    guild: &str,
    id: i32,
    scope: ChangeScope,
) -> Result<Vec<i32>, ApiError> {
    if scope != ChangeScope::Future {
        return Ok(vec![id]);
    }
    let mut ids: Vec<i32> = sqlx::query_scalar(
        "SELECT e.id FROM events e JOIN events t ON t.guild_id = e.guild_id AND t.series_id = e.series_id
         WHERE t.guild_id = $1 AND t.id = $2 AND e.original_start_at >= t.original_start_at",
    )
    .bind(guild)
    .bind(id)
    .fetch_all(conn)
    .await?;
    if !ids.contains(&id) {
        ids.push(id);
    }
    Ok(ids)
}

/// 更新で「変更前から付いていた」とみなす通知メンション (#459)。これに含まれるものは
/// 権限・存在の検証をし直さない ([`crate::models::notification_mentions::added`])。
///
/// [`update`] が書き込む先の回すべてに既に付いているものに限る。「この回以降」は後続の回と
/// シリーズのひな形にも書き込むので、対象回以降のどの回にも、変更前のひな形にも付いているものだけを
/// 引き継ぐ (一部の回にだけ付いているメンションを他の回へ広げる場合は検証する)。単発の予定を繰り返しにする更新は新しい回を作るので、
/// 何も引き継がない扱いにして、付いているメンションを全て検証する
pub async fn retained_mentions(
    conn: &mut PgConnection,
    guild: &str,
    id: i32,
    input: &EventInput,
) -> Result<Vec<NotificationMention>, ApiError> {
    let ids = affected_ids(conn, guild, id, input.scope).await?;
    // 「この回以降」でも、個別に変更した回 (例外) は自分の値を保つので書き込み先に含めない
    let rows: Vec<(serde_json::Value, bool)> = sqlx::query_as(
        "SELECT notification_mentions, series_id IS NOT NULL FROM events e
         WHERE guild_id=$1 AND id=ANY($2) AND deleted_at IS NULL
           AND (id=$3 OR NOT EXISTS (
               SELECT 1 FROM event_series_exceptions x WHERE x.event_id = e.id))",
    )
    .bind(guild)
    .bind(&ids)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let creates_series = input.recurrence.as_ref().is_some_and(Rule::enabled)
        && rows.iter().all(|(_, in_series)| !in_series);
    if rows.is_empty() || creates_series {
        return Ok(Vec::new());
    }
    // 「この回以降」は新しいシリーズのひな形もこの値で作り直し、まだ展開していない先の回は
    // ひな形から作られる。展開済みの回だけでなく、変更前のひな形にも付いているものに限る
    // (ひな形に無いメンションは、先の回へ広げることになるので検証する)
    let template = if input.scope == ChangeScope::Future {
        let template: Option<Option<serde_json::Value>> = sqlx::query_scalar(
            "SELECT s.template->'notification_mentions' FROM events e
             JOIN event_series s ON s.id = e.series_id AND s.guild_id = e.guild_id
             WHERE e.guild_id=$1 AND e.id=$2",
        )
        .bind(guild)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        // ひな形にキーが無い (NULL) ときは何も引き継がない側に倒す
        template.map(|mentions| (mentions.unwrap_or_else(|| serde_json::json!([])), true))
    } else {
        None
    };
    let mut sets = rows
        .into_iter()
        .chain(template)
        .map(|(mentions, _)| serde_json::from_value::<Vec<NotificationMention>>(mentions));
    let Some(Ok(mut retained)) = sets.next() else {
        return Ok(Vec::new());
    };
    for set in sets {
        let Ok(set) = set else {
            return Ok(Vec::new());
        };
        retained.retain(|mention| set.contains(mention));
    }
    Ok(retained)
}

/// Someは繰り返し操作を処理済み、Noneは従来の単発更新へ進む。
pub async fn update(
    conn: &mut PgConnection,
    guild: &str,
    id: i32,
    input: &EventInput,
    actor: &str,
) -> Result<Option<EventRow>, ApiError> {
    update_with_actor(conn, guild, id, input, Some(actor)).await
}

pub async fn update_with_actor(
    conn: &mut PgConnection,
    guild: &str,
    id: i32,
    input: &EventInput,
    actor: Option<&str>,
) -> Result<Option<EventRow>, ApiError> {
    let mut input = input.clone();
    if input.notification_mentions.is_none() {
        let mentions: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT notification_mentions FROM events WHERE guild_id=$1 AND id=$2",
        )
        .bind(guild)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        input.notification_mentions =
            mentions.map(|v| serde_json::from_value(v).unwrap_or_default());
    }
    let input = &input;
    let series = store::lock_for_event(conn, guild, id).await?;
    let Some(series) = series else {
        if input.recurrence.as_ref().is_some_and(Rule::enabled) {
            let old = events::find_by_id_for_update(conn, guild, id)
                .await?
                .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
            if old.discord_scheduled_event_id.is_some() {
                return Err(ApiError::BadRequest(
                    "Discordイベント連携を解除してから繰り返しを設定してください".into(),
                ));
            }
            let row =
                events::update_with_actor(&mut *conn, guild, id, input, actor, now_jst()).await?;
            attach_created_with_actor(conn, guild, id, input, actor).await?;
            return Ok(row);
        }
        return Ok(None);
    };
    validate_recurring_fields(input)?;
    let info = store::info(conn, guild, id)
        .await?
        .ok_or_else(|| ApiError::Conflict("予定が変更されました".into()))?;
    if input.scope == ChangeScope::This {
        if input.recurrence.as_ref().is_some_and(|r| {
            r.rrule(series.start_at).ok().as_deref() != Some(series.rrule.as_str())
        }) {
            return Err(ApiError::BadRequest(
                "繰り返し条件の変更は「この回以降」を選択してください".into(),
            ));
        }
        let row = events::update_with_actor(&mut *conn, guild, id, input, actor, now_jst()).await?;
        store::record_exception(conn, guild, id, false).await?;
        return Ok(row);
    }
    check_version(&series, input.expected_series_version)?;
    if input.recurrence.as_ref().is_none_or(Rule::enabled)
        && input.start_at.date() < info.original_start_at.date()
    {
        let previous = recurrence::between(
            &series.rrule,
            series.start_at,
            series.start_at,
            info.original_start_at,
        )
        .map_err(ApiError::BadRequest)?;
        if previous
            .last()
            .is_some_and(|start| input.start_at.date() <= start.date())
        {
            return Err(ApiError::BadRequest("過去の開催枠と重なるため、この回以降をこの日へ移動できません。別の開始日か「この回のみ」を選択してください".into()));
        }
    }
    let previous_rule: Rule =
        serde_json::from_value(series.recurrence.clone()).map_err(anyhow::Error::from)?;
    let mut rule: Rule = input
        .recurrence
        .clone()
        .unwrap_or_else(|| previous_rule.clone());
    // フォームで回数を変えなかった場合、既に消費した開催枠を回数から引く。
    let previous_count = match previous_rule.ending() {
        Some(Ending::Count { count }) => Some(*count),
        _ => None,
    };
    if let (Some(previous_count), Some(Ending::Count { count })) =
        (previous_count, rule.ending_mut())
        && *count == previous_count
    {
        *count = remaining_count(&series, info.original_start_at, *count)?;
    }
    if input.recurrence.is_none() && input.start_at.date() != info.original_start_at.date() {
        let shift = (input.start_at.date() - info.original_start_at.date()).num_days();
        match &mut rule {
            Rule::Weekly { weekdays, .. } | Rule::Biweekly { weekdays, .. } => {
                for day in weekdays {
                    *day = (i64::from(*day) + shift).rem_euclid(7) as u8;
                }
            }
            // 毎月は日付・週の順番を移動量だけずらす。範囲を外れる値は推測せず、条件の明示を求める。
            Rule::MonthlyDate { days, .. } => {
                let shift =
                    i64::from(input.start_at.day()) - i64::from(info.original_start_at.day());
                *days = shift_values(days, shift, 1..=31)?;
            }
            Rule::MonthlyWeekday { nths, weekdays, .. } => {
                let nth = |d: NaiveDateTime| i64::from((d.day() - 1) / 7 + 1);
                *nths = shift_values(
                    nths,
                    nth(input.start_at) - nth(info.original_start_at),
                    1..=5,
                )?;
                let shift = i64::from(input.start_at.weekday().num_days_from_monday())
                    - i64::from(info.original_start_at.weekday().num_days_from_monday());
                for day in weekdays {
                    *day = (i64::from(*day) + shift).rem_euclid(7) as u8;
                }
            }
            _ => (),
        }
    }
    if rule.enabled() {
        rule.rrule(input.start_at).map_err(ApiError::BadRequest)?;
    }
    sqlx::query("UPDATE event_series SET end_before=$2,version=version+1,updated_at=$3,updated_by=$4 WHERE id=$1")
        .bind(series.id).bind(info.original_start_at).bind(now_jst()).bind(actor).execute(&mut *conn).await?;
    let next = if rule.enabled() {
        let mut next = store::create_series(
            conn,
            guild,
            template(input)?,
            &rule,
            input.start_at,
            input.end_at,
            series.created_by.as_deref(),
            series.created_at,
        )
        .await?;
        next.updated_at = Some(now_jst());
        next.updated_by = actor.map(str::to_owned);
        // 選んだ回は予定 ID のまま新シリーズに移るので、版を 1 から始めると分割前の画面が持つ旧シリーズの版と
        // 一致して競合チェックを素通りしてしまう (#457)。旧シリーズの更新後の版を引き継ぎ、古い版とは必ず食い違わせる
        next.version = series.version + 1;
        sqlx::query(
            "UPDATE event_series SET updated_at=$2,updated_by=$3,is_creation=false,version=$4 WHERE id=$1",
        )
        .bind(next.id)
        .bind(next.updated_at)
        .bind(&next.updated_by)
        .bind(next.version)
        .execute(&mut *conn)
        .await?;
        Some(next)
    } else {
        None
    };
    let rows: Vec<(i32,NaiveDateTime,bool,bool)> = sqlx::query_as("SELECT e.id,e.original_start_at,EXISTS(SELECT 1 FROM event_series_exceptions x WHERE x.event_id=e.id),EXISTS(SELECT 1 FROM event_attachments a WHERE a.event_id=e.id) FROM events e WHERE e.series_id=$1 AND e.original_start_at >= $2 ORDER BY e.original_start_at FOR UPDATE")
        .bind(series.id).bind(info.original_start_at).fetch_all(&mut *conn).await?;
    let cancelled: Vec<NaiveDateTime> = sqlx::query_scalar("SELECT original_start_at FROM event_series_exceptions WHERE series_id=$1 AND original_start_at >= $2 AND event_id IS NULL")
        .bind(series.id).bind(info.original_start_at).fetch_all(&mut *conn).await?;
    // 日付の照合も一度だけ展開する。通常回・例外を配列にまとめ、SQL往復を開催数に比例させない。
    let mut starts_by_day = std::collections::HashMap::new();
    if let Some(next) = &next {
        let last = rows
            .iter()
            .map(|r| r.1)
            .chain(cancelled.iter().copied())
            .max()
            .unwrap_or(next.start_at)
            .max(next.start_at);
        let to = last
            .date()
            .succ_opt()
            .and_then(|d| d.and_hms_opt(0, 0, 0))
            .ok_or_else(|| ApiError::BadRequest("開催日時が範囲外です".into()))?;
        for start in recurrence::between(&next.rrule, next.start_at, next.start_at, to)
            .map_err(ApiError::BadRequest)?
        {
            starts_by_day.insert(start.date(), start);
        }
    }
    let mut used_starts = std::collections::HashSet::new();
    let mut migrated = Vec::new();
    let mut starts = Vec::new();
    let mut ends = Vec::new();
    let mut exceptions = Vec::new();
    let mut detached = Vec::new();
    let mut deleted = Vec::new();
    for (event, original, exception, attachments) in &rows {
        let new_start = if *event == id {
            Some(input.start_at)
        } else {
            starts_by_day.get(&original.date()).copied()
        };
        let new_start = new_start.filter(|start| used_starts.insert(*start));
        if let (Some(_), Some(start)) = (&next, new_start) {
            migrated.push(*event);
            starts.push(start);
            ends.push(
                start
                    .checked_add_signed(input.end_at - input.start_at)
                    .ok_or_else(|| ApiError::BadRequest("開催終了日時が範囲外です".into()))?,
            );
            if *exception && *event != id {
                exceptions.push(*event);
            }
        } else if *event == id || *exception || *attachments {
            detached.push(*event);
        } else {
            deleted.push(*event);
        }
    }
    let mut cancelled_starts = Vec::new();
    for original in cancelled {
        if let Some(start) = starts_by_day.get(&original.date()) {
            if used_starts.contains(start) {
                return Err(ApiError::BadRequest(
                    "移動先は中止済みの開催日です。別の開始日を指定してください".into(),
                ));
            }
            cancelled_starts.push(*start);
        }
    }
    let affected: Vec<_> = rows.iter().map(|r| r.0).collect();
    sqlx::query("DELETE FROM event_series_exceptions WHERE event_id=ANY($1)")
        .bind(&affected)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "UPDATE events SET series_id=NULL,original_start_at=NULL WHERE guild_id=$1 AND id=ANY($2)",
    )
    .bind(guild)
    .bind(&detached)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM events WHERE guild_id=$1 AND id=ANY($2)")
        .bind(guild)
        .bind(&deleted)
        .execute(&mut *conn)
        .await?;
    if detached.contains(&id) {
        events::update_with_actor(&mut *conn, guild, id, input, actor, now_jst()).await?;
    }
    if let Some(next) = next {
        // 例外は日時・共通項目をそのまま保持し、通常回だけ新しいフォーム値を反映する。
        sqlx::query("UPDATE events e SET series_id=$2,original_start_at=slots.start_at,
            name=CASE WHEN e.id=ANY($6) THEN e.name ELSE $7 END,
            description=CASE WHEN e.id=ANY($6) THEN e.description ELSE $8 END,
            location=CASE WHEN e.id=ANY($6) THEN e.location ELSE $9 END,
            notifications=CASE WHEN e.id=ANY($6) THEN e.notifications ELSE $10 END,
            notification_mentions=CASE WHEN e.id=ANY($6) THEN e.notification_mentions ELSE COALESCE($11,e.notification_mentions) END,
            color=CASE WHEN e.id=ANY($6) THEN e.color ELSE $12 END,
            is_all_day=CASE WHEN e.id=ANY($6) THEN e.is_all_day ELSE $13 END,
            start_at=CASE WHEN e.id=ANY($6) THEN e.start_at ELSE slots.start_at END,
            end_at=CASE WHEN e.id=ANY($6) THEN e.end_at ELSE slots.end_at END,
            updated_by=CASE WHEN e.id=ANY($6) THEN e.updated_by ELSE $14 END,
            updated_at=CASE WHEN e.id=ANY($6) THEN e.updated_at ELSE $15 END
            FROM UNNEST($3::int[],$4::timestamp[],$5::timestamp[]) slots(id,start_at,end_at)
            WHERE e.guild_id=$1 AND e.id=slots.id")
            .bind(guild).bind(next.id).bind(&migrated).bind(&starts).bind(&ends).bind(&exceptions)
            .bind(&input.name).bind(&input.description).bind(input.normalized_location())
            .bind(crate::models::notifications::Notification::encode_unique(&input.notifications))
            .bind(input.notification_mentions.as_ref().map(sqlx::types::Json))
            .bind(&input.color).bind(input.is_all_day).bind(actor).bind(now_jst())
            .execute(&mut *conn).await?;
        sqlx::query(
            "INSERT INTO event_series_exceptions(series_id,original_start_at,event_id)
            SELECT series_id,original_start_at,id FROM events WHERE guild_id=$1 AND id=ANY($2)",
        )
        .bind(guild)
        .bind(&exceptions)
        .execute(&mut *conn)
        .await?;
        sqlx::query("UPDATE event_series SET version=version+$2 WHERE id=$1")
            .bind(next.id)
            .bind(exceptions.len() as i32)
            .execute(&mut *conn)
            .await?;
        sqlx::query(
            "INSERT INTO event_series_exceptions(series_id,original_start_at)
            SELECT $1,start_at FROM UNNEST($2::timestamp[]) start_at ON CONFLICT DO NOTHING",
        )
        .bind(next.id)
        .bind(&cancelled_starts)
        .execute(&mut *conn)
        .await?;
        store::fill(
            conn,
            &next,
            now_jst(),
            now_jst() + Duration::days(recurrence::LOOKAHEAD_DAYS + 1),
        )
        .await?;
    }
    events::find_by_id_for_update(conn, guild, id)
        .await
        .map_err(Into::into)
}

/// 予定を削除する前のシリーズ側の処理。戻り値は「この回以降」の削除だったか。
///
/// - この回のみ (`false`): 開催枠を「中止」として記録する。対象の回は呼び出し側がゴミ箱 (#159) に入れる
/// - この回以降 (`true`): シリーズを打ち切り、後続の回を消す。対象の回も呼び出し側が行ごと消す
///   ([`events::delete_permanently`]。まとめて消える操作なので、ゴミ箱には入れない)
///
/// 単発の予定は何もせず `false`
pub async fn before_delete(
    conn: &mut PgConnection,
    guild: &str,
    id: i32,
    options: &DeleteOptions,
) -> Result<bool, ApiError> {
    let Some(series) = store::lock_for_event(conn, guild, id).await? else {
        return Ok(false);
    };
    if options.scope == ChangeScope::This {
        store::record_exception(conn, guild, id, true).await?;
        return Ok(false);
    }
    check_version(&series, options.expected_series_version)?;
    let info = store::info(conn, guild, id)
        .await?
        .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
    sqlx::query("UPDATE event_series SET end_before=$2,version=version+1 WHERE id=$1")
        .bind(series.id)
        .bind(info.original_start_at)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM events WHERE series_id=$1 AND original_start_at >= $2 AND id<>$3")
        .bind(series.id)
        .bind(info.original_start_at)
        .bind(id)
        .execute(conn)
        .await?;
    Ok(true)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PreviewInput {
    /// この回以降の編集時のみ指定。変更していない回数条件から消費済み枠を引く。
    pub event_id: Option<i32>,
    pub start_at: NaiveDateTime,
    #[schema(value_type=Object)]
    pub recurrence: Rule,
}

pub async fn preview_dates(
    pool: &sqlx::PgPool,
    guild: &str,
    input: &PreviewInput,
) -> Result<Vec<NaiveDateTime>, ApiError> {
    let mut rule = input.recurrence.clone();
    if let Some(id) = input.event_id {
        let current: Option<(NaiveDateTime, sqlx::types::Json<serde_json::Value>)> = sqlx::query_as("SELECT e.original_start_at,to_jsonb(s) FROM events e JOIN event_series s ON s.id=e.series_id WHERE e.guild_id=$1 AND e.id=$2")
            .bind(guild).bind(id).fetch_optional(pool).await?;
        if let Some((original, value)) = current {
            let series: Series = serde_json::from_value(value.0).map_err(anyhow::Error::from)?;
            let previous_rule: Rule =
                serde_json::from_value(series.recurrence.clone()).map_err(anyhow::Error::from)?;
            let previous_count = match previous_rule.ending() {
                Some(Ending::Count { count }) => Some(*count),
                _ => None,
            };
            if let (Some(previous_count), Some(Ending::Count { count })) =
                (previous_count, rule.ending_mut())
                && *count == previous_count
            {
                *count = remaining_count(&series, original, *count)?;
            }
        } else if events::find_by_id(pool, guild, id).await?.is_none() {
            return Err(ApiError::NotFound("event not found".into()));
        }
    }
    recurrence::preview(&rule, input.start_at).map_err(ApiError::BadRequest)
}

#[utoipa::path(tag="events",request_body=PreviewInput,responses((status=200,body=Vec<NaiveDateTime>)))]
#[post("/{guild_id}/recurrence/preview")]
pub async fn preview(
    member: crate::routes::GuildMember,
    input: actix_web::web::Json<PreviewInput>,
    state: actix_web::web::Data<crate::state::AppState>,
) -> Result<actix_web::web::Json<Vec<NaiveDateTime>>, ApiError> {
    crate::routes::events::ensure_can_edit(&state.pool, &member).await?;
    Ok(actix_web::web::Json(
        preview_dates(&state.pool, member.guild_id(), &input).await?,
    ))
}

#[utoipa::path(tag="admin",request_body=PreviewInput,responses((status=200,body=Vec<NaiveDateTime>)))]
#[post("/guilds/{guild_id}/events/recurrence/preview")]
pub async fn admin_preview(
    _admin: crate::admin::AdminUser,
    path: actix_web::web::Path<String>,
    state: actix_web::web::Data<crate::state::AppState>,
    input: actix_web::web::Json<PreviewInput>,
) -> Result<actix_web::web::Json<Vec<NaiveDateTime>>, ApiError> {
    Ok(actix_web::web::Json(
        preview_dates(&state.pool, &path, &input).await?,
    ))
}

fn shift_values(
    values: &[u8],
    shift: i64,
    range: std::ops::RangeInclusive<i64>,
) -> Result<Vec<u8>, ApiError> {
    values
        .iter()
        .map(|value| {
            let value = i64::from(*value) + shift;
            range.contains(&value).then_some(value as u8)
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            ApiError::BadRequest(
                "移動先に合わせて毎月の条件を変更できません。繰り返しの設定で条件を指定してください"
                    .into(),
            )
        })
}
