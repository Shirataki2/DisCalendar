//! 自分宛てのお知らせ (Web の 🔔、#526) の統合テスト。
//! 宛先と所属による絞り込み・既読・日程調整の確定からの書き込み・掃除を、実 DB と Discord のモックで確かめる。

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use actix_web::{App, HttpMessage, HttpResponse, HttpServer, http::StatusCode, test, web};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::{DiscordClient, Permissions},
    models::user_notifications::PAGE_SIZE,
    openapi::ApiDoc,
    routes,
    state::{AdminConfig, AppState},
    user_notifications::{MAX_PER_USER, RETENTION_DAYS, poll_deadlines_passed, prune},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::OpenApi as _;
use utoipa_actix_web::AppExt;

const BOT_ID: &str = "900000000000000001";
/// テストの利用者が所属しているサーバー
const HOME: &str = "111111111111111111";
const SECOND: &str = "111111111111111112";
/// 利用者が退出したサーバー (Bot はいる)
const LEFT: &str = "111111111111111113";
/// 所属を確認できないサーバー (Discord が 500 を返す)
const DOWN: &str = "111111111111111114";

const ME: &str = "333333333333333333";
const OTHER: &str = "444444444444444444";
const THIRD: &str = "555555555555555555";

/// Discord のモックの状態
#[derive(Default)]
struct Mock {
    /// メンバー情報を聞かれたサーバー
    asked: Mutex<Vec<String>>,
    /// スケジュールイベントの作成を失敗させる
    fail_scheduled_events: AtomicBool,
}

async fn start_mock_discord() -> (String, Arc<Mock>, actix_web::dev::ServerHandle) {
    let mock = Arc::new(Mock::default());
    let shared = web::Data::from(mock.clone());
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(move || {
        App::new()
            .app_data(shared.clone())
            .route(
                "/users/@me",
                web::get().to(|| async { HttpResponse::Ok().json(json!({"id": BOT_ID})) }),
            )
            .route(
                "/guilds/{guild_id}",
                web::get().to(|guild_id: web::Path<String>| async move {
                    let id = guild_id.into_inner();
                    HttpResponse::Ok().json(json!({
                        "id": id,
                        "name": "テストサーバー",
                        "icon": null,
                        "owner_id": "999999999999999999",
                        "roles": [{
                            "id": id,
                            "permissions": (Permissions::VIEW_CHANNEL
                                | Permissions::CREATE_EVENTS).to_string(),
                            "name": "@everyone",
                            "color": 0,
                            "position": 0,
                            "managed": false,
                            "mentionable": false
                        }]
                    }))
                }),
            )
            .route(
                "/guilds/{guild_id}/members/{user_id}",
                web::get().to(
                    |path: web::Path<(String, String)>, mock: web::Data<Mock>| async move {
                        let (guild_id, _) = path.into_inner();
                        mock.asked.lock().unwrap().push(guild_id.clone());
                        match guild_id.as_str() {
                            LEFT => HttpResponse::NotFound().finish(),
                            DOWN => HttpResponse::InternalServerError().finish(),
                            _ => HttpResponse::Ok().json(json!({"roles": []})),
                        }
                    },
                ),
            )
            .route(
                "/guilds/{guild_id}/scheduled-events",
                web::post().to(|mock: web::Data<Mock>| async move {
                    if mock.fail_scheduled_events.load(Ordering::SeqCst) {
                        HttpResponse::InternalServerError().finish()
                    } else {
                        HttpResponse::Ok().json(json!({"id": "999000111"}))
                    }
                }),
            )
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    tokio::spawn(server);
    (format!("http://{address}"), mock, handle)
}

fn build_state(pool: PgPool, discord_origin: &str) -> web::Data<AppState> {
    web::Data::new(AppState {
        pool: pool.clone(),
        sql_console_pool: pool,
        sql_known_words: Default::default(),
        discord: DiscordClient::new("test-bot-token", discord_origin).unwrap(),
        site_base_url: "https://discalendar.app".into(),
        event_update_locks: Default::default(),
        auth: AuthConfig {
            secret: "test-secret".into(),
            cookie_names: vec!["test".into()],
        },
        activity_days: moka::future::Cache::new(10),
        external_feeds: moka::future::Cache::new(10),
        external_fetch_slots: tokio::sync::Semaphore::new(4),
        api_token_rate_limits: moka::future::Cache::new(1000),
        admin: AdminConfig::default(),
        started_at: chrono::Utc::now(),
    })
}

macro_rules! init_app {
    ($pool:expr, $origin:expr) => {
        test::init_service(
            App::new()
                .into_utoipa_app()
                .openapi(ApiDoc::openapi())
                .app_data(build_state($pool.clone(), &$origin))
                .app_data(web::Data::new(
                    discalendar_api::attachments::AttachmentStorage::default(),
                ))
                .configure(routes::configure)
                .into_app(),
        )
        .await
    };
}

/// `user` としてリクエストを送り、ステータスと本文 (空なら null) を返す
macro_rules! send {
    ($app:expr, $user:expr, $req:expr) => {{
        let req = $req.to_request();
        let user: Option<&str> = $user;
        if let Some(user) = user {
            req.extensions_mut().insert(auth_user(user));
        }
        let res = test::call_service($app, req).await;
        let status = res.status();
        let body = test::read_body(res).await;
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        (status, body)
    }};
}

fn auth_user(discord_user_id: &str) -> AuthUser {
    AuthUser {
        id: format!("user-{discord_user_id}"),
        name: format!("user-{discord_user_id}"),
        discord_user_id: discord_user_id.to_owned(),
    }
}

fn get(uri: &str) -> test::TestRequest {
    test::TestRequest::get().uri(uri)
}

fn read(body: Value) -> test::TestRequest {
    test::TestRequest::post()
        .uri("/users/@me/notifications/read")
        .set_json(body)
}

const LIST: &str = "/users/@me/notifications";
const UNREAD: &str = "/users/@me/notifications/unread-count";

fn ids(page: &Value) -> Vec<i64> {
    page["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["id"].as_i64().unwrap())
        .collect()
}

async fn insert_guild(pool: &PgPool, guild_id: &str, name: &str) {
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, $2, 'ja')")
        .bind(guild_id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
}

async fn insert_event(pool: &PgPool, guild_id: &str, name: &str) -> i32 {
    sqlx::query_scalar(
        "INSERT INTO events (guild_id, name, notifications, color, is_all_day, start_at, end_at, created_at)
         VALUES ($1, $2, '[]'::jsonb, '#123456', false, '2099-10-01T20:00:00', '2099-10-01T21:00:00', now())
         RETURNING id",
    )
    .bind(guild_id)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_notification(
    pool: &PgPool,
    user: &str,
    guild_id: &str,
    event_id: Option<i32>,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO user_notifications (discord_user_id, guild_id, kind, event_id, params)
         VALUES ($1, $2, 'poll_confirmed', $3, '{\"poll_title\": \"合宿\"}'::jsonb) RETURNING id",
    )
    .bind(user)
    .bind(guild_id)
    .bind(event_id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn unread_ids(pool: &PgPool, user: &str) -> Vec<i64> {
    sqlx::query_scalar(
        "SELECT id FROM user_notifications WHERE discord_user_id = $1 AND read_at IS NULL ORDER BY id",
    )
    .bind(user)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn only_own_notifications_can_be_read(pool: PgPool) {
    insert_guild(&pool, HOME, "ホーム").await;
    let (origin, _mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    let mine = insert_notification(&pool, ME, HOME, None).await;
    let theirs = insert_notification(&pool, OTHER, HOME, None).await;

    // 未ログインでは使えない
    for req in [get(LIST), get(UNREAD), read(json!({"ids": [mine]}))] {
        let (status, _) = send!(&app, None, req);
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    let (status, page) = send!(&app, Some(ME), get(LIST));
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ids(&page), [mine]);
    assert_eq!(page["has_more"], false);
    let first = &page["notifications"][0];
    assert_eq!(first["kind"], "poll_confirmed");
    assert_eq!(first["guild_id"], HOME);
    assert_eq!(first["guild_name"], "ホーム");
    assert_eq!(first["params"]["poll_title"], "合宿");
    assert_eq!(first["read_at"], Value::Null);
    assert_eq!(send!(&app, Some(ME), get(UNREAD)).1["count"], 1);

    // 他人の ID を混ぜても、既読になるのは自分の分だけ
    let (status, _) = send!(&app, Some(ME), read(json!({"ids": [mine, theirs]})));
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(unread_ids(&pool, ME).await.is_empty());
    assert_eq!(unread_ids(&pool, OTHER).await, [theirs]);
    let (status, _) = send!(&app, Some(ME), read(json!({"up_to": theirs})));
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(unread_ids(&pool, OTHER).await, [theirs]);

    // 既読にしても一覧には残る
    let (_, page) = send!(&app, Some(ME), get(LIST));
    assert_eq!(ids(&page), [mine]);
    assert!(page["notifications"][0]["read_at"].is_string());
    assert_eq!(send!(&app, Some(ME), get(UNREAD)).1["count"], 0);
    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn guilds_without_confirmed_membership_are_excluded(pool: PgPool) {
    for (guild_id, name) in [(HOME, "ホーム"), (LEFT, "退出済み"), (DOWN, "確認不可")] {
        insert_guild(&pool, guild_id, name).await;
    }
    let (origin, mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    let left = insert_notification(&pool, ME, LEFT, None).await;
    let down = insert_notification(&pool, ME, DOWN, None).await;
    let home = insert_notification(&pool, ME, HOME, None).await;
    // 既読しかないサーバーは、未読数のために所属を確かめない
    let second = insert_notification(&pool, ME, SECOND, None).await;
    send!(&app, Some(ME), read(json!({"ids": [second]})));
    assert!(mock.asked.lock().unwrap().is_empty());

    let (status, unread) = send!(&app, Some(ME), get(UNREAD));
    assert_eq!(status, StatusCode::OK);
    assert_eq!(unread["count"], 1);
    assert!(!mock.asked.lock().unwrap().iter().any(|id| id == SECOND));

    // 退出した・確認できないサーバーの分だけが除かれ、全体は失敗しない
    let (status, page) = send!(&app, Some(ME), get(LIST));
    assert_eq!(status, StatusCode::OK);
    assert_eq!(ids(&page), [second, home]);
    assert!(!page.to_string().contains("退出済み"));

    // 一覧に出なかった分は、「すべて既読」でも未読のまま残る
    let (status, _) = send!(&app, Some(ME), read(json!({"up_to": second})));
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(unread_ids(&pool, ME).await, [left, down]);
    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn read_all_keeps_newer_notifications_unread(pool: PgPool) {
    insert_guild(&pool, HOME, "ホーム").await;
    let (origin, _mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    insert_notification(&pool, ME, HOME, None).await;
    insert_notification(&pool, ME, HOME, None).await;
    let (_, page) = send!(&app, Some(ME), get(LIST));
    let newest = ids(&page)[0];
    // 一覧を開いた後、「すべて既読」を押す前に届いたもの
    let arrived = insert_notification(&pool, ME, HOME, None).await;

    let (status, _) = send!(&app, Some(ME), read(json!({"up_to": newest})));
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(unread_ids(&pool, ME).await, [arrived]);
    assert_eq!(send!(&app, Some(ME), get(UNREAD)).1["count"], 1);

    // 対象の指定はどちらか一方だけ
    for body in [
        json!({}),
        json!({"ids": [arrived], "up_to": arrived}),
        json!({"ids": []}),
        json!({"ids": vec![arrived; MAX_PER_USER as usize + 1]}),
    ] {
        let (status, _) = send!(&app, Some(ME), read(body));
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(unread_ids(&pool, ME).await, [arrived]);
    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn list_returns_current_event_or_null(pool: PgPool) {
    insert_guild(&pool, HOME, "ホーム").await;
    let (origin, _mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    let moved = insert_event(&pool, HOME, "動いた予定").await;
    let trashed = insert_event(&pool, HOME, "ゴミ箱の予定").await;
    let purged = insert_event(&pool, HOME, "完全に消えた予定").await;
    for event_id in [moved, trashed, purged] {
        insert_notification(&pool, ME, HOME, Some(event_id)).await;
    }
    sqlx::query("UPDATE events SET start_at='2099-11-05T09:30:00', end_at='2099-11-05T10:00:00' WHERE id=$1")
        .bind(moved)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE events SET deleted_at=now() WHERE id=$1")
        .bind(trashed)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM events WHERE id=$1")
        .bind(purged)
        .execute(&pool)
        .await
        .unwrap();

    let (_, page) = send!(&app, Some(ME), get(LIST));
    let events: Vec<&Value> = page["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| &n["event"])
        .collect();
    // 新しい順: 完全に削除 → ゴミ箱 → 日時が動いた
    assert_eq!(events[0], &Value::Null);
    assert_eq!(events[1], &Value::Null);
    assert_eq!(
        events[2],
        &json!({"id": moved, "start_at": "2099-11-05T09:30:00"})
    );
    // 開けない予定のお知らせも、未読のまま一覧に残る
    assert_eq!(send!(&app, Some(ME), get(UNREAD)).1["count"], 3);
    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn list_is_paged_newest_first(pool: PgPool) {
    for guild_id in [HOME, SECOND] {
        insert_guild(&pool, guild_id, "サーバー").await;
    }
    let (origin, _mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    let mut all = Vec::new();
    for i in 0..PAGE_SIZE + 2 {
        let guild_id = if i % 2 == 0 { HOME } else { SECOND };
        all.push(insert_notification(&pool, ME, guild_id, None).await);
    }
    all.reverse();

    let (_, first) = send!(&app, Some(ME), get(LIST));
    assert_eq!(ids(&first), all[..PAGE_SIZE as usize]);
    assert_eq!(first["has_more"], true);
    let before = ids(&first).last().copied().unwrap();
    let (_, second) = send!(&app, Some(ME), get(&format!("{LIST}?before={before}")));
    assert_eq!(ids(&second), all[PAGE_SIZE as usize..]);
    assert_eq!(second["has_more"], false);
    handle.stop(true).await;
}

/// 候補 1 つの日程調整を作り、`voters` に回答させる。(日程調整の ID, 候補の ID)
async fn insert_poll(pool: &PgPool, title: &str, voters: &[&str]) -> (i32, i32) {
    let poll_id: i32 = sqlx::query_scalar(
        "INSERT INTO schedule_polls (guild_id, title, created_by, created_at)
         VALUES ($1, $2, $3, now()) RETURNING id",
    )
    .bind(HOME)
    .bind(title)
    .bind(ME)
    .fetch_one(pool)
    .await
    .unwrap();
    let mut options = Vec::new();
    for (position, day) in ["2099-10-01", "2099-10-02"].into_iter().enumerate() {
        let id: i32 = sqlx::query_scalar(
            "INSERT INTO schedule_poll_options (poll_id, start_at, end_at, is_all_day, position)
             VALUES ($1, ($2 || 'T20:00:00')::timestamp, ($2 || 'T21:00:00')::timestamp, false, $3)
             RETURNING id",
        )
        .bind(poll_id)
        .bind(day)
        .bind(position as i32)
        .fetch_one(pool)
        .await
        .unwrap();
        options.push(id);
    }
    for voter in voters {
        // 候補ごとに 1 行ずつ回答が入る。お知らせは 1 人 1 件にまとまる
        for option_id in &options {
            sqlx::query(
                "INSERT INTO schedule_poll_votes (option_id, user_id, answer, updated_at)
                 VALUES ($1, $2, 'no', now())",
            )
            .bind(option_id)
            .bind(voter)
            .execute(pool)
            .await
            .unwrap();
        }
    }
    (poll_id, options[0])
}

fn confirm(poll_id: i32, option_id: i32, version: i32, discord: bool) -> test::TestRequest {
    let mut event = json!({
        "name": "確定した合宿",
        "color": "#123456",
        "start_at": "2099-10-01T20:00:00",
        "end_at": "2099-10-01T21:00:00",
        "notifications": [],
        "discord_scheduled_event": discord,
    });
    if discord {
        event["location"] = json!("会議室");
    }
    test::TestRequest::post()
        .uri(&format!("/polls/{HOME}/{poll_id}/confirm"))
        .set_json(json!({
            "option_id": option_id,
            "expected_version": version,
            "event": event,
        }))
}

async fn recipients(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT discord_user_id FROM user_notifications ORDER BY discord_user_id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn poll_confirmation_notifies_voters_once(pool: PgPool) {
    insert_guild(&pool, HOME, "ホーム").await;
    let (origin, _mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    // Discord 連携なし・ありのどちらの経路でも同じ
    for discord in [false, true] {
        sqlx::query("DELETE FROM user_notifications")
            .execute(&pool)
            .await
            .unwrap();
        let (poll_id, option_id) = insert_poll(&pool, "合宿の日程", &[ME, OTHER, THIRD]).await;
        // 別の日程調整にだけ回答した人には届かない
        insert_poll(&pool, "無関係", &["666666666666666666"]).await;

        // 版が古い確定は失敗し、お知らせも残らない
        let (status, _) = send!(&app, Some(ME), confirm(poll_id, option_id, 99, discord));
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(recipients(&pool).await.is_empty());

        let (status, body) = send!(&app, Some(ME), confirm(poll_id, option_id, 1, discord));
        assert_eq!(status, StatusCode::CREATED, "{body}");
        // 確定した本人を除き、複数の候補に回答していても 1 人 1 件
        assert_eq!(recipients(&pool).await, [OTHER, THIRD]);
        let (_, page) = send!(&app, Some(OTHER), get(LIST));
        let notification = &page["notifications"][0];
        assert_eq!(
            notification["params"],
            json!({
                "poll_title": "合宿の日程",
                "event_name": "確定した合宿",
                "start_at": "2099-10-01T20:00:00",
                "end_at": "2099-10-01T21:00:00",
                "is_all_day": false,
            })
        );
        assert_eq!(notification["event"]["id"], body["event"]["id"]);

        // 確定済みをもう一度確定しても増えない
        let (status, _) = send!(&app, Some(OTHER), confirm(poll_id, option_id, 2, discord));
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(recipients(&pool).await, [OTHER, THIRD]);
    }
    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn failed_confirmation_leaves_no_notification(pool: PgPool) {
    insert_guild(&pool, HOME, "ホーム").await;
    let (origin, mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    let (poll_id, option_id) = insert_poll(&pool, "合宿の日程", &[OTHER]).await;

    // Discord にイベントを作れなければ、確定ごと取りやめになる
    mock.fail_scheduled_events.store(true, Ordering::SeqCst);
    let (status, _) = send!(&app, Some(ME), confirm(poll_id, option_id, 1, true));
    assert!(status.is_server_error(), "{status}");
    assert!(recipients(&pool).await.is_empty());

    // お知らせを書いた後の失敗 (コミット時に制約で落ちる) でも残らない
    sqlx::raw_sql(
        "CREATE FUNCTION reject_confirm() RETURNS trigger LANGUAGE plpgsql AS
           $$ BEGIN RAISE EXCEPTION 'rejected at commit'; END $$;
         CREATE CONSTRAINT TRIGGER reject_confirm AFTER INSERT ON user_notifications
           DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION reject_confirm();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (status, _) = send!(&app, Some(ME), confirm(poll_id, option_id, 1, false));
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(recipients(&pool).await.is_empty());
    let status: String = sqlx::query_scalar("SELECT status FROM schedule_polls WHERE id = $1")
        .bind(poll_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(status, "open");
    handle.stop(true).await;
}

/// 締切のお知らせは、いま開ける日程調整と確定したかどうかを返す (#545)
#[sqlx::test(migrations = "./migrations")]
async fn deadline_notifications_return_the_current_poll_or_null(pool: PgPool) {
    insert_guild(&pool, HOME, "ホーム").await;
    let (origin, _mock, handle) = start_mock_discord().await;
    let app = init_app!(pool, origin);
    let (poll_id, _) = insert_poll(&pool, "合宿の日程", &[OTHER]).await;
    sqlx::query("UPDATE schedule_polls SET deadline = '2099-09-01T00:00:00' WHERE id = $1")
        .bind(poll_id)
        .execute(&pool)
        .await
        .unwrap();
    let now = "2099-09-01T00:00:00".parse().unwrap();
    assert_eq!(poll_deadlines_passed(&pool, now).await.unwrap(), 1);
    // 回答した人には届かない
    assert_eq!(recipients(&pool).await, [ME]);

    for (change, expected) in [
        (None, json!({"id": poll_id, "confirmed": false})),
        (
            Some("UPDATE schedule_polls SET status = 'confirmed'"),
            json!({"id": poll_id, "confirmed": true}),
        ),
        (Some("DELETE FROM schedule_polls"), Value::Null),
    ] {
        if let Some(sql) = change {
            sqlx::query(sql).execute(&pool).await.unwrap();
        }
        let (_, page) = send!(&app, Some(ME), get(LIST));
        let notification = &page["notifications"][0];
        assert_eq!(notification["kind"], "poll_deadline_passed");
        assert_eq!(notification["params"], json!({"poll_title": "合宿の日程"}));
        assert_eq!(notification["event"], Value::Null);
        assert_eq!(notification["poll"], expected);
    }
    handle.stop(true).await;
}

/// 適用した時点で締切を過ぎていた日程調整には送らず、受付中のものだけを後で送る (#545)
#[sqlx::test(migrations = false)]
async fn deadlines_passed_before_the_migration_are_not_notified(pool: PgPool) {
    const VERSION: i64 = 20270102162925;
    let mut before = sqlx::migrate!("./migrations");
    before.migrations = std::borrow::Cow::Owned(
        before
            .iter()
            .filter(|m| m.version < VERSION)
            .cloned()
            .collect(),
    );
    before.run(&pool).await.unwrap();
    insert_guild(&pool, HOME, "ホーム").await;
    let now = discalendar_api::models::now_jst();
    for (title, offset) in [("適用前", -1), ("適用後", 60)] {
        sqlx::query(
            "INSERT INTO schedule_polls (guild_id, title, created_by, created_at, deadline)
             VALUES ($1, $2, $3, now(), $4)",
        )
        .bind(HOME)
        .bind(title)
        .bind(ME)
        .bind(now + chrono::Duration::minutes(offset))
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();

    let later = now + chrono::Duration::hours(2);
    assert_eq!(poll_deadlines_passed(&pool, later).await.unwrap(), 1);
    let titles: Vec<String> =
        sqlx::query_scalar("SELECT params->>'poll_title' FROM user_notifications")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(titles, ["適用後"]);

    // 戻すと締切のお知らせだけが消え、もう一度適用しても同じものは送らない
    insert_notification(&pool, ME, HOME, None).await;
    sqlx::query("UPDATE schedule_polls SET deadline = $1")
        .bind(now)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20270102164641_drop_poll_invitees.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20270102162925_drop_poll_deadline_notices.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    before.run(&pool).await.unwrap();
    let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM user_notifications")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(kinds, ["poll_confirmed"]);
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    assert_eq!(poll_deadlines_passed(&pool, later).await.unwrap(), 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn prune_removes_expired_and_excess(pool: PgPool) {
    let expired = insert_notification(&pool, OTHER, HOME, None).await;
    let recent = insert_notification(&pool, OTHER, HOME, None).await;
    for (id, days) in [(expired, RETENTION_DAYS + 1), (recent, RETENTION_DAYS - 1)] {
        sqlx::query(
            "UPDATE user_notifications SET created_at = now() - make_interval(days => $2) WHERE id = $1",
        )
        .bind(id)
        .bind(days)
        .execute(&pool)
        .await
        .unwrap();
    }
    sqlx::query(
        "INSERT INTO user_notifications (discord_user_id, guild_id, kind, params)
         SELECT $1, $2, 'poll_confirmed', '{}'::jsonb FROM generate_series(1, $3)",
    )
    .bind(ME)
    .bind(HOME)
    .bind(MAX_PER_USER as i32 + 5)
    .execute(&pool)
    .await
    .unwrap();
    let before = unread_ids(&pool, ME).await;

    assert_eq!(prune(&pool).await.unwrap(), 6);
    // 上限を超えた古い 5 件と、期限切れの 1 件だけが消える
    assert_eq!(unread_ids(&pool, ME).await, before[5..]);
    assert_eq!(unread_ids(&pool, OTHER).await, [recent]);
    assert_eq!(prune(&pool).await.unwrap(), 0);
}

/// 端末に送るかの設定。指定した項目だけが、セッション本人の分だけ変わる
#[sqlx::test(migrations = "./migrations")]
async fn push_settings_can_be_changed_one_at_a_time(pool: PgPool) {
    let app = init_app!(pool, "http://127.0.0.1:1");
    let put = |body: Value| {
        test::TestRequest::put()
            .uri("/users/@me/push-settings")
            .set_json(body)
    };
    const SETTINGS: &str = "/users/@me/push-subscriptions";

    for (body, scope, personal) in [
        (json!({"personal": false}), "off", false),
        // 自分宛てのお知らせを知らない、前の版の画面からの保存
        (json!({"scope": "created"}), "created", false),
        (json!({"personal": true}), "created", true),
        (json!({"scope": "all", "personal": false}), "all", false),
    ] {
        let (status, _) = send!(&app, Some(ME), put(body.clone()));
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
        let (_, settings) = send!(&app, Some(ME), get(SETTINGS));
        assert_eq!(settings["scope"], scope, "{body}");
        assert_eq!(settings["personal"], personal, "{body}");
    }
    for body in [
        json!({}),
        json!({"scope": "unknown"}),
        json!({"personal": "yes"}),
    ] {
        let (status, _) = send!(&app, Some(ME), put(body.clone()));
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    }
    let (_, other) = send!(&app, Some(OTHER), get(SETTINGS));
    assert_eq!(other["scope"], "off");
    assert_eq!(other["personal"], true);
}
