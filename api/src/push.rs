//! Bot の通知待ちを端末ごとに配信する。時刻の判定は Bot だけが行う。
//! 自分宛てのお知らせ (#526) の配信は [`personal`] にあり、送信と端末の停止をここと共用する。
use crate::{
    all_day_notifications::{self, AllDayTimes, EventTiming},
    discord::DiscordClient,
    i18n::Locale,
    models::{notifications::Notification, now_jst, push::validate_endpoint},
    state::AppState,
};
use actix_web::web;
use chrono::NaiveDateTime;
use futures_util::{StreamExt, TryStreamExt, stream};
use sqlx::{PgConnection, PgPool};
use std::collections::BTreeMap;
use std::time::Duration;
use web_push::{ContentEncoding, SubscriptionInfo, VapidSignatureBuilder, WebPushMessageBuilder};

pub mod personal;

/// この回数だけ試して届かなければ、その通知はあきらめる
const MAX_ATTEMPTS: i32 = 5;

#[derive(Clone)]
pub struct PushConfig {
    private_key: String,
    subject: String,
}
impl std::fmt::Debug for PushConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PushConfig { [redacted] }")
    }
}
impl PushConfig {
    pub fn from_env() -> anyhow::Result<Option<Self>> {
        let private_key = std::env::var("VAPID_PRIVATE_KEY").unwrap_or_default();
        let subject = std::env::var("VAPID_SUBJECT").unwrap_or_default();
        if private_key.is_empty() && subject.is_empty() {
            return Ok(None);
        }
        anyhow::ensure!(
            VapidSignatureBuilder::from_base64_no_sub(&private_key).is_ok(),
            "VAPID_PRIVATE_KEY must be a base64url P-256 private key"
        );
        let url = reqwest::Url::parse(&subject)
            .map_err(|_| anyhow::anyhow!("VAPID_SUBJECT must be a mailto: or HTTPS URL"))?;
        anyhow::ensure!(
            matches!(url.scheme(), "mailto" | "https"),
            "VAPID_SUBJECT must be a mailto: or HTTPS URL"
        );
        Ok(Some(Self {
            private_key,
            subject,
        }))
    }
}

pub async fn run(state: web::Data<AppState>, config: PushConfig) {
    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(client) => client,
        Err(_) => {
            tracing::error!("failed to create push HTTP client");
            return;
        }
    };
    run_workers(&state, &config, &client).await;
}

async fn run_workers(state: &AppState, config: &PushConfig, client: &reqwest::Client) {
    // 所属照会が遅れても、すでに確保した宛先への配信を止めない。
    let expansion = async {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut cursor = 0;
        loop {
            interval.tick().await;
            if let Err(error) = expand(&state.pool, &state.discord, &mut cursor).await {
                tracing::warn!(error = %error, "failed to expand push outbox");
            }
        }
    };
    let delivery = async {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            deliver_batch(state, config, client).await;
        }
    };
    // 予定の通知が溜まっていても、自分宛てのお知らせを待たせない (逆も同じ)。
    tokio::join!(expansion, delivery, personal::run(state, config, client));
}

async fn deliver_batch(state: &AppState, config: &PushConfig, client: &reqwest::Client) {
    drain(|| deliver_one(state, config, client)).await;
}

/// 配信待ちが無くなる (`false` が返る) まで `deliver_one` を繰り返す。
/// 外部通信を最大10件並行させ、1回の tick は合計100件までに抑える。
async fn drain<F: Future<Output = sqlx::Result<bool>>>(deliver_one: impl Fn() -> F) {
    futures_util::future::join_all((0..10).map(|_| async {
        for _ in 0..10 {
            match deliver_one().await {
                Ok(true) => {}
                Ok(false) => break,
                Err(error) => {
                    tracing::warn!(error = %error, "push delivery database error");
                    break;
                }
            }
        }
    }))
    .await;
}

/// 所属確認はサーバー・利用者単位でまとめ、参加者だけを配信待ちにする。
pub async fn expand(pool: &PgPool, discord: &DiscordClient, cursor: &mut i64) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM push_outbox WHERE fire_at < $1 - interval '1 day'")
        .bind(now_jst())
        .execute(pool)
        .await?;
    sqlx::query("UPDATE push_outbox SET expanded = true WHERE NOT expanded AND fire_at < $1 - interval '1 hour'")
        .bind(now_jst()).execute(pool).await?;
    let pending: Vec<(i64, String)> = sqlx::query_as("SELECT o.id, e.guild_id FROM push_outbox o JOIN events e ON e.id=o.event_id WHERE NOT o.expanded ORDER BY (o.id > $1) DESC, o.id LIMIT 100")
        .bind(*cursor).fetch_all(pool).await?;
    // 未確定の先頭バッチだけを繰り返さず、末尾まで進んだら先頭へ戻る。
    *cursor = pending.last().map_or(0, |(id, _)| *id);
    let mut guilds: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for (id, guild) in pending {
        guilds.entry(guild).or_default().push(id);
    }
    let permits = tokio::sync::Semaphore::new(10);
    stream::iter(guilds)
        .map(|(guild, ids)| {
            let permits = &permits;
            async move {
                let candidates: Vec<(i32, String)> = sqlx::query_as(
                    r#"
            SELECT DISTINCT s.id, a."accountId" FROM push_subscriptions s
            JOIN user_push_settings p ON p.user_id=s.user_id
            JOIN "account" a ON a."userId"=s.user_id AND a."providerId"='discord'
            WHERE NOT s.disabled AND EXISTS (
                SELECT 1 FROM push_outbox o JOIN events e ON e.id=o.event_id
                JOIN guilds g ON g.guild_id=e.guild_id
                WHERE o.id=ANY($1) AND s.created_at <= o.fire_at AT TIME ZONE 'Asia/Tokyo'
                AND (p.scope='all' OR (p.scope='created' AND e.created_by=a."accountId"))
            )
        "#,
                )
                .bind(&ids)
                .fetch_all(pool)
                .await?;
                // 外部通信中は DB 接続を保持しない。同じ人の複数端末もキャッシュで集約する。
                let results = stream::iter(candidates.into_iter().map(|(id, user)| {
                    let guild = &guild;
                    async move {
                        // ギルドをまたぐ場合も所属照会は全体で最大10件に抑える。
                        let _permit = permits.acquire().await.expect("semaphore stays open");
                        (id, discord.push_membership(guild, &user).await)
                    }
                }))
                .buffer_unordered(10)
                .collect::<Vec<_>>()
                .await;
                let complete = results.iter().all(|(_, result)| result.is_some());
                let recipients: Vec<i32> = results
                    .into_iter()
                    .filter_map(|(id, result)| matches!(result, Some(true)).then_some(id))
                    .collect();
                let mut tx = pool.begin().await?;
                sqlx::query(
                    r#"
            INSERT INTO push_deliveries (outbox_id, subscription_id)
            SELECT DISTINCT o.id, s.id FROM push_outbox o
            JOIN events e ON e.id=o.event_id JOIN guilds g ON g.guild_id=e.guild_id
            JOIN push_subscriptions s ON s.id=ANY($2) AND NOT s.disabled
            JOIN user_push_settings p ON p.user_id=s.user_id
            JOIN "account" a ON a."userId"=s.user_id AND a."providerId"='discord'
            WHERE o.id=ANY($1) AND o.fire_at >= $3 - interval '1 hour'
              AND s.created_at <= o.fire_at AT TIME ZONE 'Asia/Tokyo'
              AND (p.scope='all' OR (p.scope='created' AND e.created_by=a."accountId"))
            ON CONFLICT DO NOTHING
        "#,
                )
                .bind(&ids)
                .bind(&recipients)
                .bind(now_jst())
                .execute(&mut *tx)
                .await?;
                // 所属不明の候補は利用者単位で再照会し、通知ごとの配信行には展開しない。
                if complete {
                    sqlx::query("UPDATE push_outbox SET expanded=true WHERE id=ANY($1)")
                        .bind(&ids)
                        .execute(&mut *tx)
                        .await?;
                }
                tx.commit().await
            }
        })
        .buffer_unordered(10)
        .try_collect::<Vec<_>>()
        .await?;
    Ok(())
}

/// 送信先の端末
#[derive(sqlx::FromRow)]
struct Target {
    subscription_id: i32,
    endpoint: String,
    p256dh: String,
    auth: String,
}

#[derive(sqlx::FromRow)]
struct Delivery {
    outbox_id: i64,
    #[sqlx(flatten)]
    target: Target,
    attempts: i32,
    locale: String,
    guild_id: String,
    guild_name: String,
    name: String,
    event_id: i32,
    start_at: NaiveDateTime,
    queued_start: NaiveDateTime,
    fire_at: NaiveDateTime,
    is_all_day: bool,
    created_at: NaiveDateTime,
    notifications: serde_json::Value,
    notify_at_start: bool,
    discord_id: String,
}

async fn deliver_one(
    state: &AppState,
    config: &PushConfig,
    client: &reqwest::Client,
) -> sqlx::Result<bool> {
    let mut tx = state.pool.begin().await?;
    // 解除済み・オフ・作成者限定の範囲外・Bot 退出・古すぎる通知は送らない。
    // リース中の配信は結果確定に任せ、別ワーカーの掃除で成功結果を失わない。
    sqlx::query(
        r#"
        UPDATE push_deliveries d SET done = true FROM push_outbox o
        WHERE d.outbox_id = o.id AND NOT d.done AND d.next_attempt_at <= now() AND (
            o.fire_at < $1 - interval '1 hour' OR NOT EXISTS (
                SELECT 1 FROM push_subscriptions s
                JOIN user_push_settings p ON p.user_id = s.user_id
                JOIN "account" a ON a."userId" = s.user_id AND a."providerId" = 'discord'
                JOIN events e ON e.id = o.event_id JOIN guilds g ON g.guild_id = e.guild_id
                WHERE s.id = d.subscription_id AND NOT s.disabled
                AND (p.scope = 'all' OR (p.scope = 'created' AND e.created_by = a."accountId"))
            ))
    "#,
    )
    .bind(now_jst())
    .execute(&mut *tx)
    .await?;
    let row: Option<Delivery> = sqlx::query_as(
        r#"
        SELECT d.outbox_id, d.subscription_id, d.attempts, s.endpoint, s.locale, s.p256dh, s.auth,
            e.guild_id, g.name AS guild_name, e.name, e.id AS event_id,
            e.start_at, o.start_at AS queued_start, o.fire_at, e.is_all_day, e.created_at, e.notifications,
            COALESCE(c.notify_at_start, true) AS notify_at_start, a."accountId" AS discord_id
        FROM push_deliveries d JOIN push_outbox o ON o.id = d.outbox_id
        JOIN push_subscriptions s ON s.id = d.subscription_id
        JOIN user_push_settings p ON p.user_id = s.user_id
        JOIN "account" a ON a."userId" = s.user_id AND a."providerId" = 'discord'
        JOIN events e ON e.id = o.event_id JOIN guilds g ON g.guild_id = e.guild_id
        LEFT JOIN guild_config c ON c.guild_id = e.guild_id
        WHERE NOT d.done AND d.next_attempt_at <= now() AND NOT s.disabled
          AND (p.scope = 'all' OR (p.scope = 'created' AND e.created_by = a."accountId"))
          AND o.fire_at >= $1 - interval '1 hour'
        ORDER BY d.next_attempt_at, d.outbox_id, d.subscription_id LIMIT 1
        FOR UPDATE OF d SKIP LOCKED
    "#,
    )
    .bind(now_jst())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(mut row) = row else {
        tx.commit().await?;
        return Ok(false);
    };
    // 1分のリースでこの試行を確保し、外部通信中は接続も行ロックも保持しない。
    sqlx::query("UPDATE push_deliveries SET attempts = attempts + 1, next_attempt_at = now() + interval '1 minute' WHERE outbox_id = $1 AND subscription_id = $2")
        .bind(row.outbox_id).bind(row.target.subscription_id).execute(&mut *tx).await?;
    tx.commit().await?;
    let start = if row.is_all_day {
        row.start_at.date().and_time(chrono::NaiveTime::MIN)
    } else {
        row.start_at
    };
    // 終日予定は、Bot が通知待ちを積んだときと同じ「終日予定の通知時刻」で確かめる (#548)。
    // 届ける段階になった通知の時刻は、そのあと設定を変えても動かないので、途中の変更で止まることはない
    let times = if row.is_all_day {
        all_day_notifications::load(&state.pool, &row.guild_id).await?
    } else {
        AllDayTimes::default()
    };
    let outcome = if start != row.queued_start
        || !still_due(&row, &times)
        || !validate_endpoint(&row.target.endpoint)
    {
        Outcome::Skip
    } else {
        match state
            .discord
            .is_current_member(&row.guild_id, &row.discord_id)
            .await
        {
            Ok(false) => Outcome::Skip,
            Err(_) => Outcome::Retry,
            Ok(true) => {
                // 所属確認の待機中に解除・オフ・予定変更があれば送らない。
                let current_locale = revalidated_locale(&state.pool, &row).await?;
                if let Some(locale) = current_locale {
                    // 所属確認の待機中に変更された端末言語をペイロードへ反映する。
                    row.locale = locale;
                    send(client, config, &row.target, &payload(&row)).await
                } else {
                    Outcome::Skip
                }
            }
        }
    };
    finish_delivery(&state.pool, &row, outcome).await?;
    Ok(true)
}

/// Bot が積んだ発火時刻が、今の予定の内容と通知の設定でも変わっていないか
fn still_due(row: &Delivery, times: &AllDayTimes) -> bool {
    let event = EventTiming {
        start_at: row.start_at,
        is_all_day: row.is_all_day,
        created_at: row.created_at,
    };
    Notification::fire_minutes(&row.notifications, row.notify_at_start)
        .into_iter()
        .any(|minutes| all_day_notifications::fire_at(&event, minutes, times) == Some(row.fire_at))
}

/// 認可・予定・端末を送信直前に再検証し、その時点の購読言語を返す。
async fn revalidated_locale(pool: &PgPool, row: &Delivery) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(r#"
                        SELECT s.locale FROM push_deliveries d JOIN push_subscriptions s ON s.id=d.subscription_id
                        JOIN user_push_settings p ON p.user_id=s.user_id
                        JOIN "account" a ON a."userId"=s.user_id AND a."providerId"='discord' AND a."accountId"=$8
                        JOIN events e ON e.id=$3 JOIN guilds g ON g.guild_id=e.guild_id
                        LEFT JOIN guild_config c ON c.guild_id=e.guild_id
                        WHERE d.outbox_id=$1 AND d.subscription_id=$2 AND NOT d.done AND d.attempts=$4
                          AND NOT s.disabled AND s.endpoint=$5 AND s.p256dh=$6 AND s.auth=$7
                          AND (p.scope='all' OR (p.scope='created' AND e.created_by=$8))
                          AND e.start_at=$9 AND e.notifications=$10 AND e.is_all_day=$11
                          AND COALESCE(c.notify_at_start,true)=$12
                "#).bind(row.outbox_id).bind(row.target.subscription_id).bind(row.event_id)
                    .bind(row.attempts + 1).bind(&row.target.endpoint).bind(&row.target.p256dh).bind(&row.target.auth)
                    .bind(&row.discord_id).bind(row.start_at).bind(&row.notifications).bind(row.is_all_day)
                    .bind(row.notify_at_start).fetch_optional(pool).await
}

async fn finish_delivery(pool: &PgPool, row: &Delivery, outcome: Outcome) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let owned: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM push_deliveries WHERE outbox_id=$1 AND subscription_id=$2 AND attempts=$3 AND NOT done FOR UPDATE)")
        .bind(row.outbox_id).bind(row.target.subscription_id).bind(row.attempts + 1).fetch_one(&mut *tx).await?;
    if owned {
        let done = record_outcome(
            &mut tx,
            row.target.subscription_id,
            row.attempts + 1,
            &outcome,
        )
        .await?;
        sqlx::query("UPDATE push_deliveries SET done = $3, next_attempt_at = now() + interval '1 minute' WHERE outbox_id = $1 AND subscription_id = $2")
            .bind(row.outbox_id).bind(row.target.subscription_id).bind(done).execute(&mut *tx).await?;
    }
    tx.commit().await
}

/// `attempts` 回目の送信結果を端末に反映し、この配信を終えるか (もう試さないか) を返す。
/// 購読が無効になった端末は削除するので、配信待ちの行も外部キーの連鎖で消える
async fn record_outcome(
    conn: &mut PgConnection,
    subscription_id: i32,
    attempts: i32,
    outcome: &Outcome,
) -> sqlx::Result<bool> {
    let exhausted = attempts >= MAX_ATTEMPTS;
    let sql = match outcome {
        Outcome::Gone => "DELETE FROM push_subscriptions WHERE id = $1",
        Outcome::Sent => {
            "UPDATE push_subscriptions SET last_sent_at = now(), failure_count = 0, disabled = false WHERE id = $1"
        }
        Outcome::Failed if exhausted => {
            "UPDATE push_subscriptions SET failure_count = failure_count + 1, disabled = failure_count + 1 >= 5 WHERE id = $1"
        }
        Outcome::Failed | Outcome::Retry => return Ok(exhausted),
        Outcome::Skip => return Ok(true),
    };
    sqlx::query(sql).bind(subscription_id).execute(conn).await?;
    Ok(true)
}
enum Outcome {
    Sent,
    Gone,
    Failed,
    Retry,
    Skip,
}

fn event_time(locale: Locale, start_at: NaiveDateTime, is_all_day: bool) -> String {
    if is_all_day {
        format!(
            "{} {}",
            locale.date(start_at),
            locale.text("終日", "All day")
        )
    } else {
        locale.datetime(start_at)
    }
}

fn payload(row: &Delivery) -> serde_json::Value {
    let time = event_time(Locale::resolve(&row.locale), row.start_at, row.is_all_day);
    serde_json::json!({
        "title": row.name, "body": format!("{}\n{}", row.guild_name, time),
        // オリジンは付けない (Service Worker が自分のオリジンで開く)
        "url": crate::dashboard_links::event_path(&row.guild_id, row.event_id, row.start_at),
        // 同じ予定の再試行・近接通知は端末上で1枚にまとめる。
        "tag": format!("event-{}", row.event_id)
    })
}

async fn send(
    client: &reqwest::Client,
    config: &PushConfig,
    target: &Target,
    payload: &serde_json::Value,
) -> Outcome {
    let info = SubscriptionInfo::new(&target.endpoint, &target.p256dh, &target.auth);
    let message = (|| {
        let mut signature = VapidSignatureBuilder::from_base64(&config.private_key, &info)?;
        signature.add_claim("sub", config.subject.as_str());
        let mut builder = WebPushMessageBuilder::new(&info);
        builder.set_vapid_signature(signature.build()?);
        builder.set_ttl(3600);
        let payload = payload.to_string();
        builder.set_payload(ContentEncoding::Aes128Gcm, payload.as_bytes());
        builder.build()
    })();
    let Ok(message) = message else {
        return Outcome::Failed;
    };
    let request = web_push::request_builder::build_request::<Vec<u8>>(message);
    let (parts, body) = request.into_parts();
    let mut request = client.post(parts.uri.to_string()).body(body);
    for (key, value) in &parts.headers {
        request = request.header(key.as_str(), value.as_bytes());
    }
    // URL、鍵、プッシュサービスの本文はログに残さない。
    match request.send().await {
        Ok(response) if response.status().is_success() => Outcome::Sent,
        Ok(response) if matches!(response.status().as_u16(), 404 | 410) => Outcome::Gone,
        _ => Outcome::Failed,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use actix_web::{App, HttpRequest, HttpResponse, HttpServer, http::StatusCode};
    use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicU16, Ordering},
    };

    pub(crate) fn config_and_public() -> (PushConfig, String) {
        // 実行時だけの鍵。秘密鍵のリテラルをテストにも保存しない。
        let mut bytes: [u8; 32] = rand::random();
        bytes[0] = 1;
        let private_key = URL_SAFE_NO_PAD.encode(bytes);
        let key = VapidSignatureBuilder::from_base64_no_sub(&private_key).unwrap();
        let public = URL_SAFE_NO_PAD.encode(key.get_public_key());
        (
            PushConfig {
                private_key,
                subject: "mailto:test@example.com".into(),
            },
            public,
        )
    }
    /// 配信の処理を動かすための最小の状態
    pub(crate) fn state(pool: &PgPool, discord: DiscordClient) -> AppState {
        AppState {
            pool: pool.clone(),
            sql_console_pool: pool.clone(),
            sql_known_words: Default::default(),
            discord,
            site_base_url: "https://discalendar.app".into(),
            event_update_locks: Default::default(),
            auth: crate::auth::AuthConfig {
                secret: "test".into(),
                cookie_names: vec![],
            },
            activity_days: moka::future::Cache::new(1),
            external_feeds: moka::future::Cache::new(1),
            external_fetch_slots: tokio::sync::Semaphore::new(3),
            api_token_rate_limits: moka::future::Cache::new(100),
            admin: Default::default(),
            started_at: chrono::Utc::now(),
        }
    }
    #[test]
    fn push_payload_uses_device_language_and_preserves_event_content() {
        let mut row = delivery("https://fcm.googleapis.com/test".into(), "test".into());
        row.start_at = "2026-12-31T23:59:00".parse().unwrap();
        row.is_all_day = true;
        row.locale = "en".into();
        let english = payload(&row);
        assert_eq!(english["title"], "予定");
        assert_eq!(english["body"], "サーバー\nDec 31, 2026 All day");
        assert_eq!(english["url"], "/dashboard/111?date=2026-12-31&event=1");
        assert_eq!(english["tag"], "event-1");
        row.locale = "fr".into();
        assert_eq!(payload(&row)["body"], "サーバー\n2026/12/31 終日");
        row.locale = "en-GB".into();
        row.is_all_day = false;
        assert_eq!(payload(&row)["body"], "サーバー\nDec 31, 2026 23:59 JST");
    }
    fn delivery(endpoint: String, public: String) -> Delivery {
        let start = now_jst();
        Delivery {
            outbox_id: 1,
            target: Target {
                subscription_id: 1,
                endpoint,
                p256dh: public,
                auth: URL_SAFE_NO_PAD.encode([1; 16]),
            },
            attempts: 0,
            locale: "ja".into(),
            guild_id: "111".into(),
            guild_name: "サーバー".into(),
            name: "予定".into(),
            event_id: 1,
            start_at: start,
            queued_start: start,
            fire_at: start,
            is_all_day: false,
            created_at: start,
            notifications: serde_json::json!([]),
            notify_at_start: true,
            discord_id: "222".into(),
        }
    }

    /// Bot と同じ「終日予定の通知時刻」で確かめないと、0:00 以外に設定したサーバーの通知が届かない (#548)
    #[test]
    fn all_day_deliveries_are_checked_against_the_guild_time() {
        let change = |at: &str, time: &str| (at.parse().unwrap(), time.parse().unwrap());
        let nine = AllDayTimes::new(vec![change("2026-12-01T12:00:00", "09:00:00")]);
        let mut row = delivery("https://fcm.googleapis.com/test".into(), "test".into());
        row.is_all_day = true;
        row.created_at = "2026-12-01T12:00:00".parse().unwrap();
        row.start_at = "2026-12-31T00:00:00".parse().unwrap();
        row.notifications = serde_json::json!([{ "num": 1, "unit": "days" }]);
        for (fire, times, expected) in [
            ("2026-12-31T09:00:00", &nine, true),
            ("2026-12-30T09:00:00", &nine, true),
            ("2026-12-31T00:00:00", &nine, false),
            ("2026-12-31T00:00:00", &AllDayTimes::default(), true),
            ("2026-12-31T09:00:00", &AllDayTimes::default(), false),
        ] {
            row.fire_at = fire.parse().unwrap();
            assert_eq!(still_due(&row, times), expected, "{fire}");
        }
        // 9:00 に積んだ通知は、配信を待っている間に設定を変えても止めない
        let changed = AllDayTimes::new(vec![
            change("2026-12-01T12:00:00", "09:00:00"),
            change("2026-12-31T09:00:10", "21:00:00"),
        ]);
        row.fire_at = "2026-12-31T09:00:00".parse().unwrap();
        assert!(still_due(&row, &changed));
        // 時間指定の予定には効かない
        row.is_all_day = false;
        assert!(!still_due(&row, &nine));
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn revalidation_uses_latest_subscription_language(pool: PgPool) {
        let mut row = delivery("https://fcm.googleapis.com/test".into(), "key".into());
        row.target.auth = "auth".into();
        sqlx::raw_sql(
            r#"
            CREATE TABLE "account" ("userId" TEXT, "providerId" TEXT, "accountId" TEXT);
            INSERT INTO "account" VALUES ('u1','discord','222');
            INSERT INTO guilds(guild_id,name) VALUES ('111','サーバー');
            INSERT INTO user_push_settings(user_id,scope) VALUES ('u1','all');
            INSERT INTO push_subscriptions(id,user_id,endpoint,p256dh,auth,device_name,locale)
                VALUES (1,'u1','https://fcm.googleapis.com/test','key','auth','端末','ja');
        "#,
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO events(id,guild_id,name,color,is_all_day,start_at,end_at,notifications,created_by) VALUES (1,'111','予定','#5865F2',false,$1,$1,'[]','222')")
            .bind(row.start_at).execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO push_outbox(id,event_id,fire_at,start_at) VALUES (1,1,$1,$1)")
            .bind(row.start_at)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO push_deliveries(outbox_id,subscription_id,attempts) VALUES (1,1,1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            revalidated_locale(&pool, &row).await.unwrap().as_deref(),
            Some("ja")
        );
        crate::models::push::set_locale(&pool, "u1", &row.target.endpoint, "en")
            .await
            .unwrap();
        row.locale = revalidated_locale(&pool, &row).await.unwrap().unwrap();
        assert!(payload(&row)["body"].as_str().unwrap().ends_with("JST"));
        assert_eq!(row.locale, "en", "取得後の言語変更を送信直前に反映する");
        crate::models::push::update_settings(
            &pool,
            "u1",
            Some(&crate::models::push::PushScope::Off),
            None,
        )
        .await
        .unwrap();
        assert!(
            revalidated_locale(&pool, &row).await.unwrap().is_none(),
            "通知の認可も引き続き再検証する"
        );
    }
    #[tokio::test]
    async fn encrypts_payload_and_classifies_push_service_responses_without_redirecting() {
        let status = Arc::new(AtomicU16::new(201));
        let server_status = status.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = HttpServer::new(move || {
            let status = server_status.clone();
            App::new().route(
                "/push",
                web::post().to(move |request: HttpRequest, bytes: web::Bytes| {
                    let code = status.load(Ordering::SeqCst);
                    async move {
                        assert_eq!(
                            request.headers().get("content-encoding").unwrap(),
                            "aes128gcm"
                        );
                        assert!(
                            request
                                .headers()
                                .get("authorization")
                                .unwrap()
                                .to_str()
                                .unwrap()
                                .starts_with("vapid ")
                        );
                        assert!(!bytes.is_empty());
                        assert!(!bytes.windows("予定".len()).any(|w| w == "予定".as_bytes()));
                        HttpResponse::build(StatusCode::from_u16(code).unwrap())
                            .insert_header(("location", "/never-follow"))
                            .finish()
                    }
                }),
            )
        })
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        tokio::spawn(server);
        let (config, public) = config_and_public();
        let row = delivery(format!("http://{address}/push"), public);
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        assert!(matches!(
            send(&client, &config, &row.target, &payload(&row)).await,
            Outcome::Sent
        ));
        for code in [404, 410] {
            status.store(code, Ordering::SeqCst);
            assert!(matches!(
                send(&client, &config, &row.target, &payload(&row)).await,
                Outcome::Gone
            ));
        }
        for code in [307, 429, 500] {
            status.store(code, Ordering::SeqCst);
            assert!(matches!(
                send(&client, &config, &row.target, &payload(&row)).await,
                Outcome::Failed
            ));
        }
        handle.stop(true).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn rechecks_membership_and_disables_only_after_five_exhausted_deliveries(pool: PgPool) {
        let present = Arc::new(AtomicBool::new(true));
        let server_present = present.clone();
        let unavailable = Arc::new(AtomicBool::new(false));
        let server_unavailable = unavailable.clone();
        let blocked = Arc::new(AtomicBool::new(false));
        let server_blocked = blocked.clone();
        let requested = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let server_requested = requested.clone();
        let server_release = release.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = HttpServer::new(move || {
            let present = server_present.clone();
            let unavailable = server_unavailable.clone();
            let blocked = server_blocked.clone();
            let requested = server_requested.clone();
            let release = server_release.clone();
            App::new().route(
                "/guilds/{guild}/members/222",
                web::get().to(move |guild: web::Path<String>| {
                    let present = present.load(Ordering::SeqCst);
                    let unavailable = unavailable.load(Ordering::SeqCst);
                    let blocked = guild.as_str() == "333" || blocked.swap(false, Ordering::SeqCst);
                    let requested = requested.clone();
                    let release = release.clone();
                    async move {
                        if blocked {
                            requested.notify_one();
                            release.notified().await;
                        }
                        if unavailable {
                            return HttpResponse::ServiceUnavailable().finish();
                        }
                        if present {
                            HttpResponse::Ok().json(serde_json::json!({"roles":[]}))
                        } else {
                            HttpResponse::NotFound().finish()
                        }
                    }
                }),
            )
        })
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        tokio::spawn(server);
        sqlx::raw_sql(r#"
            CREATE TABLE "account" ("userId" TEXT, "providerId" TEXT, "accountId" TEXT);
            INSERT INTO "account" VALUES ('u1','discord','222');
            INSERT INTO guilds (guild_id,name,locale) VALUES ('111','サーバー','ja');
            INSERT INTO events (guild_id,name,color,is_all_day,start_at,end_at,created_by)
                VALUES ('111','予定','#5865F2',false,now() AT TIME ZONE 'Asia/Tokyo',now() AT TIME ZONE 'Asia/Tokyo','222');
            INSERT INTO push_outbox (event_id,fire_at,start_at) SELECT id,start_at,start_at FROM events;
        "#).execute(&pool).await.unwrap();
        let (config, public) = config_and_public();
        crate::models::push::subscribe(
            &pool,
            "u1",
            &crate::models::push::SubscriptionInput {
                locale: "ja".into(),
                endpoint: "https://fcm.googleapis.com/fcm/send/test".into(),
                p256dh: public,
                auth: URL_SAFE_NO_PAD.encode([1; 16]),
                device_name: "端末".into(),
            },
        )
        .await
        .unwrap();
        crate::models::push::update_settings(
            &pool,
            "u1",
            Some(&crate::models::push::PushScope::All),
            None,
        )
        .await
        .unwrap();
        sqlx::query("UPDATE push_subscriptions SET created_at = now() - interval '1 hour'")
            .execute(&pool)
            .await
            .unwrap();
        let discord = DiscordClient::new("test", &format!("http://{address}")).unwrap();
        let mut cursor = 0;
        expand(&pool, &discord, &mut cursor).await.unwrap();
        present.store(false, Ordering::SeqCst);
        blocked.store(true, Ordering::SeqCst);
        let api_pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(1)
            .connect_with((*pool.connect_options()).clone())
            .await
            .unwrap();
        let state = AppState {
            pool: api_pool.clone(),
            ..state(&pool, discord)
        };
        // プッシュサービスには接続せず、ローカルの未使用ポート経由で通信失敗を再現する。
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:1").unwrap())
            .timeout(Duration::from_secs(1))
            .build()
            .unwrap();
        // 設定行を別接続がロックしていても、配信の取得を直列化しない。
        let mut locked_settings = pool.begin().await.unwrap();
        sqlx::query("SELECT user_id FROM user_push_settings FOR UPDATE")
            .execute(&mut *locked_settings)
            .await
            .unwrap();
        let responsiveness = async {
            requested.notified().await;
            tokio::time::timeout(
                Duration::from_secs(1),
                sqlx::query("SELECT 1").execute(&api_pool),
            )
            .await
            .expect("外部通信中も API の DB 接続を取得できる")
            .unwrap();
            assert!(!deliver_one(&state, &config, &client).await.unwrap());
            release.notify_one();
        };
        let (delivered, _) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(deliver_one(&state, &config, &client), responsiveness)
        })
        .await
        .expect("設定行のロックで配信の取得を妨げない");
        locked_settings.rollback().await.unwrap();
        assert!(delivered.unwrap());
        let (done,failures):(bool,i32)=sqlx::query_as("SELECT d.done,s.failure_count FROM push_deliveries d JOIN push_subscriptions s ON s.id=d.subscription_id").fetch_one(&pool).await.unwrap();
        assert!(done);
        assert_eq!(failures, 0);
        unavailable.store(true, Ordering::SeqCst);
        sqlx::query("UPDATE push_deliveries SET done=false,attempts=0,next_attempt_at=now()")
            .execute(&pool)
            .await
            .unwrap();
        assert!(deliver_one(&state, &config, &client).await.unwrap());
        let (done,failures):(bool,i32)=sqlx::query_as("SELECT d.done,s.failure_count FROM push_deliveries d JOIN push_subscriptions s ON s.id=d.subscription_id").fetch_one(&pool).await.unwrap();
        assert!(!done); // 所属確認の一時エラーは端末を失敗扱いにせず再試行待ちにする。
        assert_eq!(failures, 0);
        unavailable.store(false, Ordering::SeqCst);
        present.store(true, Ordering::SeqCst);
        blocked.store(true, Ordering::SeqCst);
        sqlx::query("UPDATE push_deliveries SET done=false,attempts=0,next_attempt_at=now()")
            .execute(&pool)
            .await
            .unwrap();
        let disable_while_checking_membership = async {
            requested.notified().await;
            crate::models::push::update_settings(
                &api_pool,
                "u1",
                Some(&crate::models::push::PushScope::Off),
                None,
            )
            .await
            .unwrap();
            release.notify_one();
        };
        let (delivered, _) = tokio::join!(
            deliver_one(&state, &config, &client),
            disable_while_checking_membership
        );
        assert!(delivered.unwrap());
        let done: bool = sqlx::query_scalar("SELECT done FROM push_deliveries")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert!(done); // 送信していたら通信失敗になり再試行待ちのままになる。
        crate::models::push::update_settings(
            &pool,
            "u1",
            Some(&crate::models::push::PushScope::All),
            None,
        )
        .await
        .unwrap();
        sqlx::query("UPDATE push_deliveries SET done=false,attempts=0,next_attempt_at=now()")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql(r#"
            INSERT INTO events (guild_id,name,color,is_all_day,start_at,end_at,created_by)
                SELECT '111','予定','#5865F2',false,now() AT TIME ZONE 'Asia/Tokyo',now() AT TIME ZONE 'Asia/Tokyo','222' FROM generate_series(1,4);
            INSERT INTO push_outbox (event_id,fire_at,start_at) SELECT id,start_at,start_at FROM events ON CONFLICT DO NOTHING;
        "#).execute(&pool).await.unwrap();
        expand(&pool, &state.discord, &mut cursor).await.unwrap();
        // 各通知の初回失敗が同じ tick に重なっても端末を停止しない。
        for _ in 0..5 {
            assert!(deliver_one(&state, &config, &client).await.unwrap());
        }
        let (disabled, failures): (bool, i32) =
            sqlx::query_as("SELECT disabled,failure_count FROM push_subscriptions")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!disabled);
        assert_eq!(failures, 0);
        for _ in 0..20 {
            sqlx::query("UPDATE push_deliveries SET next_attempt_at=now() - interval '1 second'")
                .execute(&pool)
                .await
                .unwrap();
            assert!(deliver_one(&state, &config, &client).await.unwrap());
        }
        let (disabled, failures): (bool, i32) =
            sqlx::query_as("SELECT disabled,failure_count FROM push_subscriptions")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(disabled);
        assert_eq!(failures, 5);
        // 別の配信が停止状態を記録したあと、進行中の送信が成功した場合は復帰する。
        let (outbox_id, subscription_id): (i64, i32) = sqlx::query_as("UPDATE push_deliveries SET done=false,attempts=1,next_attempt_at=now()+interval '1 minute' WHERE outbox_id=(SELECT min(id) FROM push_outbox) RETURNING outbox_id,subscription_id")
            .fetch_one(&pool).await.unwrap();
        let mut completed = delivery(String::new(), String::new());
        completed.outbox_id = outbox_id;
        completed.target.subscription_id = subscription_id;
        // 停止後に別ワーカーが掃除しても、送信中の成功結果を受け付ける。
        assert!(!deliver_one(&state, &config, &client).await.unwrap());
        finish_delivery(&pool, &completed, Outcome::Sent)
            .await
            .unwrap();
        let (disabled, failures): (bool, i32) =
            sqlx::query_as("SELECT disabled,failure_count FROM push_subscriptions")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!disabled);
        assert_eq!(failures, 0);
        assert!(!deliver_one(&state, &config, &client).await.unwrap());

        sqlx::raw_sql(r#"
            DELETE FROM push_outbox;
            UPDATE push_subscriptions SET disabled=false,failure_count=0;
            INSERT INTO push_outbox (event_id,fire_at,start_at) SELECT id,start_at,start_at FROM events;
        "#).execute(&pool).await.unwrap();
        expand(&pool, &state.discord, &mut cursor).await.unwrap();
        present.store(false, Ordering::SeqCst);
        blocked.store(true, Ordering::SeqCst);
        let later_deliveries_progress = async {
            requested.notified().await;
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let done: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM push_deliveries WHERE done)",
                    )
                    .fetch_one(&pool)
                    .await
                    .unwrap();
                    if done {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("最初の外部通信を待つ間にも後続の配信が進む");
            release.notify_one();
        };
        tokio::join!(
            deliver_batch(&state, &config, &client),
            later_deliveries_progress
        );
        let pending: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM push_deliveries WHERE NOT done)")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!pending);
        sqlx::raw_sql(r#"
            INSERT INTO guilds (guild_id,name,locale) VALUES ('333','遅いサーバー','ja'),('444','後続サーバー','ja');
            INSERT INTO events (guild_id,name,color,is_all_day,start_at,end_at,created_by)
                SELECT guild_id,'予定','#5865F2',false,now() AT TIME ZONE 'Asia/Tokyo',now() AT TIME ZONE 'Asia/Tokyo','222' FROM guilds WHERE guild_id IN ('333','444');
            INSERT INTO push_outbox (event_id,fire_at,start_at) SELECT id,start_at,start_at FROM events ON CONFLICT DO NOTHING;
            UPDATE push_deliveries SET done=false,attempts=0,next_attempt_at=now();
        "#).execute(&pool).await.unwrap();
        let other_guild_and_delivery_progress = async {
            requested.notified().await; // 333 の展開用所属照会をブロックする。
            tokio::time::timeout(Duration::from_secs(3), async {
                loop {
                    let progressed: bool = sqlx::query_scalar(r#"
                        SELECT NOT EXISTS (SELECT 1 FROM push_deliveries WHERE NOT done)
                        AND EXISTS (SELECT 1 FROM push_outbox o JOIN events e ON e.id=o.event_id WHERE e.guild_id='444' AND o.expanded)
                    "#).fetch_one(&pool).await.unwrap();
                    if progressed { break; }
                    tokio::task::yield_now().await;
                }
            }).await.expect("遅いギルドの展開中も別ギルドの展開と既存宛先への配信が進む");
            release.notify_one();
        };
        tokio::select! {
            _ = run_workers(&state, &config, &client) => panic!("workers should keep running"),
            _ = other_guild_and_delivery_progress => {}
        }
        handle.stop(true).await;
    }
}
