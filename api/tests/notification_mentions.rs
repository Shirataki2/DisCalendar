//! 予定の更新で、変更前から付いていた通知メンションを検証し直さないこと (#459) の統合テスト。
//! 新しく付けるメンションは、従来どおり操作者の権限と対象の存在を検証する。

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use actix_web::{App, HttpMessage, HttpResponse, HttpServer, http::StatusCode, test, web};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::{DiscordClient, Permissions},
    models::api_tokens,
    openapi::ApiDoc,
    routes,
    state::{AdminConfig, AppState},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::OpenApi as _;
use utoipa_actix_web::AppExt;

const GUILD: &str = "111111111111111111";
const BOT_ID: &str = "900000000000000001";
/// 「全てのロールにメンション」権限を持つメンバー
const ANNOUNCER_ID: &str = "333333333333333333";
/// 権限の無い一般メンバー
const PLAIN_ID: &str = "444444444444444444";
/// サーバーを抜けたメンバー (メンバー取得が 404)
const DEPARTED_ID: &str = "555555555555555555";
const ANNOUNCER_ROLE: &str = "666666666666666666";
/// メンション可能なロール
const OPEN_ROLE: &str = "777777777777777777";
/// メンション不可のロール (指定には「全てのロールにメンション」権限が要る)
const QUIET_ROLE: &str = "888888888888888888";
/// 削除済みのロール (ギルドのロール一覧に無い)
const DELETED_ROLE: &str = "222222222222222222";

async fn start_mock_discord(
    departed_lookups: Arc<AtomicUsize>,
) -> (String, actix_web::dev::ServerHandle) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(move || {
        let departed_lookups = departed_lookups.clone();
        App::new()
            .route(
                "/users/@me",
                web::get().to(|| async { HttpResponse::Ok().json(json!({"id": BOT_ID})) }),
            )
            .route(
                "/guilds/{guild_id}",
                web::get().to(|guild_id: web::Path<String>| async move {
                    let id = guild_id.into_inner();
                    if id != GUILD {
                        return HttpResponse::NotFound().finish();
                    }
                    let role = |id: &str, name: &str, permissions: u64, mentionable: bool| {
                        json!({
                            "id": id, "permissions": permissions.to_string(), "name": name,
                            "color": 0, "position": 1, "managed": false, "mentionable": mentionable
                        })
                    };
                    HttpResponse::Ok().json(json!({
                        "id": id,
                        "name": "テストサーバー",
                        "icon": null,
                        "owner_id": "999999999999999999",
                        "roles": [
                            role(GUILD, "@everyone", Permissions::VIEW_CHANNEL, false),
                            role(ANNOUNCER_ROLE, "Announcer", Permissions::MENTION_EVERYONE, false),
                            role(OPEN_ROLE, "Open", 0, true),
                            role(QUIET_ROLE, "Quiet", 0, false),
                        ]
                    }))
                }),
            )
            .route(
                "/guilds/{guild_id}/members/{user_id}",
                web::get().to(move |path: web::Path<(String, String)>| {
                    let departed_lookups = departed_lookups.clone();
                    async move {
                        let (_guild_id, user_id) = path.into_inner();
                        match user_id.as_str() {
                            ANNOUNCER_ID => {
                                HttpResponse::Ok().json(json!({"roles": [ANNOUNCER_ROLE]}))
                            }
                            PLAIN_ID | BOT_ID => HttpResponse::Ok().json(json!({"roles": []})),
                            DEPARTED_ID => {
                                departed_lookups.fetch_add(1, Ordering::SeqCst);
                                HttpResponse::NotFound().finish()
                            }
                            _ => HttpResponse::NotFound().finish(),
                        }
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

fn auth_user(discord_user_id: &str) -> AuthUser {
    AuthUser {
        id: format!("user-{discord_user_id}"),
        name: format!("user-{discord_user_id}"),
        discord_user_id: discord_user_id.to_owned(),
    }
}

fn event_body(name: &str, start: &str, end: &str) -> Value {
    json!({
        "name": name,
        "color": "#5865F2",
        "is_all_day": false,
        "start_at": start,
        "end_at": end,
    })
}

async fn stored_mentions(pool: &PgPool, event_id: i64) -> Value {
    sqlx::query_scalar("SELECT notification_mentions FROM events WHERE id = $1")
        .bind(event_id as i32)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn set_mentions(pool: &PgPool, event_id: i64, mentions: Value) {
    sqlx::query("UPDATE events SET notification_mentions = $2 WHERE id = $1")
        .bind(event_id as i32)
        .bind(mentions)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn retained_mentions_are_not_revalidated_but_new_ones_are(pool: PgPool) {
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();
    let departed_lookups = Arc::new(AtomicUsize::new(0));
    let (origin, handle) = start_mock_discord(departed_lookups.clone()).await;
    let state = build_state(pool.clone(), &origin);
    let app = test::init_service(
        App::new()
            .into_utoipa_app()
            .openapi(ApiDoc::openapi())
            .app_data(state)
            .app_data(web::Data::new(
                discalendar_api::attachments::AttachmentStorage::default(),
            ))
            .configure(routes::configure)
            .into_app(),
    )
    .await;

    macro_rules! call {
        ($req:expr, $user:expr) => {{
            let req = $req.to_request();
            req.extensions_mut().insert(auth_user($user));
            let res = test::call_service(&app, req).await;
            let status = res.status();
            let body: Value = test::read_body_json(res).await;
            (status, body)
        }};
    }

    // 1. 権限のあるメンバーが @everyone とメンション不可ロールに通知する予定を作る
    let mut body = event_body("定例会", "2030-08-22T20:00:00", "2030-08-22T21:00:00");
    body["notification_mentions"] =
        json!([{"type": "everyone"}, {"type": "role", "id": QUIET_ROLE}]);
    let (status, created) = call!(
        test::TestRequest::post()
            .uri(&format!("/events/{GUILD}"))
            .set_json(&body),
        ANNOUNCER_ID
    );
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let event_id = created["id"].as_i64().unwrap();
    // その後ロールが消え、メンション先のユーザーがサーバーを抜けた状態にする
    let mentions = json!([
        {"type": "everyone"},
        {"type": "role", "id": QUIET_ROLE},
        {"type": "role", "id": DELETED_ROLE},
        {"type": "user", "id": DEPARTED_ID}
    ]);
    set_mentions(&pool, event_id, mentions.clone()).await;

    // 2. 権限の無いメンバーがメンションに触れずにタイトルを直す (フォームは現在の指定をそのまま送る)
    let mut body = event_body("定例会 (改)", "2030-08-22T20:00:00", "2030-08-22T21:00:00");
    body["notification_mentions"] = mentions.clone();
    let (status, updated) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{event_id}"))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["name"], "定例会 (改)");
    assert_eq!(stored_mentions(&pool, event_id).await, mentions);

    // 3. ドラッグ移動 (メンションを省略) も通り、メンションは維持される
    let (status, updated) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{event_id}"))
            .set_json(event_body(
                "定例会 (改)",
                "2030-08-23T20:00:00",
                "2030-08-23T21:00:00"
            )),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(updated["start_at"], "2030-08-23T20:00:00");
    assert_eq!(stored_mentions(&pool, event_id).await, mentions);

    // 4. 残っているメンションを外すのも通る
    let mut body = event_body("定例会 (改)", "2030-08-23T20:00:00", "2030-08-23T21:00:00");
    body["notification_mentions"] = json!([{"type": "everyone"}]);
    let (status, updated) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{event_id}"))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{updated}");
    assert_eq!(
        stored_mentions(&pool, event_id).await,
        json!([{"type": "everyone"}])
    );
    // 退出済みユーザーの在籍確認は一度も Discord に問い合わせていない
    assert_eq!(departed_lookups.load(Ordering::SeqCst), 0);

    // 5. 新しく付けるメンションは従来どおり検証する (権限の無い人が足すことはできない)
    for (mention, expected) in [
        (
            json!({"type": "role", "id": QUIET_ROLE}),
            StatusCode::FORBIDDEN,
        ),
        (
            json!({"type": "role", "id": DELETED_ROLE}),
            StatusCode::BAD_REQUEST,
        ),
        (
            json!({"type": "user", "id": DEPARTED_ID}),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let mut body = event_body("定例会 (改)", "2030-08-23T20:00:00", "2030-08-23T21:00:00");
        body["notification_mentions"] = json!([{"type": "everyone"}, mention]);
        let (status, res) = call!(
            test::TestRequest::put()
                .uri(&format!("/events/{GUILD}/{event_id}"))
                .set_json(&body),
            PLAIN_ID
        );
        assert_eq!(status, expected, "{mention}: {res}");
    }
    assert_eq!(
        stored_mentions(&pool, event_id).await,
        json!([{"type": "everyone"}])
    );
    // 一度外した @everyone を付け直すのも新規扱いで拒否される
    let other = {
        let (status, created) = call!(
            test::TestRequest::post()
                .uri(&format!("/events/{GUILD}"))
                .set_json(event_body(
                    "別の予定",
                    "2030-08-24T20:00:00",
                    "2030-08-24T21:00:00"
                )),
            PLAIN_ID
        );
        assert_eq!(status, StatusCode::CREATED, "{created}");
        created["id"].as_i64().unwrap()
    };
    let mut body = event_body("別の予定", "2030-08-24T20:00:00", "2030-08-24T21:00:00");
    body["notification_mentions"] = json!([{"type": "everyone"}]);
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{other}"))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    // メンション可能なロールは誰でも新しく付けられる
    body["notification_mentions"] = json!([{"type": "role", "id": OPEN_ROLE}]);
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{other}"))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{res}");

    // 6. 件数の上限は保存する値全体で見る (残っているものも数える)
    let mut many: Vec<Value> = (1..=9)
        .map(|n| json!({"type": "role", "id": format!("1{n:017}")}))
        .collect();
    many.push(json!({"type": "everyone"}));
    set_mentions(&pool, event_id, Value::Array(many.clone())).await;
    many.push(json!({"type": "role", "id": OPEN_ROLE}));
    let mut body = event_body("定例会 (改)", "2030-08-23T20:00:00", "2030-08-23T21:00:00");
    body["notification_mentions"] = Value::Array(many);
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{event_id}"))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::BAD_REQUEST, "{res}");

    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn future_scope_only_retains_mentions_on_every_affected_occurrence(pool: PgPool) {
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();
    let (origin, handle) = start_mock_discord(Arc::default()).await;
    let state = build_state(pool.clone(), &origin);
    let app = test::init_service(
        App::new()
            .into_utoipa_app()
            .openapi(ApiDoc::openapi())
            .app_data(state)
            .app_data(web::Data::new(
                discalendar_api::attachments::AttachmentStorage::default(),
            ))
            .configure(routes::configure)
            .into_app(),
    )
    .await;

    macro_rules! call {
        ($req:expr, $user:expr) => {{
            let req = $req.to_request();
            req.extensions_mut().insert(auth_user($user));
            let res = test::call_service(&app, req).await;
            let status = res.status();
            let body: Value = test::read_body_json(res).await;
            (status, body)
        }};
    }

    // 単発の @everyone 付き予定 (権限のあるメンバーが作成)
    // 繰り返しの回は近い期間だけ展開されるので、来週の日付で作る
    let day =
        (chrono::Utc::now() + chrono::Duration::hours(9)).date_naive() + chrono::Duration::days(7);
    let start = format!("{day}T19:00:00");
    let end = format!("{day}T20:00:00");
    let weekday = chrono::Datelike::weekday(&day).num_days_from_monday();
    let mut body = event_body("勉強会", &start, &end);
    body["notification_mentions"] = json!([{"type": "everyone"}]);
    let (status, created) = call!(
        test::TestRequest::post()
            .uri(&format!("/events/{GUILD}"))
            .set_json(&body),
        ANNOUNCER_ID
    );
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let single_id = created["id"].as_i64().unwrap();

    // 権限の無いメンバーが繰り返しにすると、新しい回にも @everyone が付くので検証される
    body["recurrence_rule"] =
        json!({"frequency": "weekly", "weekdays": [weekday], "end": {"type": "count", "count": 3}});
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{single_id}"))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");

    // 権限のあるメンバーなら繰り返しにできる
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{single_id}"))
            .set_json(&body),
        ANNOUNCER_ID
    );
    assert_eq!(status, StatusCode::OK, "{res}");
    let version = res["recurrence"]["version"].clone();
    let ids: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM events WHERE guild_id = $1 AND series_id IS NOT NULL ORDER BY start_at",
    )
    .bind(GUILD)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 3);

    // 最後の回だけ @everyone を外す
    set_mentions(&pool, ids[2].into(), json!([])).await;

    // 「この回以降」で最初の回を直すと、最後の回にも @everyone が付くので検証される
    let mut body = event_body("勉強会 (改)", &start, &end);
    body["notification_mentions"] = json!([{"type": "everyone"}]);
    body["scope"] = json!("future");
    body["expected_series_version"] = version;
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{}", ids[0]))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");

    // 展開済みの回すべてに付いていても、まだ展開していない先の回を作るひな形に無ければ検証される
    set_mentions(&pool, ids[2].into(), json!([{"type": "everyone"}])).await;
    sqlx::query(
        "UPDATE event_series SET template = jsonb_set(template, '{notification_mentions}', '[]')
         WHERE id = (SELECT series_id FROM events WHERE id = $1)",
    )
    .bind(ids[0])
    .execute(&pool)
    .await
    .unwrap();
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{}", ids[0]))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");
    // ひな形にも付いていれば「この回以降」でも検証し直さずに通る
    sqlx::query(
        "UPDATE event_series SET template = jsonb_set(template, '{notification_mentions}', '[{\"type\":\"everyone\"}]')
         WHERE id = (SELECT series_id FROM events WHERE id = $1)",
    )
    .bind(ids[0])
    .execute(&pool)
    .await
    .unwrap();
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{}", ids[0]))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{res}");
    let ids: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM events WHERE guild_id = $1 AND series_id IS NOT NULL ORDER BY start_at",
    )
    .bind(GUILD)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(ids.len(), 3);

    // 個別に変更して @everyone を外した回 (例外) は書き込まれないので、引き継ぎの判定に含めない
    set_mentions(&pool, ids[2].into(), json!([])).await;
    sqlx::query(
        "INSERT INTO event_series_exceptions (series_id, original_start_at, event_id)
         SELECT series_id, original_start_at, id FROM events WHERE id = $1",
    )
    .bind(ids[2])
    .execute(&pool)
    .await
    .unwrap();
    body["expected_series_version"] = res["recurrence"]["version"].clone();
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{}", ids[0]))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{res}");
    // 例外の回は外したまま
    assert_eq!(stored_mentions(&pool, ids[2].into()).await, json!([]));
    let ids: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM events WHERE guild_id = $1 AND series_id IS NOT NULL ORDER BY start_at",
    )
    .bind(GUILD)
    .fetch_all(&pool)
    .await
    .unwrap();

    // 「この回のみ」なら、その回に付いていた @everyone は検証し直さずに通る
    body["scope"] = json!("this");
    let (status, res) = call!(
        test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{}", ids[0]))
            .set_json(&body),
        PLAIN_ID
    );
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(
        stored_mentions(&pool, ids[0].into()).await,
        json!([{"type": "everyone"}])
    );

    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn api_token_updates_keep_retained_mentions(pool: PgPool) {
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();
    let (origin, handle) = start_mock_discord(Arc::default()).await;
    let issued = api_tokens::create(
        &pool,
        GUILD,
        "hook-test",
        api_tokens::ApiTokenScope::Write,
        None,
        ANNOUNCER_ID,
    )
    .await
    .unwrap();
    let auth_header = format!("Bearer {}", issued.token);
    let state = build_state(pool.clone(), &origin);
    let app = test::init_service(
        App::new()
            .into_utoipa_app()
            .openapi(ApiDoc::openapi())
            .app_data(state)
            .app_data(web::Data::new(
                discalendar_api::attachments::AttachmentStorage::default(),
            ))
            .configure(routes::configure)
            .into_app(),
    )
    .await;

    macro_rules! hook {
        ($req:expr) => {{
            let req = $req
                .insert_header(("Authorization", auth_header.as_str()))
                .to_request();
            let res = test::call_service(&app, req).await;
            let status = res.status();
            let body: Value = test::read_body_json(res).await;
            (status, body)
        }};
    }

    let (status, created) = hook!(
        test::TestRequest::post()
            .uri(&format!("/hooks/guilds/{GUILD}/events"))
            .set_json(event_body(
                "フック予定",
                "2030-08-22T19:00:00",
                "2030-08-22T21:00:00"
            ))
    );
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let event_id = created["id"].as_i64().unwrap();
    // Web で権限のある人が @everyone と、後に抜けたメンバーを付けた状態
    let mentions = json!([{"type": "everyone"}, {"type": "user", "id": DEPARTED_ID}]);
    set_mentions(&pool, event_id, mentions.clone()).await;

    // API トークンには @everyone の権限を委譲しないが、付いたままの更新は通る
    let (status, res) = hook!(
        test::TestRequest::put()
            .uri(&format!("/hooks/guilds/{GUILD}/events/{event_id}"))
            .set_json(event_body(
                "フック予定 (改)",
                "2030-08-23T19:00:00",
                "2030-08-23T21:00:00"
            ))
    );
    assert_eq!(status, StatusCode::OK, "{res}");
    assert_eq!(stored_mentions(&pool, event_id).await, mentions);

    // 新しく付ける @everyone は従来どおり拒否される
    sqlx::query("UPDATE events SET notification_mentions = '[]' WHERE id = $1")
        .bind(event_id as i32)
        .execute(&pool)
        .await
        .unwrap();
    let mut body = event_body(
        "フック予定 (改)",
        "2030-08-23T19:00:00",
        "2030-08-23T21:00:00",
    );
    body["notification_mentions"] = json!([{"type": "everyone"}]);
    let (status, res) = hook!(
        test::TestRequest::put()
            .uri(&format!("/hooks/guilds/{GUILD}/events/{event_id}"))
            .set_json(&body)
    );
    assert_eq!(status, StatusCode::FORBIDDEN, "{res}");

    handle.stop(true).await;
}
