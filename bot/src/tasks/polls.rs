//! 日程調整の投票メッセージを投稿・更新する。Web回答・候補編集・締切も反映する。
use crate::{data::Data, error::BotError, models::now_jst, polls::custom_id};
use chrono::NaiveDateTime;
use poise::serenity_prelude::{
    self as serenity, ButtonStyle, ChannelId, CreateActionRow, CreateAllowedMentions, CreateButton,
    CreateEmbed, CreateMessage, EditMessage, MessageId, Nonce,
};
use sqlx::{Connection, FromRow, PgPool};
use std::time::Duration;

#[derive(FromRow)]
struct Poll {
    id: i32,
    guild_id: String,
    title: String,
    description: Option<String>,
    deadline: Option<NaiveDateTime>,
    status: String,
    confirmed_event_id: Option<i32>,
    discord_revision: i64,
    locale: String,
}
/// 確定してできた予定の今の日時
#[derive(FromRow)]
struct ConfirmedTime {
    start_at: NaiveDateTime,
    end_at: NaiveDateTime,
    is_all_day: bool,
}
#[derive(FromRow)]
struct OptionRow {
    id: i32,
    start_at: NaiveDateTime,
    end_at: NaiveDateTime,
    is_all_day: bool,
    yes: i64,
    maybe: i64,
    no: i64,
}
#[derive(FromRow)]
struct Post {
    channel_id: String,
    message_id: Option<String>,
    synced_revision: i64,
    closed: bool,
    next_attempt_at: NaiveDateTime,
}

pub async fn run_loop(ctx: serenity::Context, data: Data) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        if let Err(error) = tick(&ctx.http, &data).await {
            tracing::warn!(%error,"poll messages could not be refreshed");
        }
    }
}
async fn tick(http: &serenity::Http, data: &Data) -> Result<(), BotError> {
    let ids:Vec<i32>=sqlx::query_scalar(r#"
        SELECT p.id FROM schedule_polls p JOIN guilds g ON g.guild_id=p.guild_id
        LEFT JOIN schedule_poll_posts s ON s.poll_id=p.id
        WHERE COALESCE(s.next_attempt_at,'epoch') <= $1
        AND (s.message_id IS NOT NULL OR (p.status='open' AND (p.deadline IS NULL OR p.deadline>$1)))
        AND (s.poll_id IS NULL OR s.synced_revision<>p.discord_revision
             OR (NOT s.closed AND (p.status<>'open' OR p.deadline<=$1)))
        AND (s.message_id IS NOT NULL OR EXISTS (SELECT 1 FROM event_settings es WHERE es.guild_id=p.guild_id)
             OR EXISTS (SELECT 1 FROM guild_config gc WHERE gc.guild_id=p.guild_id AND gc.poll_channel_id IS NOT NULL))
        ORDER BY COALESCE(s.next_attempt_at,'epoch'),p.id LIMIT 20
    "#).bind(now_jst()).fetch_all(&data.pool).await?;
    // ponytail: 15秒ごとに最大20件を逐次処理。滞留が観測されたら同時送信を最大4件にする。
    for id in ids {
        let result = tokio::time::timeout(
            Duration::from_secs(20),
            sync_one(http, &data.pool, &data.site_base_url, id),
        )
        .await;
        if !matches!(result, Ok(Ok(()))) {
            tracing::warn!(poll_id=id,error=?result,"poll message failed; retry later");
            sqlx::query("UPDATE schedule_poll_posts SET next_attempt_at=$2 WHERE poll_id=$1")
                .bind(id)
                .bind(now_jst() + chrono::Duration::minutes(1))
                .execute(&data.pool)
                .await?;
        }
    }
    Ok(())
}
pub(crate) async fn sync_one(
    http: &serenity::Http,
    pool: &PgPool,
    base: &str,
    id: i32,
) -> Result<(), BotError> {
    // セッションロックは専用接続を閉じて解放する。APIの通常プールを外部通信中に占有しない。
    let mut guard = sqlx::PgConnection::connect_with(pool.connect_options().as_ref()).await?;
    let locked: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext('poll_message'),$1)")
            .bind(id)
            .fetch_one(&mut guard)
            .await?;
    if !locked {
        return Ok(());
    }
    let mut tx = pool.begin().await?;
    // 通知先更新と同じ順序でギルド→調整をロックし、更新中なら新しい設定を待つ。
    // ロックは送信内容を確定する短いトランザクションだけで保持する。
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext(guild_id)) FROM schedule_polls WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let poll:Option<Poll>=sqlx::query_as("SELECT p.*, g.locale FROM schedule_polls p JOIN guilds g ON g.guild_id=p.guild_id WHERE p.id=$1 FOR SHARE OF p")
        .bind(id).fetch_optional(&mut *tx).await?;
    let Some(poll) = poll else {
        return Ok(());
    };
    let closed =
        poll.status != "open" || poll.deadline.is_some_and(|deadline| deadline <= now_jst());
    let post: Option<Post> = sqlx::query_as("SELECT * FROM schedule_poll_posts WHERE poll_id=$1")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?;
    if closed && post.as_ref().is_none_or(|post| post.message_id.is_none()) {
        return Ok(());
    }
    if post.as_ref().is_some_and(|s| {
        s.next_attempt_at > now_jst()
            || (s.synced_revision == poll.discord_revision && s.closed == closed)
    }) {
        return Ok(());
    }
    let channel = if let Some(post) = post.as_ref().filter(|post| post.message_id.is_some()) {
        post.channel_id.clone()
    } else {
        // 日程調整専用の投稿先が無ければ予定の通知先 (#478)。api の GuildConfig::poll_destination と同じ決め方
        let channel: Option<String> = sqlx::query_scalar(
            "SELECT COALESCE((SELECT poll_channel_id FROM guild_config WHERE guild_id=$1),(SELECT channel_id FROM event_settings WHERE guild_id=$1 ORDER BY id LIMIT 1))",
        )
        .bind(&poll.guild_id)
        .fetch_one(&mut *tx)
        .await?;
        let Some(channel) = channel else {
            return Ok(());
        };
        sqlx::query("INSERT INTO schedule_poll_posts(poll_id,channel_id) VALUES ($1,$2) ON CONFLICT (poll_id) DO UPDATE SET channel_id=EXCLUDED.channel_id")
            .bind(id)
            .bind(&channel)
            .execute(&mut *tx)
            .await?;
        channel
    };
    let options:Vec<OptionRow>=sqlx::query_as("SELECT o.id,o.start_at,o.end_at,o.is_all_day,count(*) FILTER(WHERE v.answer='yes') AS yes,count(*) FILTER(WHERE v.answer='maybe') AS maybe,count(*) FILTER(WHERE v.answer='no') AS no FROM schedule_poll_options o LEFT JOIN schedule_poll_votes v ON v.option_id=o.id WHERE o.poll_id=$1 GROUP BY o.id ORDER BY o.position")
        .bind(id).fetch_all(&mut *tx).await?;
    // ゴミ箱に入った・完全に削除された予定の日時は出さない。変更は refresh_confirmed が revision で知らせる (#543)
    let confirmed: Option<ConfirmedTime> = sqlx::query_as(
        "SELECT start_at,end_at,is_all_day FROM events WHERE id=$1 AND deleted_at IS NULL",
    )
    .bind(poll.confirmed_event_id)
    .fetch_optional(&mut *tx)
    .await?;
    // 呼びかけは新しく投稿するときだけ。投稿の編集では通知が届かない (#545)
    let invitees = if post.as_ref().is_some_and(|post| post.message_id.is_some()) {
        vec![]
    } else {
        crate::poll_invitees::unanswered(&mut tx, id).await?
    };
    tx.commit().await?;
    let channel = ChannelId::new(
        channel
            .parse::<u64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| BotError::user("invalid poll channel"))?,
    );
    let (embed, components) = message(&poll, &options, confirmed.as_ref(), base, closed);
    let message_id = if let Some(message_id) = post.and_then(|p| p.message_id) {
        let message_id = MessageId::new(
            message_id
                .parse::<u64>()
                .map_err(|_| BotError::user("invalid poll message"))?,
        );
        match channel
            .edit_message(
                http,
                message_id,
                EditMessage::new()
                    .embed(embed)
                    .components(components)
                    .allowed_mentions(CreateAllowedMentions::new()),
            )
            .await
        {
            Ok(_) => message_id,
            // 管理者が投稿を削除した場合は復活させず、次の変更でも再投稿しない。
            Err(serenity::Error::Http(ref error))
                if error.status_code() == Some(serenity::http::StatusCode::NOT_FOUND) =>
            {
                sqlx::query(
                    "UPDATE schedule_poll_posts SET next_attempt_at='9999-12-31' WHERE poll_id=$1",
                )
                .bind(id)
                .execute(pool)
                .await?;
                return Ok(());
            }
            Err(error) => return Err(error.into()),
        }
    } else {
        // 同じnonceを短時間の再送に使う。Discordが受理してDB保存だけ失敗した場合も重複を抑える。
        channel
            .send_message(
                http,
                with_mentions(CreateMessage::new(), &poll, &invitees)
                    .embed(embed)
                    .components(components)
                    .nonce(Nonce::String(format!("poll:{id}")))
                    .enforce_nonce(true),
            )
            .await?
            .id
    };
    let updated=sqlx::query("UPDATE schedule_poll_posts SET message_id=$2,synced_revision=$3,closed=$4,next_attempt_at=$5 WHERE poll_id=$1")
        .bind(id).bind(message_id.to_string()).bind(poll.discord_revision).bind(closed).bind(now_jst()).execute(pool).await?;
    if updated.rows_affected() == 0 {
        // 送信中に日程調整が削除された場合は作った投稿も片付ける。
        channel.delete_message(http, message_id).await?;
    }
    Ok(())
}
/// 回答してほしい人へのメンションを付ける (#545)。embed の中では通知されないので本文に書き、
/// 通知する相手を指定した人に限る (題名・説明に書かれたメンションでは通知しない)
fn with_mentions(message: CreateMessage, poll: &Poll, invitees: &[String]) -> CreateMessage {
    let users: Vec<serenity::UserId> = invitees
        .iter()
        .filter_map(|id| id.parse::<std::num::NonZeroU64>().ok())
        .map(|id| serenity::UserId::new(id.get()))
        .collect();
    let message = message.allowed_mentions(CreateAllowedMentions::new().users(users));
    if invitees.is_empty() {
        return message;
    }
    message.content(format!(
        "{}\n{}",
        crate::poll_invitees::mentions(invitees),
        crate::i18n::Locale::resolve(&poll.locale).text(
            "日程調整への回答をお願いします。",
            "Please respond to this scheduling poll."
        )
    ))
}
fn message(
    poll: &Poll,
    options: &[OptionRow],
    confirmed: Option<&ConfirmedTime>,
    base: &str,
    closed: bool,
) -> (CreateEmbed, Vec<CreateActionRow>) {
    let locale = crate::i18n::Locale::resolve(&poll.locale);
    let status = if poll.status == "confirmed" {
        locale.text("確定済み", "Confirmed")
    } else if closed {
        locale.text("締切済み", "Closed")
    } else {
        locale.text("回答受付中", "Accepting responses")
    };
    let deadline = poll
        .deadline
        .map(|d| locale.datetime(d))
        .unwrap_or_else(|| locale.text("なし", "None").into());
    let confirmed = confirmed
        .map(|event| {
            crate::tr!(
                locale,
                "**決まった日時: {}**\n",
                "**Chosen time: {}**\n",
                crate::datetime::format_date_range_with_weekday(
                    event.is_all_day,
                    event.start_at,
                    event.end_at,
                    locale
                )
            )
        })
        .unwrap_or_default();
    let mut embed = CreateEmbed::new()
        .title(crate::tr!(
            locale,
            "日程調整: {}",
            "Scheduling poll: {}",
            poll.title
        ))
        .url(crate::dashboard_links::poll_url(
            base,
            &poll.guild_id,
            poll.id,
        ))
        .description(crate::tr!(
            locale,
            "{status}・締切: {deadline}\n{confirmed}{}",
            "{status} · Deadline: {deadline}\n{confirmed}{}",
            poll.description.as_deref().unwrap_or("")
        ))
        .colour(0x5865f2);
    let mut rows = Vec::new();
    for (index, option) in options.iter().enumerate() {
        let time = if option.is_all_day {
            format!(
                "{} - {} ({})",
                locale.date(option.start_at),
                locale.date(option.end_at),
                locale.text("終日", "All day")
            )
        } else {
            format!(
                "{} - {} JST",
                locale.datetime(option.start_at).trim_end_matches(" JST"),
                locale.datetime(option.end_at).trim_end_matches(" JST")
            )
        };
        embed = embed.field(
            crate::tr!(locale, "候補 {}: {time}", "Option {}: {time}", index + 1),
            crate::tr!(
                locale,
                "○ {}人 / △ {}人 / × {}人",
                "○ {} / △ {} / × {}",
                locale.count(option.yes),
                locale.count(option.maybe),
                locale.count(option.no)
            ),
            false,
        );
        // 締切・確定後はボタン行を外し、状態と集計だけを残す。
        if closed {
            continue;
        }
        rows.push(CreateActionRow::Buttons(
            [
                ("yes", "○", ButtonStyle::Success),
                ("maybe", "△", ButtonStyle::Secondary),
                ("no", "×", ButtonStyle::Danger),
            ]
            .into_iter()
            .map(|(answer, label, style)| {
                CreateButton::new(custom_id(poll.id, option.id, answer))
                    .label(crate::tr!(
                        locale,
                        "候補{} {label}",
                        "Option {} {label}",
                        index + 1
                    ))
                    .style(style)
            })
            .collect(),
        ));
    }
    (embed, rows)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_candidates_fit_and_closed_polls_have_no_buttons() {
        let mut poll = Poll {
            id: 1,
            guild_id: "123".into(),
            title: "調整".into(),
            description: None,
            deadline: None,
            status: "open".into(),
            confirmed_event_id: None,
            discord_revision: 1,
            locale: "ja".into(),
        };
        let options = (1..=5)
            .map(|id| OptionRow {
                id,
                start_at: "2099-01-01T10:00:00".parse().unwrap(),
                end_at: "2099-01-01T11:00:00".parse().unwrap(),
                is_all_day: false,
                yes: 2,
                maybe: 1,
                no: 0,
            })
            .collect::<Vec<_>>();
        let (_, rows) = message(&poll, &options, None, "https://example.com", false);
        let json = serde_json::to_value(rows).unwrap();
        assert_eq!(json.as_array().unwrap().len(), 5);
        for row in json.as_array().unwrap() {
            assert_eq!(row["components"].as_array().unwrap().len(), 3);
            for button in row["components"].as_array().unwrap() {
                assert!(
                    crate::polls::parse_custom_id(button["custom_id"].as_str().unwrap()).is_some()
                );
            }
        }
        poll.locale = "en".into();
        let (english, english_rows) = message(&poll, &options, None, "https://example.com", false);
        let english = serde_json::to_value(english).unwrap();
        let english_rows = serde_json::to_value(english_rows).unwrap();
        assert_eq!(english["title"], "Scheduling poll: 調整");
        assert!(
            english["description"]
                .as_str()
                .unwrap()
                .contains("Accepting responses")
        );
        assert_eq!(english_rows[0]["components"][0]["label"], "Option 1 ○");
        assert!(
            english["fields"][0]["name"]
                .as_str()
                .unwrap()
                .contains("Jan 01, 2099")
        );
        poll.locale = "unsupported".into();
        let (embed, rows) = message(&poll, &options, None, "https://example.com", true);
        assert!(rows.is_empty());
        assert!(
            serde_json::to_string(&embed)
                .unwrap()
                .contains("○ 2人 / △ 1人 / × 0人")
        );
    }
    #[test]
    fn confirmed_polls_show_the_chosen_time() {
        let mut poll = Poll {
            id: 1,
            guild_id: "123".into(),
            title: "調整".into(),
            description: Some("持ち物: 筆記用具".into()),
            deadline: None,
            status: "confirmed".into(),
            confirmed_event_id: Some(9),
            discord_revision: 1,
            locale: "ja".into(),
        };
        let description = |poll: &Poll, confirmed: Option<&ConfirmedTime>| {
            let (embed, _) = message(poll, &[], confirmed, "https://example.com", true);
            serde_json::to_value(embed).unwrap()["description"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        // 時刻付きは閲覧者のタイムゾーンと曜日で表示される形式にする
        let timed = ConfirmedTime {
            start_at: "2026-08-23T22:00:00".parse().unwrap(),
            end_at: "2026-08-24T01:00:00".parse().unwrap(),
            is_all_day: false,
        };
        assert_eq!(
            description(&poll, Some(&timed)),
            "確定済み・締切: なし\n**決まった日時: <t:1787490000:F> - <t:1787500800:F> (<t:1787490000:R>)**\n持ち物: 筆記用具"
        );
        // 終日は JST の日付のまま曜日を付ける
        let all_day = ConfirmedTime {
            start_at: "2026-12-31T00:00:00".parse().unwrap(),
            end_at: "2027-01-02T00:00:00".parse().unwrap(),
            is_all_day: true,
        };
        assert!(
            description(&poll, Some(&all_day))
                .contains("**決まった日時: 2026/12/31(木) - 2027/01/02(土)**")
        );
        poll.locale = "en".into();
        assert!(
            description(&poll, Some(&all_day))
                .contains("**Chosen time: Thu, Dec 31, 2026 - Sat, Jan 02, 2027**")
        );
        // 確定した予定が削除されていれば、日時は出さない
        poll.locale = "ja".into();
        assert_eq!(
            description(&poll, None),
            "確定済み・締切: なし\n持ち物: 筆記用具"
        );
    }
}

#[cfg(test)]
mod db_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// 受け取ったメソッドと本文を記録し、いつもメッセージ (ID 4) を返すモックの Discord
    async fn mock_discord() -> (
        serenity::Http,
        tokio::sync::mpsc::UnboundedReceiver<(String, serde_json::Value)>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = serenity::HttpBuilder::new("test")
            .proxy(format!("http://{}", listener.local_addr().unwrap()))
            .ratelimiter_disabled(true)
            .build();
        let (sent, received) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let (header_end, content_length) = loop {
                    let mut buffer = [0; 4096];
                    let size = socket.read(&mut buffer).await.unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let header = String::from_utf8_lossy(&request[..end]);
                        let length = header
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|v| v.parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        break (end + 4, length);
                    }
                };
                while request.len() < header_end + content_length {
                    let mut buffer = [0; 4096];
                    let size = socket.read(&mut buffer).await.unwrap();
                    assert!(size > 0);
                    request.extend_from_slice(&buffer[..size]);
                }
                let method = String::from_utf8_lossy(&request[..header_end])
                    .split_whitespace()
                    .next()
                    .unwrap()
                    .to_owned();
                let body: serde_json::Value =
                    serde_json::from_slice(&request[header_end..header_end + content_length])
                        .unwrap();
                sent.send((method, body)).unwrap();
                let mut message = serenity::Message::default();
                message.id = MessageId::new(4);
                message.channel_id = ChannelId::new(2);
                let body = serde_json::to_string(&message).unwrap();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
        });
        (http, received, server)
    }

    #[sqlx::test(migrations = "../api/migrations")]
    async fn post_once_refresh_votes_and_remove_buttons_after_deadline(pool: PgPool) {
        sqlx::query("INSERT INTO guilds(guild_id,name) VALUES ('1','test')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO event_settings(guild_id,channel_id) VALUES ('1','2')")
            .execute(&pool)
            .await
            .unwrap();
        let poll:i32=sqlx::query_scalar("INSERT INTO schedule_polls(guild_id,title,created_by,created_at) VALUES ('1','日程調整','3',now()) RETURNING id").fetch_one(&pool).await.unwrap();
        let option:i32=sqlx::query_scalar("INSERT INTO schedule_poll_options(poll_id,start_at,end_at,is_all_day,position) VALUES ($1,'2099-01-01 10:00','2099-01-01 11:00',false,0) RETURNING id").bind(poll).fetch_one(&pool).await.unwrap();
        let (http, mut received, server) = mock_discord().await;
        let (a, b) = tokio::join!(
            sync_one(&http, &pool, "https://example.com", poll),
            sync_one(&http, &pool, "https://example.com", poll)
        );
        a.unwrap();
        b.unwrap();
        let (method, body) = received.recv().await.unwrap();
        assert_eq!(method, "POST");
        assert_eq!(body["enforce_nonce"], true);
        assert_eq!(body["allowed_mentions"]["parse"], serde_json::json!([]));
        assert!(
            body.get("content").is_none(),
            "指定が無ければ呼びかけない (#545)"
        );
        assert!(received.try_recv().is_err());
        crate::poll_votes::vote(&pool, "1", poll, option, "3", "yes")
            .await
            .unwrap();
        sync_one(&http, &pool, "https://example.com", poll)
            .await
            .unwrap();
        let (method, body) = received.recv().await.unwrap();
        assert_eq!(method, "PATCH");
        assert_eq!(
            body["embeds"][0]["fields"][0]["value"],
            "○ 1人 / △ 0人 / × 0人"
        );
        sqlx::query("UPDATE schedule_polls SET deadline='2000-01-01' WHERE id=$1")
            .bind(poll)
            .execute(&pool)
            .await
            .unwrap();
        // 期限だけが過ぎた場合にも、revision差分なしでボタンを外す。
        sqlx::query("UPDATE schedule_poll_posts SET synced_revision=(SELECT discord_revision FROM schedule_polls WHERE id=$1) WHERE poll_id=$1").bind(poll).execute(&pool).await.unwrap();
        sync_one(&http, &pool, "https://example.com", poll)
            .await
            .unwrap();
        let (method, body) = received.recv().await.unwrap();
        assert_eq!(method, "PATCH");
        assert_eq!(body["components"], serde_json::json!([]));
        sync_one(&http, &pool, "https://example.com", poll)
            .await
            .unwrap();
        assert!(received.try_recv().is_err());

        // 確定すると決まった日時を出し、予定の変更・削除・復元にも追従する (#543)
        let event: i32 = sqlx::query_scalar("INSERT INTO events(guild_id,name,notifications,color,is_all_day,start_at,end_at,created_at) VALUES ('1','日程調整','[]','#123456',true,'2099-01-01','2099-01-01',now()) RETURNING id").fetch_one(&pool).await.unwrap();
        sqlx::query(
            "UPDATE schedule_polls SET status='confirmed',confirmed_event_id=$2 WHERE id=$1",
        )
        .bind(poll)
        .bind(event)
        .execute(&pool)
        .await
        .unwrap();
        let version: i32 = sqlx::query_scalar("SELECT version FROM schedule_polls WHERE id=$1")
            .bind(poll)
            .fetch_one(&pool)
            .await
            .unwrap();
        use crate::event_history::{self, Action, Source};
        let steps = [
            (None, Some("2099/01/01(木)")),
            (
                Some((
                    "UPDATE events SET start_at='2099-01-02',end_at='2099-01-02' WHERE id=$1",
                    Action::Update,
                )),
                Some("2099/01/02(金)"),
            ),
            (
                Some((
                    "UPDATE events SET deleted_at=now() WHERE id=$1",
                    Action::Delete,
                )),
                None,
            ),
            (
                Some((
                    "UPDATE events SET deleted_at=NULL WHERE id=$1",
                    Action::Restore,
                )),
                Some("2099/01/02(金)"),
            ),
        ];
        for (change, date) in steps {
            if let Some((sql, action)) = change {
                let mut tx = pool.begin().await.unwrap();
                let before = event_history::snapshot(&mut tx, "1", event).await.unwrap();
                sqlx::query(sql)
                    .bind(event)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                event_history::record(
                    &mut tx,
                    "1",
                    event,
                    Some("3"),
                    Source::Web,
                    action,
                    before.as_ref().filter(|_| action != Action::Restore),
                )
                .await
                .unwrap();
                tx.commit().await.unwrap();
            }
            sync_one(&http, &pool, "https://example.com", poll)
                .await
                .unwrap();
            let (method, body) = received.recv().await.unwrap();
            assert_eq!(method, "PATCH");
            let description = body["embeds"][0]["description"].as_str().unwrap();
            match date {
                Some(date) => assert!(
                    description.contains(&format!("**決まった日時: {date}**")),
                    "{description}"
                ),
                None => assert!(!description.contains("決まった日時"), "{description}"),
            }
        }
        // 完全に削除すると日時の行が消える
        sqlx::query("DELETE FROM events WHERE id=$1")
            .bind(event)
            .execute(&pool)
            .await
            .unwrap();
        sync_one(&http, &pool, "https://example.com", poll)
            .await
            .unwrap();
        let (_, body) = received.recv().await.unwrap();
        assert!(
            !body["embeds"][0]["description"]
                .as_str()
                .unwrap()
                .contains("決まった日時")
        );
        // 投稿の更新は、編集用の version には影響しない
        let after: i32 = sqlx::query_scalar("SELECT version FROM schedule_polls WHERE id=$1")
            .bind(poll)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(after, version);
        server.abort();
    }
    /// 回答してほしい人 (#545) へのメンションは、新しい投稿にだけ付ける
    #[sqlx::test(migrations = "../api/migrations")]
    async fn only_the_first_post_mentions_unanswered_invitees(pool: PgPool) {
        sqlx::raw_sql("INSERT INTO guilds(guild_id,name) VALUES ('1','test'); INSERT INTO event_settings(guild_id,channel_id) VALUES ('1','2')")
            .execute(&pool)
            .await
            .unwrap();
        let poll: i32 = sqlx::query_scalar("INSERT INTO schedule_polls(guild_id,title,created_by,created_at) VALUES ('1','@everyone <@9>','3',now()) RETURNING id").fetch_one(&pool).await.unwrap();
        let options: Vec<i32> = sqlx::query_scalar("INSERT INTO schedule_poll_options(poll_id,start_at,end_at,is_all_day,position) VALUES ($1,'2099-01-01 10:00','2099-01-01 11:00',false,0),($1,'2099-01-02 10:00','2099-01-02 11:00',false,1) RETURNING id").bind(poll).fetch_all(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO schedule_poll_invitees(poll_id,user_id) VALUES ($1,'5'),($1,'6'),($1,'7')",
        )
        .bind(poll)
        .execute(&pool)
        .await
        .unwrap();
        // 5 は全部、6 は片方だけ答えた。7 はまだ
        for (option, user) in [(options[0], "5"), (options[1], "5"), (options[0], "6")] {
            crate::poll_votes::vote(&pool, "1", poll, option, user, "yes")
                .await
                .unwrap();
        }
        let (http, mut received, server) = mock_discord().await;
        sync_one(&http, &pool, "https://example.com", poll)
            .await
            .unwrap();
        let (method, body) = received.recv().await.unwrap();
        assert_eq!(method, "POST");
        assert_eq!(
            body["content"],
            "<@6> <@7>\n日程調整への回答をお願いします。"
        );
        assert_eq!(body["allowed_mentions"]["parse"], serde_json::json!([]));
        assert_eq!(
            body["allowed_mentions"]["users"],
            serde_json::json!(["6", "7"])
        );

        // 投稿した後に指定を足しても、編集では呼びかけない
        sqlx::query("INSERT INTO schedule_poll_invitees(poll_id,user_id) VALUES ($1,'8')")
            .bind(poll)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE schedule_polls SET title='変更後' WHERE id=$1")
            .bind(poll)
            .execute(&pool)
            .await
            .unwrap();
        sync_one(&http, &pool, "https://example.com", poll)
            .await
            .unwrap();
        let (method, body) = received.recv().await.unwrap();
        assert_eq!(method, "PATCH");
        assert!(body.get("content").is_none());
        assert_eq!(body["allowed_mentions"]["parse"], serde_json::json!([]));
        assert!(
            body["allowed_mentions"]["users"]
                .as_array()
                .is_none_or(Vec::is_empty)
        );
        server.abort();
    }
    #[sqlx::test(migrations = "../api/migrations")]
    async fn queue_skips_unconfigured_and_closed_polls_and_retries_failed_posts(pool: PgPool) {
        use std::{
            collections::HashMap,
            sync::{Arc, atomic::AtomicBool},
        };
        sqlx::query(
            "INSERT INTO guilds(guild_id,name) VALUES ('1','configured'),('3','unconfigured')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO event_settings(guild_id,channel_id) VALUES ('1','2')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO schedule_polls(guild_id,title,created_by,created_at,status) VALUES ('1','open','5',now(),'open'),('1','closed','5',now(),'closed'),('3','unconfigured','5',now(),'open')").execute(&pool).await.unwrap();
        let data = Data {
            pool: pool.clone(),
            site_base_url: "https://example.com".into(),
            log_channel_id: None,
            invite_url: String::new(),
            support_guild_id: None,
            guild_sync: Arc::new(tokio::sync::Mutex::new(())),
            tasks_started: Arc::new(AtomicBool::new(false)),
            presence_tasks: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        };
        let http = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();
        tick(&http, &data).await.unwrap();
        let rows: Vec<(i32, NaiveDateTime)> =
            sqlx::query_as("SELECT poll_id,next_attempt_at FROM schedule_poll_posts")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, 1);
        assert!(rows[0].1 > now_jst());
        tick(&http, &data).await.unwrap();
        let after: NaiveDateTime =
            sqlx::query_scalar("SELECT next_attempt_at FROM schedule_poll_posts WHERE poll_id=1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(after, rows[0].1);
        // 初回投稿が失敗した調整は、変更後の通知先に再送する。
        sqlx::query("UPDATE event_settings SET channel_id='4' WHERE guild_id='1'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE schedule_poll_posts SET next_attempt_at='epoch' WHERE poll_id=1")
            .execute(&pool)
            .await
            .unwrap();
        tick(&http, &data).await.unwrap();
        let channel: String =
            sqlx::query_scalar("SELECT channel_id FROM schedule_poll_posts WHERE poll_id=1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(channel, "4");
        // 設定の更新中に同期を始めても、コミット後の通知先を使う。
        sqlx::query("UPDATE schedule_poll_posts SET next_attempt_at='epoch' WHERE poll_id=1")
            .execute(&pool)
            .await
            .unwrap();
        let mut setting = pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtext('1'))")
            .execute(&mut *setting)
            .await
            .unwrap();
        sqlx::query("UPDATE event_settings SET channel_id='6' WHERE guild_id='1'")
            .execute(&mut *setting)
            .await
            .unwrap();
        let sync_pool = pool.clone();
        let mut syncing =
            tokio::spawn(
                async move { sync_one(&http, &sync_pool, "https://example.com", 1).await },
            );
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut syncing)
                .await
                .is_err()
        );
        setting.commit().await.unwrap();
        assert!(syncing.await.unwrap().is_err()); // 投稿失敗でも送信先は更新済み。
        let channel: String =
            sqlx::query_scalar("SELECT channel_id FROM schedule_poll_posts WHERE poll_id=1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(channel, "6");
        let http = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();

        // 日程調整専用の投稿先があればそちらを優先し、通知先が未設定のサーバーでも投稿の対象にする (#478)。
        sqlx::query(
            "INSERT INTO guild_config(guild_id,poll_channel_id) VALUES ('1','8'),('3','9')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE schedule_poll_posts SET next_attempt_at='epoch' WHERE poll_id=1")
            .execute(&pool)
            .await
            .unwrap();
        tick(&http, &data).await.unwrap();
        let channels: Vec<(i32, String)> =
            sqlx::query_as("SELECT poll_id,channel_id FROM schedule_poll_posts ORDER BY poll_id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(channels, [(1, "8".to_owned()), (3, "9".to_owned())]);
        // 専用の投稿先を外すと、予定の通知先に戻る。
        sqlx::query("UPDATE guild_config SET poll_channel_id=NULL WHERE guild_id='1'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE schedule_poll_posts SET next_attempt_at='epoch' WHERE poll_id=1")
            .execute(&pool)
            .await
            .unwrap();
        tick(&http, &data).await.unwrap();
        let channel: String =
            sqlx::query_scalar("SELECT channel_id FROM schedule_poll_posts WHERE poll_id=1")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(channel, "6");

        // 初回失敗後に締切を迎えた調整は、キューにも送信直前にも除外する。
        sqlx::query("UPDATE schedule_polls SET status='closed' WHERE id=1")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE schedule_poll_posts SET next_attempt_at='epoch' WHERE poll_id=1")
            .execute(&pool)
            .await
            .unwrap();
        tick(&http, &data).await.unwrap();
        let due: bool = sqlx::query_scalar(
            "SELECT next_attempt_at='epoch' FROM schedule_poll_posts WHERE poll_id=1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(due);
        sync_one(&http, &pool, "https://example.com", 1)
            .await
            .unwrap();
    }
}
