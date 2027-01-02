//! 自分宛てのお知らせ (Web の 🔔、#526) を、本人が登録した端末へ送る。設計は docs/user-notifications.md「プッシュ通知」。
//!
//! 予定の通知の `push_outbox` は予定と通知時刻が単位なので、配信待ちは `user_notification_deliveries` に分ける。
//! 暗号化・送信・試行回数・端末の停止は親モジュールと共用する。
use super::{Outcome, PushConfig, Target, drain, event_time, record_outcome, send};
use crate::{i18n::Locale, models::push::validate_endpoint, state::AppState, tr};
use chrono::NaiveDateTime;
use sqlx::PgPool;
use std::time::Duration;

/// 送ってよい配信。破棄・取得・送信直前の再確認で同じ条件を使い、判断がずれないようにする。
///
/// 解除済みの端末・設定がオフ・既読・Bot 退出・1 時間を過ぎたものは送らない。
/// `poll_confirmed` は「決まった日時」を伝えるので、予定が消えていれば (ゴミ箱を含む) 送らない (🔔 には残る)。
/// `poll_deadline_passed` は日時の確定を促すので、日程調整が削除・確定されていれば送らない
macro_rules! sendable {
    ($select:literal, $and:literal) => {
        concat!(
            $select,
            r#"
            FROM user_notification_deliveries d
            JOIN user_notifications n ON n.id = d.notification_id
            JOIN push_subscriptions s ON s.id = d.subscription_id
            JOIN user_push_settings p ON p.user_id = s.user_id
            JOIN "account" a ON a."userId" = s.user_id AND a."providerId" = 'discord'
                AND a."accountId" = n.discord_user_id
            JOIN guilds g ON g.guild_id = n.guild_id
            LEFT JOIN events e
                ON e.id = n.event_id AND e.guild_id = n.guild_id AND e.deleted_at IS NULL
            LEFT JOIN schedule_polls sp ON sp.id = n.poll_id AND sp.guild_id = n.guild_id
            WHERE NOT d.done AND NOT s.disabled AND p.personal AND n.read_at IS NULL
              AND n.created_at >= now() - interval '1 hour'
              AND (n.kind <> 'poll_confirmed' OR e.id IS NOT NULL)
              AND (n.kind <> 'poll_deadline_passed' OR sp.status <> 'confirmed')
              AND "#,
            $and
        )
    };
}

/// 15 秒ごとに、新しいお知らせを端末ごとの配信待ちに展開して送る
pub(super) async fn run(state: &AppState, config: &PushConfig, client: &reqwest::Client) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        interval.tick().await;
        let prepared = async {
            expand(&state.pool).await?;
            discard(&state.pool).await
        };
        if let Err(error) = prepared.await {
            tracing::warn!(error = %error, "failed to prepare user notifications for push");
        }
        drain(|| deliver_one(state, config, client)).await;
    }
}

/// まだ展開していないお知らせを、本人の端末ごとの配信待ちにする。
///
/// 宛先は 1 人に決まっているので、ここでは所属を確かめない (送信直前にキャッシュなしで確認する)。
/// 予定の通知と同じく、お知らせより後に登録した端末には送らない
pub async fn expand(pool: &PgPool) -> sqlx::Result<()> {
    // 送信の記録は 1 日で消す。お知らせは展開済みのままなので、消しても送り直さない
    sqlx::query(
        "DELETE FROM user_notification_deliveries d USING user_notifications n
         WHERE n.id = d.notification_id AND n.created_at < now() - interval '1 day'",
    )
    .execute(pool)
    .await?;
    // 配信を止めていた間に溜まった分など、古すぎるものは送らずに展開済みにする
    sqlx::query(
        "UPDATE user_notifications SET push_expanded = true
         WHERE NOT push_expanded AND created_at < now() - interval '1 hour'",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        r#"
        WITH pending AS (
            SELECT id, discord_user_id, created_at FROM user_notifications
            WHERE NOT push_expanded ORDER BY id LIMIT 1000
            FOR UPDATE SKIP LOCKED
        ), queued AS (
            INSERT INTO user_notification_deliveries (notification_id, subscription_id)
            SELECT DISTINCT n.id, s.id FROM pending n
            JOIN "account" a ON a."accountId" = n.discord_user_id AND a."providerId" = 'discord'
            JOIN push_subscriptions s ON s.user_id = a."userId"
                AND NOT s.disabled AND s.created_at <= n.created_at
            JOIN user_push_settings p ON p.user_id = s.user_id AND p.personal
            ON CONFLICT DO NOTHING
        )
        UPDATE user_notifications n SET push_expanded = true FROM pending WHERE n.id = pending.id
        "#,
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// 送れなくなった配信を終わらせる。オフにした間や既読にした後の分を、設定を戻したときに送らないため。
/// リース中の配信は結果の確定に任せる (別のワーカーの掃除で送信結果を失わない)
async fn discard(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query(sendable!(
        "UPDATE user_notification_deliveries x SET done = true
         WHERE NOT x.done AND x.next_attempt_at <= now() AND NOT EXISTS (SELECT 1",
        "d.notification_id = x.notification_id AND d.subscription_id = x.subscription_id)"
    ))
    .execute(pool)
    .await?;
    Ok(())
}

/// 取得した配信 1 件
#[derive(sqlx::FromRow)]
struct Delivery {
    notification_id: i64,
    #[sqlx(flatten)]
    target: Target,
    attempts: i32,
    guild_id: String,
    discord_user_id: String,
}

/// 表示する内容。所属確認の後に読み、待っている間の変更 (予定の日時・端末の言語) を反映する
#[derive(sqlx::FromRow)]
struct Content {
    locale: String,
    kind: String,
    params: serde_json::Value,
    guild_name: String,
    event: Option<sqlx::types::Json<Event>>,
    poll_id: Option<i32>,
}

/// 対象の予定の**現在の**内容
#[derive(serde::Deserialize)]
struct Event {
    id: i32,
    name: String,
    start_at: NaiveDateTime,
    is_all_day: bool,
}

async fn deliver_one(
    state: &AppState,
    config: &PushConfig,
    client: &reqwest::Client,
) -> sqlx::Result<bool> {
    let mut tx = state.pool.begin().await?;
    let row: Option<Delivery> = sqlx::query_as(sendable!(
        "SELECT d.notification_id, d.subscription_id, d.attempts, s.endpoint, s.p256dh, s.auth,
                n.guild_id, n.discord_user_id",
        "d.next_attempt_at <= now()
         ORDER BY d.next_attempt_at, d.notification_id, d.subscription_id LIMIT 1
         FOR UPDATE OF d SKIP LOCKED"
    ))
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        tx.commit().await?;
        return Ok(false);
    };
    // 1 分のリースでこの試行を確保し、外部通信中は接続も行ロックも保持しない
    sqlx::query(
        "UPDATE user_notification_deliveries
         SET attempts = attempts + 1, next_attempt_at = now() + interval '1 minute'
         WHERE notification_id = $1 AND subscription_id = $2",
    )
    .bind(row.notification_id)
    .bind(row.target.subscription_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let outcome = if !validate_endpoint(&row.target.endpoint) {
        Outcome::Skip
    } else {
        // 予定名を含むので、退出した人に届かないよう送信直前にキャッシュを使わず確かめる
        match state
            .discord
            .is_current_member(&row.guild_id, &row.discord_user_id)
            .await
        {
            Ok(false) => Outcome::Skip,
            Err(_) => Outcome::Retry,
            // 所属確認を待つ間に既読・オフ・解除・予定の削除があれば送らない
            Ok(true) => match content(&state.pool, &row)
                .await?
                .and_then(|content| payload(&row, &content))
            {
                Some(payload) => send(client, config, &row.target, &payload).await,
                None => Outcome::Skip,
            },
        }
    };
    finish_delivery(&state.pool, &row, outcome).await?;
    Ok(true)
}

/// 送ってよいかを送信直前に確かめ直し、その時点の内容を返す
async fn content(pool: &PgPool, row: &Delivery) -> sqlx::Result<Option<Content>> {
    sqlx::query_as(sendable!(
        "SELECT s.locale, n.kind, n.params, g.name AS guild_name,
                CASE WHEN e.id IS NOT NULL THEN jsonb_build_object(
                    'id', e.id, 'name', e.name, 'start_at', e.start_at, 'is_all_day', e.is_all_day
                ) END AS event, sp.id AS poll_id",
        "d.notification_id = $1 AND d.subscription_id = $2 AND d.attempts = $3
         AND s.endpoint = $4 AND s.p256dh = $5 AND s.auth = $6"
    ))
    .bind(row.notification_id)
    .bind(row.target.subscription_id)
    .bind(row.attempts + 1)
    .bind(&row.target.endpoint)
    .bind(&row.target.p256dh)
    .bind(&row.target.auth)
    .fetch_optional(pool)
    .await
}

async fn finish_delivery(pool: &PgPool, row: &Delivery, outcome: Outcome) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    // リースが切れて別のワーカーが取り直していれば、結果はそちらに任せる
    let owned = sqlx::query(
        "SELECT 1 FROM user_notification_deliveries
         WHERE notification_id = $1 AND subscription_id = $2 AND attempts = $3 AND NOT done
         FOR UPDATE",
    )
    .bind(row.notification_id)
    .bind(row.target.subscription_id)
    .bind(row.attempts + 1)
    .fetch_optional(&mut *tx)
    .await?;
    if owned.is_some() {
        let done = record_outcome(
            &mut tx,
            row.target.subscription_id,
            row.attempts + 1,
            &outcome,
        )
        .await?;
        sqlx::query(
            "UPDATE user_notification_deliveries
             SET done = $3, next_attempt_at = now() + interval '1 minute'
             WHERE notification_id = $1 AND subscription_id = $2",
        )
        .bind(row.notification_id)
        .bind(row.target.subscription_id)
        .bind(done)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}

/// 端末に出す内容。題名は 🔔 の一覧 (web/src/lib/user-notifications.ts) と同じ文にする。
/// 知らない種類 (種類を足した版から戻した直後など) は `None` を返し、送らない
fn payload(row: &Delivery, content: &Content) -> Option<serde_json::Value> {
    let locale = Locale::resolve(&content.locale);
    match content.kind.as_str() {
        "poll_confirmed" => {
            let poll_title = content.params["poll_title"].as_str()?;
            let event = content.event.as_ref()?;
            let mut lines = vec![content.guild_name.clone()];
            // 確定のときに予定名を変えていなければ、同じ名前を繰り返さない
            if event.name != poll_title {
                lines.push(event.name.clone());
            }
            lines.push(event_time(locale, event.start_at, event.is_all_day));
            Some(serde_json::json!({
                "title": tr!(
                    locale,
                    "「{}」の日時が決まりました",
                    "A time was chosen for “{}”",
                    poll_title
                ),
                "body": lines.join("\n"),
                "url": crate::dashboard_links::event_path(&row.guild_id, event.id, event.start_at),
                // 再送されても端末上で 1 枚にまとめる
                "tag": format!("notification-{}", row.notification_id)
            }))
        }
        "poll_deadline_passed" => Some(serde_json::json!({
            "title": tr!(
                locale,
                "「{}」の回答が締め切られました",
                "Voting has closed for “{}”",
                content.params["poll_title"].as_str()?
            ),
            "body": format!(
                "{}\n{}",
                content.guild_name,
                locale.text("日時を確定してください", "Choose a time to confirm")
            ),
            "url": crate::dashboard_links::poll_path(&row.guild_id, content.poll_id?),
            "tag": format!("notification-{}", row.notification_id)
        })),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discord::DiscordClient,
        models::push::{self, PushScope, SubscriptionInput},
        push::tests::config_and_public,
    };
    use actix_web::{App, HttpResponse, HttpServer, http::StatusCode, web};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::sync::{
        Arc,
        atomic::{AtomicU16, Ordering},
    };

    const GUILD: &str = "111";
    /// お知らせの宛先 (Discord ユーザー ID)。Web のアカウントは `u1`
    const ME: &str = "222";

    async fn seed(pool: &PgPool) {
        sqlx::raw_sql(
            r#"
            CREATE TABLE "account" ("userId" TEXT, "providerId" TEXT, "accountId" TEXT);
            INSERT INTO "account" VALUES ('u1','discord','222'), ('u2','discord','333');
            INSERT INTO guilds (guild_id, name) VALUES ('111', 'サーバー');
            INSERT INTO events (id, guild_id, name, color, is_all_day, start_at, end_at)
                VALUES (7, '111', '合宿', '#5865F2', false, '2099-12-31T20:00:00', '2099-12-31T21:00:00');
            "#,
        )
        .execute(pool)
        .await
        .unwrap();
    }

    /// 1 時間前に登録した端末。お知らせはその後に届く
    async fn device(pool: &PgPool, user: &str, name: &str, public: &str) -> i32 {
        push::subscribe(
            pool,
            user,
            &SubscriptionInput {
                locale: "ja".into(),
                endpoint: format!("https://fcm.googleapis.com/fcm/send/{name}"),
                p256dh: public.into(),
                auth: URL_SAFE_NO_PAD.encode([1; 16]),
                device_name: name.into(),
            },
        )
        .await
        .unwrap();
        sqlx::query_scalar(
            "UPDATE push_subscriptions SET created_at = now() - interval '1 hour'
             WHERE device_name = $1 RETURNING id",
        )
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn notify(pool: &PgPool, user: &str, age: &str) -> i64 {
        sqlx::query_scalar(
            r#"INSERT INTO user_notifications (discord_user_id, guild_id, kind, event_id, params, created_at)
               VALUES ($1, $2, 'poll_confirmed', 7, '{"poll_title":"合宿"}', now() - $3::interval)
               RETURNING id"#,
        )
        .bind(user)
        .bind(GUILD)
        .bind(age)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    async fn queued(pool: &PgPool) -> Vec<(i64, i32)> {
        sqlx::query_as(
            "SELECT notification_id, subscription_id FROM user_notification_deliveries
             ORDER BY notification_id, subscription_id",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }

    /// (試した回数, 終わったか)
    async fn progress(pool: &PgPool) -> (i32, bool) {
        sqlx::query_as("SELECT attempts, done FROM user_notification_deliveries")
            .fetch_one(pool)
            .await
            .unwrap()
    }

    async fn reset(pool: &PgPool) {
        sqlx::query(
            "UPDATE user_notification_deliveries SET done = false, attempts = 0, next_attempt_at = now()",
        )
        .execute(pool)
        .await
        .unwrap();
    }

    fn claimed(notification_id: i64, subscription_id: i32, public: &str) -> Delivery {
        Delivery {
            notification_id,
            target: Target {
                subscription_id,
                endpoint: "https://fcm.googleapis.com/fcm/send/mine".into(),
                p256dh: public.into(),
                auth: URL_SAFE_NO_PAD.encode([1; 16]),
            },
            attempts: 0,
            guild_id: GUILD.into(),
            discord_user_id: ME.into(),
        }
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn expands_once_to_the_recipients_enabled_devices(pool: PgPool) {
        seed(&pool).await;
        let (_, public) = config_and_public();
        let first = device(&pool, "u1", "first", &public).await;
        let second = device(&pool, "u1", "second", &public).await;
        let disabled = device(&pool, "u1", "disabled", &public).await;
        sqlx::query("UPDATE push_subscriptions SET disabled = true WHERE id = $1")
            .bind(disabled)
            .execute(&pool)
            .await
            .unwrap();
        device(&pool, "u2", "other", &public).await;
        // 予定の通知をオフにしていても、自分宛てのお知らせだけを受け取れる
        assert_eq!(push::get(&pool, "u1").await.unwrap().scope, "off");

        let recent = notify(&pool, ME, "1 minute").await;
        let expired = notify(&pool, ME, "61 minutes").await;
        // Web に一度もログインしていない人宛て
        notify(&pool, "999", "1 minute").await;
        // お知らせより後に登録した端末には送らない
        let late = device(&pool, "u1", "late", &public).await;
        sqlx::query("UPDATE push_subscriptions SET created_at = now() WHERE id = $1")
            .bind(late)
            .execute(&pool)
            .await
            .unwrap();

        expand(&pool).await.unwrap();
        assert_eq!(queued(&pool).await, [(recent, first), (recent, second)]);
        let pending: i64 =
            sqlx::query_scalar("SELECT count(*) FROM user_notifications WHERE NOT push_expanded")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(pending, 0, "送らないものも展開済みにして、毎回見直さない");

        // 設定をオフにした人には展開しない。オンに戻しても、その間の分は送らない
        push::update_settings(&pool, "u1", None, Some(false))
            .await
            .unwrap();
        notify(&pool, ME, "1 second").await;
        expand(&pool).await.unwrap();
        push::update_settings(&pool, "u1", None, Some(true))
            .await
            .unwrap();
        expand(&pool).await.unwrap();
        assert_eq!(queued(&pool).await, [(recent, first), (recent, second)]);

        // 記録は 1 日で消え、お知らせが残っていても送り直さない
        sqlx::query(
            "UPDATE user_notifications SET created_at = now() - interval '25 hours' WHERE id = $1",
        )
        .bind(recent)
        .execute(&pool)
        .await
        .unwrap();
        expand(&pool).await.unwrap();
        expand(&pool).await.unwrap();
        assert_eq!(queued(&pool).await, []);
        let left: i64 =
            sqlx::query_scalar("SELECT count(*) FROM user_notifications WHERE id = ANY($1)")
                .bind([recent, expired].as_slice())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(left, 2, "🔔 のお知らせは消さない");
    }

    /// 送る前に状況が変わったら送らない。配信待ちの破棄・取得・送信直前の再確認のどれでも同じ判断になる
    #[sqlx::test(migrations = "./migrations")]
    async fn stops_when_it_is_no_longer_sendable(pool: PgPool) {
        seed(&pool).await;
        let (_, public) = config_and_public();
        let subscription = device(&pool, "u1", "mine", &public).await;
        let id = notify(&pool, ME, "1 minute").await;
        expand(&pool).await.unwrap();
        let row = claimed(id, subscription, &public);

        for (reason, change, undo) in [
            (
                "既読",
                "UPDATE user_notifications SET read_at = now()",
                "UPDATE user_notifications SET read_at = NULL",
            ),
            (
                "設定がオフ",
                "UPDATE user_push_settings SET personal = false",
                "UPDATE user_push_settings SET personal = true",
            ),
            (
                "端末が停止中",
                "UPDATE push_subscriptions SET disabled = true",
                "UPDATE push_subscriptions SET disabled = false",
            ),
            (
                "1 時間を過ぎた",
                "UPDATE user_notifications SET created_at = now() - interval '61 minutes'",
                "UPDATE user_notifications SET created_at = now()",
            ),
            (
                "予定がゴミ箱にある",
                "UPDATE events SET deleted_at = now()",
                "UPDATE events SET deleted_at = NULL",
            ),
            (
                "予定が完全に削除された",
                "UPDATE user_notifications SET event_id = NULL",
                "UPDATE user_notifications SET event_id = 7",
            ),
            (
                "端末が別のアカウントに移った",
                r#"UPDATE "account" SET "accountId" = '444' WHERE "userId" = 'u1'"#,
                r#"UPDATE "account" SET "accountId" = '222' WHERE "userId" = 'u1'"#,
            ),
            (
                "Bot がサーバーから抜けた",
                "UPDATE guilds SET guild_id = '555'",
                "UPDATE guilds SET guild_id = '111'",
            ),
        ] {
            sqlx::query("UPDATE user_notification_deliveries SET attempts = 1")
                .execute(&pool)
                .await
                .unwrap();
            assert!(content(&pool, &row).await.unwrap().is_some(), "{reason}");
            sqlx::query(change).execute(&pool).await.unwrap();
            assert!(content(&pool, &row).await.unwrap().is_none(), "{reason}");
            discard(&pool).await.unwrap();
            assert!(progress(&pool).await.1, "{reason}");
            // 元に戻っても、終わらせた配信は送らない
            sqlx::query(undo).execute(&pool).await.unwrap();
            assert!(content(&pool, &row).await.unwrap().is_none(), "{reason}");
            reset(&pool).await;
            discard(&pool).await.unwrap();
            assert!(!progress(&pool).await.1, "{reason}");
        }
        // 端末の鍵が変わった・別のワーカーが取り直した配信も、取得した側では送らない
        sqlx::query("UPDATE user_notification_deliveries SET attempts = 2")
            .execute(&pool)
            .await
            .unwrap();
        assert!(content(&pool, &row).await.unwrap().is_none());
        finish_delivery(&pool, &row, Outcome::Sent).await.unwrap();
        assert_eq!(progress(&pool).await, (2, false));
        // リース中の配信は、送れない状態になっても掃除で終わらせない
        sqlx::raw_sql(
            "UPDATE user_notifications SET read_at = now();
             UPDATE user_notification_deliveries SET next_attempt_at = now() + interval '1 minute'",
        )
        .execute(&pool)
        .await
        .unwrap();
        discard(&pool).await.unwrap();
        assert_eq!(progress(&pool).await, (2, false));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn checks_membership_and_shares_the_failure_limit(pool: PgPool) {
        seed(&pool).await;
        let member = Arc::new(AtomicU16::new(404));
        let status = member.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = HttpServer::new(move || {
            let status = status.clone();
            App::new().route(
                "/guilds/111/members/222",
                web::get().to(move || {
                    let code = StatusCode::from_u16(status.load(Ordering::SeqCst)).unwrap();
                    async move { HttpResponse::build(code).json(serde_json::json!({"roles":[]})) }
                }),
            )
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        tokio::spawn(server);
        let state = crate::push::tests::state(
            &pool,
            DiscordClient::new("test", &format!("http://{address}")).unwrap(),
        );
        let (config, public) = config_and_public();
        // プッシュサービスには接続せず、送ろうとしたら必ず失敗させる
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
            .build()
            .unwrap();
        let subscription = device(&pool, "u1", "mine", &public).await;
        let id = notify(&pool, ME, "1 minute").await;
        expand(&pool).await.unwrap();
        let failures = || async {
            sqlx::query_as::<_, (i32, bool)>(
                "SELECT failure_count, disabled FROM push_subscriptions",
            )
            .fetch_one(&pool)
            .await
            .unwrap()
        };

        // 退出していれば送らない
        assert!(deliver_one(&state, &config, &client).await.unwrap());
        assert_eq!(progress(&pool).await, (1, true));
        // 所属を確認できなければ、端末の失敗に数えずに後で試す
        reset(&pool).await;
        member.store(500, Ordering::SeqCst);
        assert!(deliver_one(&state, &config, &client).await.unwrap());
        assert_eq!(progress(&pool).await, (1, false));
        assert_eq!(failures().await, (0, false));
        assert!(
            !deliver_one(&state, &config, &client).await.unwrap(),
            "1 分あけて試す"
        );
        // 参加していれば送り、5 回とも失敗したらあきらめて端末の失敗に数える
        reset(&pool).await;
        member.store(200, Ordering::SeqCst);
        for attempt in 1..=5 {
            sqlx::query("UPDATE user_notification_deliveries SET next_attempt_at = now()")
                .execute(&pool)
                .await
                .unwrap();
            assert!(deliver_one(&state, &config, &client).await.unwrap());
            assert_eq!(progress(&pool).await, (attempt, attempt == 5));
        }
        assert_eq!(failures().await, (1, false));
        // 予定の通知での失敗と合わせて 5 件続いたら、端末を停止する
        sqlx::raw_sql(
            "UPDATE push_subscriptions SET failure_count = 4;
             UPDATE user_notification_deliveries SET done = false, attempts = 4, next_attempt_at = now()",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(deliver_one(&state, &config, &client).await.unwrap());
        assert_eq!(failures().await, (5, true));
        // 届いたら停止を解く
        let row = claimed(id, subscription, &public);
        reset(&pool).await;
        sqlx::query("UPDATE user_notification_deliveries SET attempts = 1")
            .execute(&pool)
            .await
            .unwrap();
        finish_delivery(&pool, &row, Outcome::Sent).await.unwrap();
        assert_eq!(progress(&pool).await, (1, true));
        assert_eq!(failures().await, (0, false));

        // 定期処理が、新しく届いたお知らせを展開して送る
        member.store(404, Ordering::SeqCst);
        let new = notify(&pool, ME, "1 second").await;
        let sent = async {
            loop {
                let done: Option<bool> = sqlx::query_scalar(
                    "SELECT done FROM user_notification_deliveries WHERE notification_id = $1",
                )
                .bind(new)
                .fetch_optional(&pool)
                .await
                .unwrap();
                if done == Some(true) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = run(&state, &config, &client) => panic!("the worker should keep running"),
            result = tokio::time::timeout(Duration::from_secs(5), sent) => result.unwrap(),
        }

        // 購読が無効になった端末は削除し、配信待ちも一緒に消える (お知らせは残る)
        reset(&pool).await;
        sqlx::query("UPDATE user_notification_deliveries SET attempts = 1")
            .execute(&pool)
            .await
            .unwrap();
        finish_delivery(&pool, &row, Outcome::Gone).await.unwrap();
        assert_eq!(queued(&pool).await, []);
        assert!(
            push::get(&pool, "u1")
                .await
                .unwrap()
                .subscriptions
                .is_empty()
        );
        handle.stop(true).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn payload_uses_device_language_and_the_current_event(pool: PgPool) {
        seed(&pool).await;
        let (_, public) = config_and_public();
        push::update_settings(&pool, "u1", Some(&PushScope::All), None)
            .await
            .unwrap();
        let subscription = device(&pool, "u1", "mine", &public).await;
        let id = notify(&pool, ME, "1 minute").await;
        expand(&pool).await.unwrap();
        sqlx::query("UPDATE user_notification_deliveries SET attempts = 1")
            .execute(&pool)
            .await
            .unwrap();
        let row = claimed(id, subscription, &public);
        let current =
            || async { payload(&row, &content(&pool, &row).await.unwrap().unwrap()).unwrap() };

        let japanese = current().await;
        assert_eq!(japanese["title"], "「合宿」の日時が決まりました");
        assert_eq!(japanese["body"], "サーバー\n2099/12/31 20:00 JST");
        assert_eq!(japanese["url"], "/dashboard/111?date=2099-12-31&event=7");
        assert_eq!(japanese["tag"], format!("notification-{id}"));

        // 送るまでに変わった予定と端末の言語を反映する。予定名が候補の題名と違えば添える
        sqlx::raw_sql(
            "UPDATE events SET name = '夏合宿', is_all_day = true, start_at = '2100-01-02T00:00:00';
             UPDATE push_subscriptions SET locale = 'en'",
        )
        .execute(&pool)
        .await
        .unwrap();
        let english = current().await;
        assert_eq!(english["title"], "A time was chosen for “合宿”");
        assert_eq!(english["body"], "サーバー\n夏合宿\nJan 02, 2100 All day");
        assert_eq!(english["url"], "/dashboard/111?date=2100-01-02&event=7");

        // 知らない種類は送らない
        sqlx::query("UPDATE user_notifications SET kind = 'unknown'")
            .execute(&pool)
            .await
            .unwrap();
        let unknown = content(&pool, &row).await.unwrap().unwrap();
        assert!(payload(&row, &unknown).is_none());
    }

    /// 締切のお知らせ (#545) は日程調整のページを開く。確定・削除された後は、もう送らない
    #[sqlx::test(migrations = "./migrations")]
    async fn deadline_payload_opens_the_poll_until_it_is_settled(pool: PgPool) {
        seed(&pool).await;
        let (_, public) = config_and_public();
        let subscription = device(&pool, "u1", "mine", &public).await;
        let poll: i32 = sqlx::query_scalar(
            "INSERT INTO schedule_polls (guild_id, title, created_by, created_at, deadline)
             VALUES ('111', '合宿', $1, now(), '2099-01-01T00:00:00') RETURNING id",
        )
        .bind(ME)
        .fetch_one(&pool)
        .await
        .unwrap();
        let now = "2099-01-01T00:00:00".parse().unwrap();
        crate::user_notifications::poll_deadlines_passed(&pool, now)
            .await
            .unwrap();
        expand(&pool).await.unwrap();
        let [(id, _)] = queued(&pool).await[..] else {
            panic!("作成者の端末にだけ送る");
        };
        sqlx::query("UPDATE user_notification_deliveries SET attempts = 1")
            .execute(&pool)
            .await
            .unwrap();
        let row = claimed(id, subscription, &public);

        let japanese = payload(&row, &content(&pool, &row).await.unwrap().unwrap()).unwrap();
        assert_eq!(japanese["title"], "「合宿」の回答が締め切られました");
        assert_eq!(japanese["body"], "サーバー\n日時を確定してください");
        assert_eq!(japanese["url"], format!("/dashboard/111/polls/{poll}"));
        assert_eq!(japanese["tag"], format!("notification-{id}"));
        sqlx::query("UPDATE push_subscriptions SET locale = 'en'")
            .execute(&pool)
            .await
            .unwrap();
        let english = payload(&row, &content(&pool, &row).await.unwrap().unwrap()).unwrap();
        assert_eq!(english["title"], "Voting has closed for “合宿”");
        assert_eq!(english["body"], "サーバー\nChoose a time to confirm");

        for (change, sendable) in [
            ("UPDATE schedule_polls SET status = 'confirmed'", false),
            ("UPDATE schedule_polls SET status = 'closed'", true),
            ("DELETE FROM schedule_polls", false),
        ] {
            sqlx::query(change).execute(&pool).await.unwrap();
            assert_eq!(
                content(&pool, &row).await.unwrap().is_some(),
                sendable,
                "{change}"
            );
        }
    }
}
