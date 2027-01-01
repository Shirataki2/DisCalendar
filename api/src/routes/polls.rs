//! ログイン済みのギルドメンバーだけが日程調整を閲覧・投票できる。
use super::{
    GuildMember,
    events::{create_for_member, ensure_can_edit},
};
use crate::{
    error::{ApiError, ErrorBody},
    models::{
        event_links,
        events::{Event, EventInput},
        guilds,
        polls::{self, Confirmation, Poll, PollDetail, PollInput},
    },
    state::AppState,
};
use actix_web::{HttpResponse, delete, get, post, put, web};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

#[derive(Deserialize, IntoParams)]
pub struct PollPath {
    #[allow(dead_code)]
    pub guild_id: String,
    pub poll_id: i32,
}
#[derive(Deserialize, ToSchema)]
pub struct VersionInput {
    pub expected_version: i32,
}
#[derive(Deserialize, ToSchema)]
pub struct VoteInput {
    pub option_id: i32,
    pub answer: String,
}
#[derive(Deserialize, ToSchema)]
pub struct ConfirmInput {
    pub option_id: i32,
    pub expected_version: i32,
    pub event: EventInput,
}
#[derive(serde::Serialize, ToSchema)]
pub struct PollResult {
    pub poll: PollDetail,
    /// 案内投稿に失敗しても保存結果は成功として返す。
    pub announcement: String,
}
#[derive(serde::Serialize, ToSchema)]
pub struct ConfirmResult {
    pub event: Event,
    pub announcement: String,
}

#[utoipa::path(tag="polls", params(("guild_id"=String,Path)), responses((status=200,body=Vec<Poll>),(status=403,body=ErrorBody)))]
#[get("/{guild_id}")]
pub async fn list(
    member: GuildMember,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<Poll>>, ApiError> {
    Ok(web::Json(
        polls::list(&state.pool, member.guild_id()).await?,
    ))
}
#[utoipa::path(tag="polls", params(PollPath), responses((status=200,body=PollDetail),(status=404,body=ErrorBody)))]
#[get("/{guild_id}/{poll_id}")]
pub async fn detail(
    member: GuildMember,
    path: web::Path<PollPath>,
    state: web::Data<AppState>,
) -> Result<web::Json<PollDetail>, ApiError> {
    Ok(web::Json(
        polls::detail(
            &state.pool,
            member.guild_id(),
            path.poll_id,
            &member.user.discord_user_id,
        )
        .await?,
    ))
}
#[utoipa::path(tag="polls", params(("guild_id"=String,Path)),request_body=PollInput,responses((status=201,body=PollResult)))]
#[post("/{guild_id}")]
pub async fn create(
    member: GuildMember,
    body: web::Json<PollInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    ensure_can_edit(&state.pool, &member).await?;
    let poll = polls::save(
        &state.pool,
        member.guild_id(),
        &member.user.discord_user_id,
        None,
        &body,
    )
    .await?;
    let announcement = announce(&state, &poll, None).await;
    Ok(HttpResponse::Created().json(PollResult { poll, announcement }))
}
#[utoipa::path(tag="polls",params(PollPath),request_body=PollInput,responses((status=200,body=PollDetail)))]
#[put("/{guild_id}/{poll_id}")]
pub async fn update(
    member: GuildMember,
    path: web::Path<PollPath>,
    body: web::Json<PollInput>,
    state: web::Data<AppState>,
) -> Result<web::Json<PollDetail>, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, &member).await?;
    let poll = polls::save(
        &state.pool,
        member.guild_id(),
        &member.user.discord_user_id,
        Some(path.poll_id),
        &body,
    )
    .await?;
    Ok(web::Json(poll))
}
#[utoipa::path(tag="polls",params(PollPath),request_body=VoteInput,responses((status=204),(status=409,body=ErrorBody)))]
#[put("/{guild_id}/{poll_id}/vote")]
pub async fn vote(
    member: GuildMember,
    path: web::Path<PollPath>,
    body: web::Json<VoteInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    polls::vote(
        &state.pool,
        member.guild_id(),
        path.poll_id,
        body.option_id,
        &member.user.discord_user_id,
        &body.answer,
    )
    .await?;
    Ok(HttpResponse::NoContent().finish())
}
#[utoipa::path(tag="polls",params(PollPath),request_body=VersionInput,responses((status=204)))]
#[post("/{guild_id}/{poll_id}/close")]
pub async fn close(
    member: GuildMember,
    path: web::Path<PollPath>,
    body: web::Json<VersionInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, &member).await?;
    let mut tx = state.pool.begin().await?;
    polls::lock(&mut tx, member.guild_id(), path.poll_id)
        .await?
        .check_version(body.expected_version)?;
    sqlx::query("UPDATE schedule_polls SET status='closed',version=version+1 WHERE id=$1")
        .bind(path.poll_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(HttpResponse::NoContent().finish())
}
#[utoipa::path(tag="polls",params(PollPath),responses((status=204)))]
#[delete("/{guild_id}/{poll_id}")]
pub async fn remove(
    member: GuildMember,
    path: web::Path<PollPath>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let _writer = event_links::lock_writer(&state.pool, member.guild_id()).await?;
    ensure_can_edit(&state.pool, &member).await?;
    let mut tx = state.pool.begin().await?;
    polls::lock(&mut tx, member.guild_id(), path.poll_id).await?;
    sqlx::query("DELETE FROM schedule_polls WHERE id=$1")
        .bind(path.poll_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(HttpResponse::NoContent().finish())
}
#[utoipa::path(tag="polls",params(PollPath),request_body=ConfirmInput,responses((status=201,body=ConfirmResult),(status=409,body=ErrorBody)))]
#[post("/{guild_id}/{poll_id}/confirm")]
pub async fn confirm(
    member: GuildMember,
    path: web::Path<PollPath>,
    body: web::Json<ConfirmInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let confirmation = Confirmation {
        poll_id: path.poll_id,
        option_id: body.option_id,
        expected_version: body.expected_version,
    };
    let event = create_for_member(&member, &body.event, &state, Some(&confirmation)).await?;
    // 保存後の案内失敗で再確定させない。
    let announcement = match polls::detail(
        &state.pool,
        member.guild_id(),
        path.poll_id,
        &member.user.discord_user_id,
    )
    .await
    {
        Ok(poll) => announce(&state, &poll, Some(&event)).await,
        Err(err) => {
            tracing::warn!(error=%err,"poll saved but announcement unavailable");
            "failed".into()
        }
    };
    Ok(HttpResponse::Created().json(ConfirmResult {
        event,
        announcement,
    }))
}
/// 案内を投稿する。`confirmed` は確定してできた予定 (作成時の案内では `None`)
async fn announce(state: &AppState, poll: &PollDetail, confirmed: Option<&Event>) -> String {
    let result: Result<&str, ApiError> = async {
        let config = guilds::get_config(&state.pool, &poll.poll.guild_id).await?;
        let Some(channel) = config.poll_destination() else {
            return Ok("not_configured");
        };
        let locale = crate::i18n::Locale::resolve(&config.locale);
        let body = if let Some(event) = confirmed {
            confirmed_announcement(locale, &poll.poll.title, event, &state.site_base_url)
        } else {
            let label = locale.text(
                "日程調整への回答をお願いします",
                "Please respond to the scheduling poll",
            );
            let deadline = poll
                .poll
                .deadline
                .map(|d| locale.datetime(d))
                .unwrap_or_else(|| locale.text("なし", "None").into());
            let url = format!(
                "{}/dashboard/{}/polls/{}",
                state.site_base_url, poll.poll.guild_id, poll.poll.id
            );
            announcement(locale, poll, label, &deadline, &url)
        };
        state.discord.post_poll_announcement(channel, &body).await?;
        Ok("sent")
    }
    .await;
    match result {
        Ok(status) => status.into(),
        Err(err) => {
            tracing::warn!(poll_id=poll.poll.id,error=%err,"poll announcement failed");
            "failed".into()
        }
    }
}

fn announcement(
    locale: crate::i18n::Locale,
    poll: &PollDetail,
    label: &str,
    deadline: &str,
    url: &str,
) -> serde_json::Value {
    let description = if locale == crate::i18n::Locale::En {
        format!(
            "{} {} · Deadline: {deadline}",
            locale.count(poll.options.len()),
            if poll.options.len() == 1 {
                "option"
            } else {
                "options"
            }
        )
    } else {
        format!("候補 {} 件・締切 {deadline}", poll.options.len())
    };
    serde_json::json!({ "allowed_mentions": { "parse": [] }, "embeds": [{ "title": format!("{label}: {}", poll.poll.title), "url": url, "description": description, "color": 5793266 }] })
}

/// 確定の案内 (#543)。Discord だけを見ている人にも、いつに決まったかが分かるようにする。リンク先は予定の詳細
fn confirmed_announcement(
    locale: crate::i18n::Locale,
    poll_title: &str,
    event: &Event,
    site_base_url: &str,
) -> serde_json::Value {
    let mut fields = Vec::new();
    // 確定のときに予定名を変えていなければ、題名と同じ名前を繰り返さない (プッシュ通知と同じ)
    if event.name != poll_title {
        fields
            .push(serde_json::json!({ "name": locale.text("予定", "Event"), "value": event.name }));
    }
    fields.push(serde_json::json!({
        "name": locale.text("日時", "Date/time"),
        "value": crate::discord_datetime::format_date_range_with_weekday(
            event.is_all_day,
            event.start_at,
            event.end_at,
            locale,
        ),
    }));
    let label = locale.text("日程が確定しました", "Schedule confirmed");
    serde_json::json!({ "allowed_mentions": { "parse": [] }, "embeds": [{
        "title": format!("{label}: {poll_title}"),
        "url": format!(
            "{site_base_url}/dashboard/{}?date={}&event={}",
            event.guild_id,
            event.start_at.format("%Y-%m-%d"),
            event.id
        ),
        "color": 5793266,
        "fields": fields,
    }] })
}

#[cfg(test)]
mod locale_tests {
    use super::*;
    use crate::i18n::Locale;
    #[sqlx::test(migrations = "./migrations")]
    async fn announcement_preserves_title_and_localizes_count_and_deadline(pool: sqlx::PgPool) {
        let start = "2099-12-31T21:00:00".parse().unwrap();
        let end = "2099-12-31T22:00:00".parse().unwrap();
        let input = PollInput {
            title: "日本語の予定".into(),
            description: None,
            deadline: Some(start),
            expected_version: None,
            options: vec![polls::OptionInput {
                id: None,
                start_at: start,
                end_at: end,
                is_all_day: false,
            }],
        };
        let poll = polls::save(&pool, "111", "333", None, &input)
            .await
            .unwrap();
        let english = announcement(
            Locale::En,
            &poll,
            "Please respond to the scheduling poll",
            &Locale::En.datetime(start),
            "https://example.com/poll",
        );
        assert_eq!(
            english["embeds"][0]["title"],
            "Please respond to the scheduling poll: 日本語の予定"
        );
        assert_eq!(
            english["embeds"][0]["description"],
            "1 option · Deadline: Dec 31, 2099 21:00 JST"
        );
        assert_eq!(english["allowed_mentions"]["parse"], serde_json::json!([]));
        let japanese = announcement(
            Locale::resolve("fr"),
            &poll,
            "日程調整への回答をお願いします",
            &Locale::Ja.datetime(start),
            "https://example.com/poll",
        );
        assert_eq!(
            japanese["embeds"][0]["description"],
            "候補 1 件・締切 2099/12/31 21:00 JST"
        );
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn confirmed_announcement_shows_the_chosen_time_and_links_to_the_event(
        pool: sqlx::PgPool,
    ) {
        let save_event = async |input: serde_json::Value| {
            let input: EventInput = serde_json::from_value(input).unwrap();
            let row = crate::models::events::create(&pool, "111", &input, input.start_at, "333")
                .await
                .unwrap();
            Event::from(row)
        };
        // 日をまたぐ時刻付きの予定。閲覧者のタイムゾーンと曜日で表示される形式にする
        let timed = save_event(serde_json::json!({
            "name": "新年会", "color": "#123456", "notifications": [],
            "start_at": "2026-08-23T22:00:00", "end_at": "2026-08-24T01:00:00",
        }))
        .await;
        let body = confirmed_announcement(Locale::Ja, "新年会", &timed, "https://example.com");
        let embed = &body["embeds"][0];
        assert_eq!(body["allowed_mentions"]["parse"], serde_json::json!([]));
        assert_eq!(embed["title"], "日程が確定しました: 新年会");
        assert_eq!(
            embed["url"],
            format!(
                "https://example.com/dashboard/111?date=2026-08-23&event={}",
                timed.id
            )
        );
        assert_eq!(
            embed["fields"],
            serde_json::json!([{
                "name": "日時",
                "value": "<t:1787490000:F> - <t:1787500800:F> (<t:1787490000:R>)",
            }])
        );
        // 候補数と締切は、決まった後は出さない
        assert!(embed.get("description").is_none());

        // 終日は JST の日付のまま曜日を付ける。予定名を変えて確定したら予定名も出す
        let all_day = save_event(serde_json::json!({
            "name": "合宿", "color": "#123456", "notifications": [], "is_all_day": true,
            "start_at": "2026-12-31T00:00:00", "end_at": "2027-01-02T00:00:00",
        }))
        .await;
        let body = confirmed_announcement(Locale::En, "候補日", &all_day, "https://example.com");
        assert_eq!(body["embeds"][0]["title"], "Schedule confirmed: 候補日");
        assert_eq!(
            body["embeds"][0]["fields"],
            serde_json::json!([
                { "name": "Event", "value": "合宿" },
                { "name": "Date/time", "value": "Thu, Dec 31, 2026 - Sat, Jan 02, 2027" },
            ])
        );
    }
}
