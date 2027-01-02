//! 日程調整。投票・締切・確定は親の行ロックで直列化する。
use chrono::{DateTime, NaiveDateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection, PgPool};
use utoipa::ToSchema;

use super::{events::EventInput, now_jst};
use crate::error::ApiError;

/// 回答してほしい人の上限 (#545)。web の `POLL_INVITEES_MAX` と揃える
pub const INVITEES_MAX: usize = 10;
/// 未回答の人への呼びかけの間隔 (分)。同じ日程調整では、誰が押してもこの間は 1 回だけ (#545)
pub const REMIND_INTERVAL_MINUTES: i32 = 60;

#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Poll {
    pub id: i32,
    pub guild_id: String,
    pub title: String,
    pub description: Option<String>,
    pub created_by: String,
    pub deadline: Option<NaiveDateTime>,
    pub status: String,
    pub confirmed_event_id: Option<i32>,
    pub version: i32,
    pub created_at: NaiveDateTime,
}
impl Poll {
    pub fn effective_status(&self) -> &str {
        if self.status == "open" && self.deadline.is_some_and(|d| d <= now_jst()) {
            "closed"
        } else {
            &self.status
        }
    }
    pub fn check_version(&self, version: i32) -> Result<(), ApiError> {
        if self.version != version || self.status == "confirmed" {
            return Err(ApiError::Conflict(
                "日程調整が更新済み、または確定済みです。読み直してください".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct PollOption {
    pub id: i32,
    pub poll_id: i32,
    pub start_at: NaiveDateTime,
    pub end_at: NaiveDateTime,
    pub is_all_day: bool,
    pub position: i32,
    pub yes: i64,
    pub maybe: i64,
    pub no: i64,
}
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Vote {
    pub option_id: i32,
    pub user_id: String,
    pub answer: String,
}
/// 回答してほしい人 (#545)。`answered` が候補の件数より少なければ未回答
#[derive(Debug, Serialize, FromRow, ToSchema)]
pub struct Invitee {
    pub user_id: String,
    /// 回答済みの候補の件数
    pub answered: i64,
}
#[derive(Serialize, ToSchema)]
pub struct PollDetail {
    #[serde(flatten)]
    pub poll: Poll,
    pub options: Vec<PollOption>,
    pub votes: Vec<Vote>,
    pub invitees: Vec<Invitee>,
    /// 次に呼びかけられる時刻。今すぐ呼びかけられるなら null
    pub next_reminder_at: Option<DateTime<Utc>>,
    pub current_user_id: String,
}
#[derive(Clone, Deserialize, ToSchema)]
pub struct OptionInput {
    pub id: Option<i32>,
    pub start_at: NaiveDateTime,
    pub end_at: NaiveDateTime,
    pub is_all_day: bool,
}
#[derive(Deserialize, ToSchema)]
pub struct PollInput {
    pub title: String,
    pub description: Option<String>,
    pub deadline: Option<NaiveDateTime>,
    pub options: Vec<OptionInput>,
    /// 回答してほしい人の Discord ユーザー ID (#545)。省略すると、更新では今の指定のまま、作成では指定なし
    #[serde(default)]
    pub invitee_ids: Option<Vec<String>>,
    pub expected_version: Option<i32>,
}
impl PollInput {
    pub fn validate(&self) -> Result<(), ApiError> {
        if self.title.trim().is_empty()
            || self.title.chars().count() > 32
            || self
                .description
                .as_ref()
                .is_some_and(|s| s.chars().count() > 1000)
        {
            return Err(ApiError::BadRequest(
                "タイトルは1〜32文字、説明は1000文字以内で入力してください".into(),
            ));
        }
        if !(1..=5).contains(&self.options.len()) {
            return Err(ApiError::BadRequest("候補は1〜5件にしてください".into()));
        }
        let mut ids = std::collections::HashSet::new();
        let mut dates = std::collections::HashSet::new();
        for o in &self.options {
            if o.end_at < o.start_at
                || (!o.is_all_day && o.end_at == o.start_at)
                || (o.is_all_day
                    && (o.start_at.time() != NaiveTime::MIN || o.end_at.time() != NaiveTime::MIN))
                || !dates.insert((o.start_at, o.end_at, o.is_all_day))
                || o.id.is_some_and(|id| !ids.insert(id))
            {
                return Err(ApiError::BadRequest(
                    "候補の日時・重複を確認してください。終日は開始・終了日の0時を指定します"
                        .into(),
                ));
            }
        }
        if self.deadline.is_some_and(|d| d <= now_jst()) {
            return Err(ApiError::BadRequest(
                "締切は未来の日時にしてください".into(),
            ));
        }
        self.validate_invitees()
    }
    fn validate_invitees(&self) -> Result<(), ApiError> {
        let ids = self.invitee_ids.as_deref().unwrap_or_default();
        if ids.len() > INVITEES_MAX {
            return Err(ApiError::BadRequest(
                "回答してほしい人は10人以内で指定してください".into(),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        // そのまま <@ID> としてメンションに使うので、数字だけの正しい ID に限る
        if ids.iter().any(|id| {
            id.parse::<u64>()
                .ok()
                .is_none_or(|n| n == 0 || n.to_string() != *id)
                || !seen.insert(id)
        }) {
            return Err(ApiError::BadRequest(
                "回答してほしい人の指定が不正です".into(),
            ));
        }
        Ok(())
    }
}

/// 保存で新しく指定する人だけを返す。前から指定していた人は、指定した時点で所属を確かめてあるので、
/// その人が退出しても、ほかの項目を編集できるようにする (予定のメンション #459 と同じ)
pub async fn added_invitees(
    pool: &PgPool,
    guild: &str,
    id: Option<i32>,
    input: &PollInput,
) -> Result<Vec<String>, ApiError> {
    let ids = input.invitee_ids.as_deref().unwrap_or_default();
    if ids.is_empty() {
        return Ok(vec![]);
    }
    let current: Vec<String> = sqlx::query_scalar(
        "SELECT i.user_id FROM schedule_poll_invitees i JOIN schedule_polls p ON p.id=i.poll_id WHERE p.guild_id=$1 AND p.id=$2",
    )
    .bind(guild)
    .bind(id)
    .fetch_all(pool)
    .await?;
    Ok(ids
        .iter()
        .filter(|id| !current.contains(id))
        .cloned()
        .collect())
}

pub async fn list(pool: &PgPool, guild: &str) -> Result<Vec<Poll>, ApiError> {
    let mut rows = sqlx::query_as::<_, Poll>(
        "SELECT * FROM schedule_polls WHERE guild_id=$1 ORDER BY id DESC LIMIT 100",
    )
    .bind(guild)
    .fetch_all(pool)
    .await?;
    for row in &mut rows {
        row.status = row.effective_status().to_owned();
    }
    Ok(rows)
}
pub async fn lock(conn: &mut PgConnection, guild: &str, id: i32) -> Result<Poll, ApiError> {
    sqlx::query_as("SELECT * FROM schedule_polls WHERE guild_id=$1 AND id=$2 FOR UPDATE")
        .bind(guild)
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or_else(|| ApiError::NotFound("日程調整が見つかりません".into()))
}
pub async fn detail(
    pool: &PgPool,
    guild: &str,
    id: i32,
    user: &str,
) -> Result<PollDetail, ApiError> {
    let mut tx = pool.begin().await?;
    let detail = detail_in(&mut tx, guild, id, user).await?;
    tx.commit().await?;
    Ok(detail)
}
async fn detail_in(
    conn: &mut PgConnection,
    guild: &str,
    id: i32,
    user: &str,
) -> Result<PollDetail, ApiError> {
    // 候補を編集している途中の状態を返さない。
    let mut poll: Poll =
        sqlx::query_as("SELECT * FROM schedule_polls WHERE guild_id=$1 AND id=$2 FOR SHARE")
            .bind(guild)
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| ApiError::NotFound("日程調整が見つかりません".into()))?;
    poll.status = poll.effective_status().to_owned();
    let options = sqlx::query_as("SELECT o.*, count(*) FILTER (WHERE v.answer='yes') AS yes, count(*) FILTER (WHERE v.answer='maybe') AS maybe, count(*) FILTER (WHERE v.answer='no') AS no FROM schedule_poll_options o LEFT JOIN schedule_poll_votes v ON v.option_id=o.id WHERE o.poll_id=$1 GROUP BY o.id ORDER BY o.position")
        .bind(id).fetch_all(&mut *conn).await?;
    let votes = sqlx::query_as("SELECT v.option_id, v.user_id, v.answer FROM schedule_poll_votes v JOIN schedule_poll_options o ON o.id=v.option_id WHERE o.poll_id=$1 ORDER BY v.user_id, o.position")
        .bind(id).fetch_all(&mut *conn).await?;
    let invitees = sqlx::query_as("SELECT i.user_id, count(o.id) AS answered FROM schedule_poll_invitees i LEFT JOIN schedule_poll_votes v ON v.user_id=i.user_id LEFT JOIN schedule_poll_options o ON o.id=v.option_id AND o.poll_id=i.poll_id WHERE i.poll_id=$1 GROUP BY i.user_id ORDER BY i.user_id")
        .bind(id).fetch_all(&mut *conn).await?;
    let next_reminder_at = next_reminder_at(conn, id).await?;
    Ok(PollDetail {
        poll,
        options,
        votes,
        invitees,
        next_reminder_at,
        current_user_id: user.into(),
    })
}
pub async fn save(
    pool: &PgPool,
    guild: &str,
    user: &str,
    id: Option<i32>,
    input: &PollInput,
) -> Result<PollDetail, ApiError> {
    input.validate()?;
    let mut tx = pool.begin().await?;
    let id = if let Some(id) = id {
        let poll = lock(&mut tx, guild, id).await?;
        poll.check_version(
            input
                .expected_version
                .ok_or_else(|| ApiError::BadRequest("expected_version is required".into()))?,
        )?;
        if poll.effective_status() != "open" {
            return Err(ApiError::Conflict(
                "締切済みの日程調整は編集できません".into(),
            ));
        }
        sqlx::query("UPDATE schedule_polls SET title=$2, description=$3, deadline=$4, version=version+1 WHERE id=$1")
            .bind(id).bind(&input.title).bind(&input.description).bind(input.deadline).execute(&mut *tx).await?;
        id
    } else {
        if input.options.iter().any(|o| o.id.is_some()) {
            return Err(ApiError::BadRequest("新規候補にIDは指定できません".into()));
        }
        sqlx::query_scalar("INSERT INTO schedule_polls (guild_id,title,description,created_by,deadline,created_at) VALUES ($1,$2,$3,$4,$5,$6) RETURNING id")
            .bind(guild).bind(&input.title).bind(&input.description).bind(user).bind(input.deadline).bind(now_jst()).fetch_one(&mut *tx).await?
    };
    // IDを保って未変更候補の回答を残す。変更した候補だけ回答をリセットする。
    let old: Vec<(i32, NaiveDateTime, NaiveDateTime, bool)> = sqlx::query_as(
        "SELECT id,start_at,end_at,is_all_day FROM schedule_poll_options WHERE poll_id=$1",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    for option in &input.options {
        if let Some(oid) = option.id
            && !old.iter().any(|o| o.0 == oid)
        {
            return Err(ApiError::BadRequest(
                "別の日程調整の候補は指定できません".into(),
            ));
        }
    }
    let retained: Vec<i32> = input
        .options
        .iter()
        .filter_map(|o| {
            o.id.filter(|id| old.contains(&(*id, o.start_at, o.end_at, o.is_all_day)))
        })
        .collect();
    sqlx::query("DELETE FROM schedule_poll_options WHERE poll_id=$1 AND NOT (id=ANY($2))")
        .bind(id)
        .bind(&retained)
        .execute(&mut *tx)
        .await?;
    for (position, option) in input.options.iter().enumerate() {
        if let Some(oid) = option.id.filter(|id| retained.contains(id)) {
            sqlx::query("UPDATE schedule_poll_options SET position=$2 WHERE id=$1")
                .bind(oid)
                .bind(position as i32)
                .execute(&mut *tx)
                .await?;
        } else {
            // 日時変更時は新しいIDにし、古い画面やDiscordボタンからの投票を拒否する。
            sqlx::query("INSERT INTO schedule_poll_options (poll_id,start_at,end_at,is_all_day,position) VALUES ($1,$2,$3,$4,$5)")
                .bind(id).bind(option.start_at).bind(option.end_at).bind(option.is_all_day).bind(position as i32).execute(&mut *tx).await?;
        }
    }
    if let Some(invitees) = &input.invitee_ids {
        sqlx::query(
            "DELETE FROM schedule_poll_invitees WHERE poll_id=$1 AND NOT (user_id=ANY($2))",
        )
        .bind(id)
        .bind(invitees)
        .execute(&mut *tx)
        .await?;
        sqlx::query("INSERT INTO schedule_poll_invitees (poll_id,user_id) SELECT $1,unnest($2::text[]) ON CONFLICT DO NOTHING")
            .bind(id)
            .bind(invitees)
            .execute(&mut *tx)
            .await?;
    }
    let detail = detail_in(&mut tx, guild, id, user).await?;
    tx.commit().await?;
    Ok(detail)
}

/// 次に呼びかけられる時刻。今すぐ呼びかけられるなら `None`
pub async fn next_reminder_at(
    conn: &mut PgConnection,
    id: i32,
) -> sqlx::Result<Option<DateTime<Utc>>> {
    sqlx::query_scalar(
        "SELECT reminded_at + make_interval(mins => $2) FROM schedule_poll_reminders WHERE poll_id=$1 AND reminded_at + make_interval(mins => $2) > now()",
    )
    .bind(id)
    .bind(REMIND_INTERVAL_MINUTES)
    .fetch_optional(conn)
    .await
}

/// 呼びかけてよいかの判定 (#545)
pub enum Reminder {
    /// 呼びかける。`reminded_at` は [`cancel_reminder`] で取り消すときの目印
    Ready {
        user_ids: Vec<String>,
        reminded_at: DateTime<Utc>,
    },
    Closed,
    NoUnanswered,
    TooSoon,
}

/// 呼びかけを予約する。送る前に時刻を記録するので、同時に押しても送るのは 1 回だけになる。
/// 送っていないと分かったら [`cancel_reminder`] で取り消す
pub async fn reserve_reminder(pool: &PgPool, guild: &str, id: i32) -> Result<Reminder, ApiError> {
    let mut tx = pool.begin().await?;
    let poll = lock(&mut tx, guild, id).await?;
    if poll.effective_status() != "open" {
        return Ok(Reminder::Closed);
    }
    let user_ids = crate::poll_invitees::unanswered(&mut tx, id).await?;
    if user_ids.is_empty() {
        return Ok(Reminder::NoUnanswered);
    }
    let reminded_at: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO schedule_poll_reminders AS r (poll_id,reminded_at) VALUES ($1,now())
         ON CONFLICT (poll_id) DO UPDATE SET reminded_at=EXCLUDED.reminded_at
         WHERE r.reminded_at <= now() - make_interval(mins => $2)
         RETURNING reminded_at",
    )
    .bind(id)
    .bind(REMIND_INTERVAL_MINUTES)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(reminded_at) = reminded_at else {
        return Ok(Reminder::TooSoon);
    };
    tx.commit().await?;
    Ok(Reminder::Ready {
        user_ids,
        reminded_at,
    })
}

/// 送れなかった呼びかけを取り消し、すぐにやり直せるようにする
pub async fn cancel_reminder(
    pool: &PgPool,
    id: i32,
    reminded_at: DateTime<Utc>,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM schedule_poll_reminders WHERE poll_id=$1 AND reminded_at=$2")
        .bind(id)
        .bind(reminded_at)
        .execute(pool)
        .await?;
    Ok(())
}
pub async fn vote(
    pool: &PgPool,
    guild: &str,
    id: i32,
    option: i32,
    user: &str,
    answer: &str,
) -> Result<(), ApiError> {
    use crate::poll_votes::VoteOutcome;
    match crate::poll_votes::vote(pool, guild, id, option, user, answer).await? {
        VoteOutcome::Saved => Ok(()),
        VoteOutcome::Closed => Err(ApiError::Conflict("投票は締め切られています".into())),
        VoteOutcome::NotFound => Err(ApiError::NotFound(
            "日程調整または候補が見つかりません".into(),
        )),
        VoteOutcome::InvalidAnswer => Err(ApiError::BadRequest(
            "回答はyes / maybe / noで指定してください".into(),
        )),
    }
}

#[derive(Clone, Deserialize, ToSchema)]
pub struct Confirmation {
    pub poll_id: i32,
    pub option_id: i32,
    pub expected_version: i32,
}
pub async fn validate_confirmation(
    conn: &mut PgConnection,
    guild: &str,
    confirmation: &Confirmation,
    event: &EventInput,
) -> Result<(), ApiError> {
    let poll = lock(conn, guild, confirmation.poll_id).await?;
    poll.check_version(confirmation.expected_version)?;
    let option: Option<(NaiveDateTime, NaiveDateTime, bool)> = sqlx::query_as(
        "SELECT start_at,end_at,is_all_day FROM schedule_poll_options WHERE poll_id=$1 AND id=$2",
    )
    .bind(poll.id)
    .bind(confirmation.option_id)
    .fetch_optional(conn)
    .await?;
    if option != Some((event.start_at, event.end_at, event.is_all_day))
        || event
            .recurrence
            .as_ref()
            .is_some_and(|r| !matches!(r, crate::recurrence::Rule::None))
    {
        return Err(ApiError::BadRequest(
            "確定する日時は選択した候補と揃え、繰り返しなしにしてください".into(),
        ));
    }
    Ok(())
}
/// 日程調整を確定済みにし、回答した人 (確定した本人 `actor` を除く) へのお知らせ (#526) を書く。
/// 予定の作成と同じトランザクションで呼ぶ (確定が失敗したら、お知らせも残らない)
pub async fn confirm(
    conn: &mut PgConnection,
    guild: &str,
    confirmation: &Confirmation,
    event: &EventInput,
    event_id: i32,
    actor: &str,
) -> Result<(), ApiError> {
    // 日程調整の行をロックするので、ここから確定までに回答は増えない
    validate_confirmation(conn, guild, confirmation, event).await?;
    sqlx::query("UPDATE schedule_polls SET status='confirmed',confirmed_event_id=$2,version=version+1 WHERE id=$1")
        .bind(confirmation.poll_id).bind(event_id).execute(&mut *conn).await?;
    crate::user_notifications::poll_confirmed(conn, guild, confirmation.poll_id, event_id, actor)
        .await?;
    Ok(())
}
