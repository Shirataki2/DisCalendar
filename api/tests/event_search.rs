//! サーバー内の全期間の予定検索 (#488、`GET /events/{guild_id}/search`)。
//! 閲覧できないチャンネルの伏せ処理は、チャンネル権限のモックがある `discord_event_channels.rs` で確かめる。

use actix_web::{App, HttpMessage as _, HttpResponse, HttpServer, http::StatusCode, test, web};
use chrono::{Duration, NaiveDateTime};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::{DiscordClient, Permissions},
    models::{
        events::{self, EventInput, SearchScope},
        now_jst,
    },
    openapi::ApiDoc,
    recurring, routes,
    state::{AdminConfig, AppState},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::OpenApi as _;
use utoipa_actix_web::AppExt as _;

const GUILD: &str = "111111111111111111";
const OTHER_GUILD: &str = "222222222222222222";
const MEMBER_ID: &str = "333333333333333333";
const OUTSIDER_ID: &str = "444444444444444444";

fn dt(s: &str) -> NaiveDateTime {
    s.parse().unwrap()
}

/// 予定を直接入れて ID を返す (長さは 1 時間)
async fn insert(
    pool: &PgPool,
    guild: &str,
    name: &str,
    description: Option<&str>,
    location: Option<&str>,
    start_at: NaiveDateTime,
) -> i32 {
    sqlx::query_scalar(
        "INSERT INTO events (guild_id, name, description, location, notifications, is_all_day, start_at, end_at)
         VALUES ($1, $2, $3, $4, '[]'::jsonb, false, $5, $6) RETURNING id",
    )
    .bind(guild)
    .bind(name)
    .bind(description)
    .bind(location)
    .bind(start_at)
    .bind(start_at + Duration::hours(1))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn search_ids(
    pool: &PgPool,
    keyword: &str,
    scope: SearchScope,
    now: NaiveDateTime,
) -> Vec<i32> {
    events::search(pool, GUILD, keyword, scope, now, events::SEARCH_LIMIT)
        .await
        .unwrap()
        .into_iter()
        .map(|e| e.id)
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn matches_name_description_and_location_within_scope(pool: PgPool) {
    let now = dt("2026-08-15T12:00:00");
    let older = insert(
        &pool,
        GUILD,
        "定例会",
        None,
        None,
        dt("2024-01-10T10:00:00"),
    )
    .await;
    let past = insert(
        &pool,
        GUILD,
        "飲み会",
        Some("定例のあと"),
        None,
        dt("2026-07-01T10:00:00"),
    )
    .await;
    let current = insert(&pool, GUILD, "Sprint 定例", None, None, now).await;
    let future = insert(
        &pool,
        GUILD,
        "発表",
        None,
        Some("定例会議室"),
        dt("2029-08-30T10:00:00"),
    )
    .await;
    insert(&pool, GUILD, "無関係", Some("自由参加"), Some("駅前"), now).await;
    // 他のサーバーの予定とゴミ箱 (#159) の予定は出ない
    insert(&pool, OTHER_GUILD, "定例", None, None, now).await;
    let gone = insert(&pool, GUILD, "定例", None, None, now).await;
    let mut conn = pool.acquire().await.unwrap();
    assert!(
        events::soft_delete(&mut conn, GUILD, gone, MEMBER_ID, now)
            .await
            .unwrap()
    );

    // 未来は早い順、過去は新しい順。ちょうど今始まる予定はどちらにも入る (Bot の `/search` と同じ)
    assert_eq!(
        search_ids(&pool, "定例", SearchScope::Future, now).await,
        [current, future]
    );
    assert_eq!(
        search_ids(&pool, "定例", SearchScope::Past, now).await,
        [current, past, older]
    );
    assert_eq!(
        search_ids(&pool, "定例", SearchScope::All, now).await,
        [older, past, current, future]
    );
    // 英字は大文字・小文字を区別しない
    assert_eq!(
        search_ids(&pool, "sPRINT", SearchScope::All, now).await,
        [current]
    );
    assert!(
        search_ids(&pool, "存在しない", SearchScope::All, now)
            .await
            .is_empty()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn treats_like_wildcards_literally(pool: PgPool) {
    let now = dt("2026-08-15T12:00:00");
    let percent = insert(&pool, GUILD, "100%達成", None, None, now).await;
    insert(&pool, GUILD, "1000達成", None, None, now).await;
    let underscore = insert(&pool, GUILD, "x", Some("a_b"), None, now).await;
    insert(&pool, GUILD, "x", Some("acb"), None, now).await;
    let backslash = insert(&pool, GUILD, "x", None, Some(r"c\d"), now).await;

    for (keyword, expected) in [
        ("%", percent),
        ("0%達", percent),
        ("_", underscore),
        ("a_b", underscore),
        (r"\", backslash),
    ] {
        assert_eq!(
            search_ids(&pool, keyword, SearchScope::All, now).await,
            [expected],
            "{keyword}"
        );
    }
}

/// Discord の代わり。GUILD に MEMBER_ID だけが参加している
async fn start_mock_discord() -> (String, actix_web::dev::ServerHandle) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(|| {
        App::new()
            .route(
                "/guilds/{guild_id}",
                web::get().to(|guild_id: web::Path<String>| async move {
                    if *guild_id != GUILD {
                        return HttpResponse::NotFound().finish();
                    }
                    HttpResponse::Ok().json(json!({
                        "id": GUILD,
                        "name": "テストサーバー",
                        "icon": null,
                        "owner_id": "999999999999999999",
                        "roles": [{
                            "id": GUILD,
                            "permissions": Permissions::VIEW_CHANNEL.to_string(),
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
                web::get().to(|path: web::Path<(String, String)>| async move {
                    if path.1 == MEMBER_ID {
                        HttpResponse::Ok().json(json!({"roles": []}))
                    } else {
                        HttpResponse::NotFound().finish()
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
    (format!("http://{address}"), handle)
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

/// 検索を呼ぶ。`params` はクエリ文字列に組み立てる
macro_rules! get {
    ($app:expr, $guild:expr, $user:expr, $params:expr) => {{
        let query = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs($params)
            .finish();
        let req = test::TestRequest::get()
            .uri(&format!("/events/{}/search?{query}", $guild))
            .to_request();
        let user: Option<&str> = $user;
        if let Some(id) = user {
            req.extensions_mut().insert(AuthUser {
                id: format!("user-{id}"),
                name: format!("user-{id}"),
                discord_user_id: id.to_owned(),
            });
        }
        test::call_service(&$app, req).await
    }};
}

macro_rules! app {
    ($state:expr) => {
        test::init_service(
            App::new()
                .into_utoipa_app()
                .openapi(ApiDoc::openapi())
                .app_data($state)
                .app_data(web::Data::new(
                    discalendar_api::attachments::AttachmentStorage::default(),
                ))
                .configure(routes::configure)
                .into_app(),
        )
        .await
    };
}

#[sqlx::test(migrations = "./migrations")]
async fn requires_membership_and_valid_keyword(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    let start = now_jst() + Duration::days(1);
    let id = insert(&pool, GUILD, "定例", None, None, start).await;
    insert(&pool, OTHER_GUILD, "定例", None, None, start).await;

    // 未ログイン・非メンバー・Bot 未参加のサーバー
    for (guild, user, status) in [
        (GUILD, None, StatusCode::UNAUTHORIZED),
        (GUILD, Some(OUTSIDER_ID), StatusCode::FORBIDDEN),
        (OTHER_GUILD, Some(MEMBER_ID), StatusCode::FORBIDDEN),
    ] {
        let res = get!(app, guild, user, [("q", "定例")]);
        assert_eq!(res.status(), status, "{guild} {user:?}");
    }

    let max = "あ".repeat(events::SEARCH_KEYWORD_MAX_CHARS);
    let over = "あ".repeat(events::SEARCH_KEYWORD_MAX_CHARS + 1);
    for (params, status) in [
        (vec![], StatusCode::BAD_REQUEST),
        (vec![("q", "")], StatusCode::BAD_REQUEST),
        (vec![("q", " \u{3000}")], StatusCode::BAD_REQUEST),
        (vec![("q", over.as_str())], StatusCode::BAD_REQUEST),
        (vec![("q", "a\0b")], StatusCode::BAD_REQUEST),
        (
            vec![("q", "定例"), ("scope", "unknown")],
            StatusCode::BAD_REQUEST,
        ),
        (vec![("q", max.as_str())], StatusCode::OK),
    ] {
        let res = get!(app, GUILD, Some(MEMBER_ID), &params);
        assert_eq!(res.status(), status, "{params:?}");
    }

    // 前後の空白は除く。範囲の既定は未来
    let res = get!(app, GUILD, Some(MEMBER_ID), [("q", " 定例 ")]);
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = test::read_body_json(res).await;
    assert_eq!(body["truncated"], false);
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["id"], id);
    let res = get!(
        app,
        GUILD,
        Some(MEMBER_ID),
        [("q", "定例"), ("scope", "past")]
    );
    let body: Value = test::read_body_json(res).await;
    assert_eq!(body, json!({"events": [], "truncated": false}));
    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn reports_when_results_exceed_the_limit(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    let limit = events::SEARCH_LIMIT;
    let start = now_jst() + Duration::days(1);
    let first = insert(&pool, GUILD, "定例", None, None, start).await;
    sqlx::query(
        "INSERT INTO events (guild_id, name, notifications, is_all_day, start_at, end_at)
         SELECT $1, '定例', '[]'::jsonb, false, $2 + n * interval '1 day', $2 + n * interval '1 day'
         FROM generate_series(1, $3) n",
    )
    .bind(GUILD)
    .bind(start)
    .bind(i32::try_from(limit).unwrap() - 1)
    .execute(&pool)
    .await
    .unwrap();

    // ちょうど上限なら切り詰めない
    let res = get!(app, GUILD, Some(MEMBER_ID), [("q", "定例")]);
    let body: Value = test::read_body_json(res).await;
    assert_eq!(body["events"].as_array().unwrap().len() as i64, limit);
    assert_eq!(body["truncated"], false);

    let last = insert(
        &pool,
        GUILD,
        "定例",
        None,
        None,
        start + Duration::days(500),
    )
    .await;
    let res = get!(app, GUILD, Some(MEMBER_ID), [("q", "定例")]);
    let body: Value = test::read_body_json(res).await;
    let found = body["events"].as_array().unwrap();
    assert_eq!(found.len() as i64, limit);
    assert_eq!(body["truncated"], true);
    // 並び順の先頭から残す
    assert_eq!(found[0]["id"], first);
    assert!(found.iter().all(|e| e["id"] != last));
    handle.stop(false).await;
}

/// 誰も開いていない月の繰り返し予定も、検索の前に補充されて見つかる
#[sqlx::test(migrations = "./migrations")]
async fn fills_recurring_events_before_searching(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    let start = now_jst().date().and_hms_opt(10, 0, 0).unwrap() + Duration::days(100);
    let body: EventInput = serde_json::from_value(json!({
        "name": "読書会",
        "color": "#2196F3",
        "start_at": start,
        "end_at": start + Duration::hours(1),
        "recurrence_rule": {"frequency": "daily", "end": {"type": "count", "count": 3}}
    }))
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let row = events::create(&mut *tx, GUILD, &body, start, MEMBER_ID)
        .await
        .unwrap();
    recurring::attach_created(&mut tx, GUILD, row.id, &body, MEMBER_ID)
        .await
        .unwrap();
    // 作成時に先の回まで作られていても、まだ補充されていない状態から始める
    sqlx::query("DELETE FROM events WHERE guild_id = $1 AND id <> $2")
        .bind(GUILD)
        .bind(row.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query("UPDATE event_series SET generated_from = NULL, generated_until = NULL")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let res = get!(app, GUILD, Some(MEMBER_ID), [("q", "読書")]);
    assert_eq!(res.status(), StatusCode::OK);
    let body: Value = test::read_body_json(res).await;
    let found = body["events"].as_array().unwrap();
    assert_eq!(found.len(), 3, "{found:?}");
    assert!(
        found
            .iter()
            .all(|e| e["recurrence"]["series_id"].is_number())
    );

    // 予定 1 件の取得 (#542) も、繰り返しの情報まで含めて同じ形で返す
    let req = test::TestRequest::get()
        .uri(&format!("/events/{GUILD}/{}", found[1]["id"]))
        .to_request();
    req.extensions_mut().insert(AuthUser {
        id: format!("user-{MEMBER_ID}"),
        name: format!("user-{MEMBER_ID}"),
        discord_user_id: MEMBER_ID.to_owned(),
    });
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let detail: Value = test::read_body_json(res).await;
    assert_eq!(detail, found[1]);
    handle.stop(false).await;
}
