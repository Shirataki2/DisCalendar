//! Discord スケジュールイベントのボイス / ステージチャンネル連携 (#325) の統合テスト。

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use actix_web::{App, HttpMessage, HttpResponse, HttpServer, http::StatusCode, test, web};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::{DiscordClient, Permissions},
    models::{api_tokens, event_history, feed_tokens},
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
const CREATOR_ID: &str = "333333333333333333";
const PLAIN_MEMBER_ID: &str = "444444444444444444";

const VOICE_OK: &str = "500000000000000001";
const STAGE_OK: &str = "500000000000000002";
const VOICE_DENY_USER: &str = "500000000000000003";
const VOICE_DENY_BOT: &str = "500000000000000004";
const VOICE_HIDDEN: &str = "500000000000000005";
const VOICE_PRIVATE: &str = "500000000000000006";

#[derive(Default)]
struct RecordedRequests {
    created: Vec<Value>,
    modified: Vec<(String, Value)>,
    deleted: Vec<String>,
}

async fn start_mock_discord() -> (
    String,
    Arc<Mutex<RecordedRequests>>,
    Arc<AtomicBool>,
    actix_web::dev::ServerHandle,
) {
    let recorded = Arc::new(Mutex::new(RecordedRequests::default()));
    let recorded_srv = recorded.clone();
    let creator_revoked = Arc::new(AtomicBool::new(false));
    let creator_revoked_srv = creator_revoked.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();

    let stage_perms = Permissions::VIEW_CHANNEL
        | Permissions::CONNECT
        | Permissions::CREATE_EVENTS
        | Permissions::MANAGE_CHANNELS
        | Permissions::MUTE_MEMBERS
        | Permissions::MOVE_MEMBERS;

    let server = HttpServer::new(move || {
        let recorded = recorded_srv.clone();
        let creator_revoked = creator_revoked_srv.clone();
        App::new()
            .route(
                "/users/@me",
                web::get().to(|| async { HttpResponse::Ok().json(json!({"id": BOT_ID})) }),
            )
            .route(
                "/guilds/{guild_id}",
                web::get().to(move |guild_id: web::Path<String>| async move {
                    let id = guild_id.into_inner();
                    if id != GUILD {
                        return HttpResponse::NotFound().finish();
                    }
                    HttpResponse::Ok().json(json!({
                        "id": id,
                        "name": "テストサーバー",
                        "icon": null,
                        "owner_id": "999999999999999999",
                        "roles": [
                            {
                                "id": id,
                                "permissions": Permissions::VIEW_CHANNEL.to_string(),
                                "name": "@everyone",
                                "color": 0,
                                "position": 0,
                                "managed": false,
                                "mentionable": false
                            },
                            {
                                "id": "666666666666666666",
                                "permissions": stage_perms.to_string(),
                                "name": "Creator",
                                "color": 0,
                                "position": 1,
                                "managed": false,
                                "mentionable": false
                            },
                            {
                                "id": "777777777777777777",
                                "permissions": stage_perms.to_string(),
                                "name": "BotRole",
                                "color": 0,
                                "position": 2,
                                "managed": true,
                                "mentionable": false
                            }
                        ]
                    }))
                }),
            )
            .route(
                "/guilds/{guild_id}/members/{user_id}",
                web::get().to({
                    let creator_revoked = creator_revoked.clone();
                    move |path: web::Path<(String, String)>| {
                        let creator_revoked = creator_revoked.clone();
                        async move {
                            let (_guild_id, user_id) = path.into_inner();
                            match user_id.as_str() {
                                BOT_ID => {
                                    HttpResponse::Ok().json(json!({"roles": ["777777777777777777"]}))
                                }
                                CREATOR_ID => {
                                    if creator_revoked.load(Ordering::SeqCst) {
                                        HttpResponse::Ok().json(json!({"roles": []}))
                                    } else {
                                        HttpResponse::Ok()
                                            .json(json!({"roles": ["666666666666666666"]}))
                                    }
                                }
                                PLAIN_MEMBER_ID => HttpResponse::Ok().json(json!({"roles": []})),
                                _ => HttpResponse::NotFound().finish(),
                            }
                        }
                    }
                }),
            )
            .route(
                "/guilds/{guild_id}/channels",
                web::get().to(|| async {
                    let private_allow =
                        (Permissions::VIEW_CHANNEL | Permissions::CONNECT | Permissions::CREATE_EVENTS)
                            .to_string();
                    HttpResponse::Ok().json(json!([
                        {"id": "500000000000000099", "type": 4, "name": "通話", "position": 0},
                        {
                            "id": VOICE_OK, "type": 2, "name": "雑談", "position": 0,
                            "parent_id": "500000000000000099", "permission_overwrites": []
                        },
                        {
                            "id": STAGE_OK, "type": 13, "name": "発表会", "position": 1,
                            "parent_id": "500000000000000099", "permission_overwrites": []
                        },
                        {
                            "id": VOICE_DENY_USER, "type": 2, "name": "作成禁止VC", "position": 2,
                            "parent_id": "500000000000000099",
                            "permission_overwrites": [
                                {"id": "666666666666666666", "type": 0, "allow": "0", "deny": Permissions::CREATE_EVENTS.to_string()}
                            ]
                        },
                        {
                            "id": VOICE_DENY_BOT, "type": 2, "name": "Bot接続禁止VC", "position": 3,
                            "parent_id": "500000000000000099",
                            "permission_overwrites": [
                                {"id": "777777777777777777", "type": 0, "allow": "0", "deny": Permissions::CONNECT.to_string()}
                            ]
                        },
                        {
                            "id": VOICE_HIDDEN, "type": 2, "name": "スタッフ専用VC", "position": 4,
                            "parent_id": "500000000000000099",
                            "permission_overwrites": [
                                {"id": GUILD, "type": 0, "allow": "0", "deny": Permissions::VIEW_CHANNEL.to_string()},
                                {"id": "666666666666666666", "type": 0, "allow": "0", "deny": Permissions::VIEW_CHANNEL.to_string()},
                                {"id": BOT_ID, "type": 1, "allow": Permissions::VIEW_CHANNEL.to_string(), "deny": "0"}
                            ]
                        },
                        {
                            "id": VOICE_PRIVATE, "type": 2, "name": "限定VC", "position": 5,
                            "parent_id": "500000000000000099",
                            "permission_overwrites": [
                                {"id": GUILD, "type": 0, "allow": "0", "deny": Permissions::VIEW_CHANNEL.to_string()},
                                {"id": "666666666666666666", "type": 0, "allow": private_allow, "deny": "0"},
                                {"id": BOT_ID, "type": 1, "allow": private_allow, "deny": "0"}
                            ]
                        }
                    ]))
                }),
            )
            .route(
                "/guilds/{guild_id}/scheduled-events",
                web::post().to({
                    let recorded = recorded.clone();
                    move |body: web::Json<Value>| {
                        let recorded = recorded.clone();
                        async move {
                            recorded.lock().unwrap().created.push(body.into_inner());
                            HttpResponse::Ok().json(json!({"id": "999000111"}))
                        }
                    }
                }),
            )
            .route(
                "/guilds/{guild_id}/scheduled-events/{event_id}",
                web::patch().to({
                    let recorded = recorded.clone();
                    move |path: web::Path<(String, String)>, body: web::Json<Value>| {
                        let recorded = recorded.clone();
                        async move {
                            let (_guild_id, event_id) = path.into_inner();
                            recorded
                                .lock()
                                .unwrap()
                                .modified
                                .push((event_id, body.into_inner()));
                            HttpResponse::Ok().json(json!({"id": "999000111"}))
                        }
                    }
                }),
            )
            .route(
                "/guilds/{guild_id}/scheduled-events/{event_id}",
                web::delete().to({
                    let recorded = recorded.clone();
                    move |path: web::Path<(String, String)>| {
                        let recorded = recorded.clone();
                        async move {
                            let (_guild_id, event_id) = path.into_inner();
                            recorded.lock().unwrap().deleted.push(event_id);
                            HttpResponse::NoContent().finish()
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
    (
        format!("http://{address}"),
        recorded,
        creator_revoked,
        handle,
    )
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

#[sqlx::test(migrations = "./migrations")]
async fn voice_stage_external_lifecycle_and_permission_checks(pool: PgPool) {
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();
    let (discord_origin, recorded, _revoked, handle) = start_mock_discord().await;
    let state = build_state(pool.clone(), &discord_origin);

    let app = test::init_service(
        App::new()
            .into_utoipa_app()
            .openapi(ApiDoc::openapi())
            .app_data(state.clone())
            .app_data(web::Data::new(
                discalendar_api::attachments::AttachmentStorage::default(),
            ))
            .configure(routes::configure)
            .into_app(),
    )
    .await;

    // 1. event-channels 一覧: 非表示 VC は除外され、Bot / 操作者それぞれの不足権限が返る
    let req = test::TestRequest::get()
        .uri(&format!("/guilds/{GUILD}/event-channels"))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let channels: Value = test::read_body_json(res).await;
    let channels = channels.as_array().unwrap();
    let ids: Vec<&str> = channels.iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            VOICE_OK,
            STAGE_OK,
            VOICE_DENY_USER,
            VOICE_DENY_BOT,
            VOICE_PRIVATE
        ]
    );
    assert_eq!(channels[0]["kind"], "voice");
    assert_eq!(channels[0]["can_create_event"], true);
    assert_eq!(channels[1]["kind"], "stage");
    assert_eq!(channels[1]["can_create_event"], true);
    assert_eq!(channels[2]["can_create_event"], false);
    assert_eq!(
        channels[2]["user_missing_permissions"],
        json!(["create_events"])
    );
    assert_eq!(channels[3]["can_create_event"], false);
    assert_eq!(channels[3]["bot_missing_permissions"], json!(["connect"]));

    // 2. 権限不足・非表示・不在チャンネルでの作成は拒否される
    for (channel_id, expected_status, expected_kind) in [
        (VOICE_DENY_USER, StatusCode::FORBIDDEN, "forbidden"),
        (VOICE_DENY_BOT, StatusCode::FORBIDDEN, "bot_permission"),
        (VOICE_HIDDEN, StatusCode::BAD_REQUEST, "bad_request"),
        ("999999999999999998", StatusCode::BAD_REQUEST, "bad_request"),
    ] {
        let req = test::TestRequest::post()
            .uri(&format!("/events/{GUILD}"))
            .set_json(json!({
                "name": "通話会",
                "color": "#5865F2",
                "is_all_day": false,
                "start_at": "2030-08-22T20:00:00",
                "end_at": "2030-08-22T21:00:00",
                "discord_scheduled_event": true,
                "discord_scheduled_event_channel_id": channel_id
            }))
            .to_request();
        req.extensions_mut().insert(auth_user(CREATOR_ID));
        let res = test::call_service(&app, req).await;
        assert_eq!(res.status(), expected_status, "channel {channel_id}");
        let body: Value = test::read_body_json(res).await;
        assert_eq!(body["error"], expected_kind, "channel {channel_id}: {body}");
    }

    // 3. ボイスチャンネルで開催予定を作成
    let req = test::TestRequest::post()
        .uri(&format!("/events/{GUILD}"))
        .set_json(json!({
            "name": "ゲーム会",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T21:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": VOICE_OK
        }))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let created: Value = test::read_body_json(res).await;
    let event_id = created["id"].as_i64().unwrap() as i32;
    assert_eq!(created["discord_scheduled_event_id"], "999000111");
    assert_eq!(created["discord_scheduled_event_entity_type"], "voice");
    assert_eq!(created["discord_scheduled_event_channel_id"], VOICE_OK);
    {
        let rec = recorded.lock().unwrap();
        assert_eq!(rec.created.len(), 1);
        assert_eq!(rec.created[0]["entity_type"], 2);
        assert_eq!(rec.created[0]["channel_id"], VOICE_OK);
        assert!(rec.created[0]["entity_metadata"].is_null());
    }

    // 4. ステージチャンネルへ切り替え (PATCH)
    let req = test::TestRequest::put()
        .uri(&format!("/events/{GUILD}/{event_id}"))
        .set_json(json!({
            "name": "ゲーム会",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T21:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": STAGE_OK
        }))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let stage_updated: Value = test::read_body_json(res).await;
    assert_eq!(
        stage_updated["discord_scheduled_event_entity_type"],
        "stage"
    );
    assert_eq!(
        stage_updated["discord_scheduled_event_channel_id"],
        STAGE_OK
    );
    {
        let rec = recorded.lock().unwrap();
        let last = &rec.modified.last().unwrap().1;
        assert_eq!(last["entity_type"], 1);
        assert_eq!(last["channel_id"], STAGE_OK);
        assert!(last["entity_metadata"].is_null());
    }

    // 5. 一般メンバー (チャンネル変更権限なし): チャンネル維持編集・別チャンネル切替・外部切替・解除・削除すべて 403
    let modified_before = recorded.lock().unwrap().modified.len();
    for payload in [
        json!({
            "name": "ゲーム会 (時間変更)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": STAGE_OK
        }),
        json!({
            "name": "ゲーム会 (場所乗っ取り)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": VOICE_OK
        }),
        json!({
            "name": "ゲーム会 (外部乗っ取り)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": null
        }),
        json!({
            "name": "ゲーム会 (解除乗っ取り)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": false
        }),
    ] {
        let req = test::TestRequest::put()
            .uri(&format!("/events/{GUILD}/{event_id}"))
            .set_json(payload)
            .to_request();
        req.extensions_mut().insert(auth_user(PLAIN_MEMBER_ID));
        let res = test::call_service(&app, req).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }
    let req = test::TestRequest::delete()
        .uri(&format!("/events/{GUILD}/{event_id}"))
        .to_request();
    req.extensions_mut().insert(auth_user(PLAIN_MEMBER_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(recorded.lock().unwrap().modified.len(), modified_before);
    assert!(recorded.lock().unwrap().deleted.is_empty());

    // 権限のある CREATOR_ID なら同じチャンネルでの編集が通る
    let req = test::TestRequest::put()
        .uri(&format!("/events/{GUILD}/{event_id}"))
        .set_json(json!({
            "name": "ゲーム会 (時間変更)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": STAGE_OK
        }))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);

    // 6. 「場所を入力」(外部イベント: null) へ切り替え (PATCH)
    let req = test::TestRequest::put()
        .uri(&format!("/events/{GUILD}/{event_id}"))
        .set_json(json!({
            "name": "ゲーム会 (オフライン)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": null
        }))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let external_updated: Value = test::read_body_json(res).await;
    assert_eq!(
        external_updated["discord_scheduled_event_entity_type"],
        "external"
    );
    assert!(external_updated["discord_scheduled_event_channel_id"].is_null());
    {
        let rec = recorded.lock().unwrap();
        let last = &rec.modified.last().unwrap().1;
        assert_eq!(last["entity_type"], 3);
        assert!(last["channel_id"].is_null());
        assert_eq!(last["entity_metadata"]["location"], "集合メモ");
    }

    // 7. 変更履歴に開催場所の遷移が記録されている
    let history = event_history::list(&pool, GUILD, event_id).await.unwrap();
    assert!(history.len() >= 4);
    assert_eq!(
        history[0].before.as_ref().unwrap()["discord_entity_type"],
        "stage"
    );
    assert_eq!(
        history[0].after.as_ref().unwrap()["discord_entity_type"],
        "external"
    );

    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn redacts_private_channel_ids_and_enforces_fresh_channel_auth(pool: PgPool) {
    let (origin, recorded, creator_revoked, handle) = start_mock_discord().await;
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();

    let state = build_state(pool.clone(), &origin);
    let app = test::init_service(
        App::new()
            .into_utoipa_app()
            .openapi(ApiDoc::openapi())
            .app_data(state.clone())
            .app_data(web::Data::new(
                discalendar_api::attachments::AttachmentStorage::default(),
            ))
            .configure(routes::configure)
            .into_app(),
    )
    .await;

    // 1. CREATOR_ID が非公開チャンネル (VOICE_PRIVATE) と公開チャンネル (VOICE_OK) の予定を作成
    let create_req = |name: &str, channel_id: &str| {
        let req = test::TestRequest::post()
            .uri(&format!("/events/{GUILD}"))
            .set_json(json!({
                "name": name,
                "color": "#5865F2",
                "is_all_day": false,
                "start_at": "2030-08-22T19:00:00",
                "end_at": "2030-08-22T21:00:00",
                "discord_scheduled_event": true,
                "discord_scheduled_event_channel_id": channel_id
            }))
            .to_request();
        req.extensions_mut().insert(auth_user(CREATOR_ID));
        req
    };
    let res = test::call_service(&app, create_req("限定会議", VOICE_PRIVATE)).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let private_event: Value = test::read_body_json(res).await;
    let private_event_id = private_event["id"].as_i64().unwrap() as i32;

    let res = test::call_service(&app, create_req("公開雑談", VOICE_OK)).await;
    assert_eq!(res.status(), StatusCode::CREATED);

    // 2. 予定一覧: 閲覧権限のある CREATOR_ID には VOICE_PRIVATE が見え、ない PLAIN_MEMBER_ID には伏せられる
    let req = test::TestRequest::get()
        .uri(&format!(
            "/events/{GUILD}?start=2030-08-01T00:00:00&end=2030-09-01T00:00:00"
        ))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let creator_list: Vec<Value> = test::read_body_json(res).await;
    let creator_priv = creator_list
        .iter()
        .find(|e| e["id"].as_i64() == Some(i64::from(private_event_id)))
        .unwrap();
    assert_eq!(
        creator_priv["discord_scheduled_event_channel_id"],
        VOICE_PRIVATE
    );

    let req = test::TestRequest::get()
        .uri(&format!(
            "/events/{GUILD}?start=2030-08-01T00:00:00&end=2030-09-01T00:00:00"
        ))
        .to_request();
    req.extensions_mut().insert(auth_user(PLAIN_MEMBER_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let plain_list: Vec<Value> = test::read_body_json(res).await;
    let plain_priv = plain_list
        .iter()
        .find(|e| e["id"].as_i64() == Some(i64::from(private_event_id)))
        .unwrap();
    assert_eq!(plain_priv["discord_scheduled_event_entity_type"], "voice");
    assert!(plain_priv["discord_scheduled_event_channel_id"].is_null());
    let plain_pub = plain_list.iter().find(|e| e["name"] == "公開雑談").unwrap();
    assert_eq!(plain_pub["discord_scheduled_event_channel_id"], VOICE_OK);

    // 予定検索 (#488) でも同じように伏せる
    for (user, expected) in [
        (CREATOR_ID, json!(VOICE_PRIVATE)),
        (PLAIN_MEMBER_ID, Value::Null),
    ] {
        let req = test::TestRequest::get()
            .uri(&format!(
                "/events/{GUILD}/search?q=%E9%99%90%E5%AE%9A&scope=all"
            ))
            .to_request();
        req.extensions_mut().insert(auth_user(user));
        let res = test::call_service(&app, req).await;
        assert_eq!(res.status(), StatusCode::OK);
        let result: Value = test::read_body_json(res).await;
        assert_eq!(result["events"].as_array().unwrap().len(), 1);
        assert_eq!(result["events"][0]["id"], private_event_id);
        assert_eq!(
            result["events"][0]["discord_scheduled_event_channel_id"],
            expected
        );
    }

    // 予定 1 件の取得 (#542) でも同じように伏せる
    for (user, expected) in [
        (CREATOR_ID, json!(VOICE_PRIVATE)),
        (PLAIN_MEMBER_ID, Value::Null),
    ] {
        let req = test::TestRequest::get()
            .uri(&format!("/events/{GUILD}/{private_event_id}"))
            .to_request();
        req.extensions_mut().insert(auth_user(user));
        let res = test::call_service(&app, req).await;
        assert_eq!(res.status(), StatusCode::OK);
        let event: Value = test::read_body_json(res).await;
        assert_eq!(event["discord_scheduled_event_entity_type"], "voice");
        assert_eq!(event["discord_scheduled_event_channel_id"], expected);
    }

    // 3. 変更履歴: PLAIN_MEMBER_ID には VOICE_PRIVATE の ID が伏せられる
    let req = test::TestRequest::get()
        .uri(&format!("/events/{GUILD}/{private_event_id}/history"))
        .to_request();
    req.extensions_mut().insert(auth_user(PLAIN_MEMBER_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let plain_history: Vec<Value> = test::read_body_json(res).await;
    assert!(!plain_history.is_empty());
    for entry in &plain_history {
        if let Some(after) = entry["after"].as_object() {
            assert!(after["discord_channel_id"].is_null());
        }
    }

    // 4. iCal フィード: 公開チャンネル (VOICE_OK) のみ URL を出し、非公開 (VOICE_PRIVATE) は出さない
    let token = feed_tokens::generate_token();
    feed_tokens::upsert(
        &pool,
        GUILD,
        &token,
        CREATOR_ID,
        discalendar_api::models::now_jst(),
    )
    .await
    .unwrap();
    let req = test::TestRequest::get()
        .uri(&format!("/feeds/{token}.ics"))
        .to_request();
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let ics = String::from_utf8(test::read_body(res).await.to_vec()).unwrap();
    assert!(ics.contains(VOICE_OK));
    assert!(!ics.contains(VOICE_PRIVATE));

    // 5. 権限取り消し直後 (キャッシュ破棄なし): CREATOR_ID のロールを剥がすと即座に 403 になる
    let created_before = recorded.lock().unwrap().created.len();
    creator_revoked.store(true, Ordering::SeqCst);
    let res = test::call_service(&app, create_req("権限剥奪後の作成", VOICE_OK)).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    assert_eq!(recorded.lock().unwrap().created.len(), created_before);

    // 既存チャンネル連携予定の変更も即座に 403
    let req = test::TestRequest::put()
        .uri(&format!("/events/{GUILD}/{private_event_id}"))
        .set_json(json!({
            "name": "権限剥奪後の編集",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true
        }))
        .to_request();
    req.extensions_mut().insert(auth_user(CREATOR_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    handle.stop(true).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn hooks_idempotency_distinguishes_omitted_vs_null_channel_id(pool: PgPool) {
    let (origin, _recorded, creator_revoked, handle) = start_mock_discord().await;
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();

    let issued = api_tokens::create(
        &pool,
        GUILD,
        "hook-test",
        api_tokens::ApiTokenScope::Write,
        None,
        CREATOR_ID,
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

    // ボイスチャンネル連携の予定を作成
    let req = test::TestRequest::post()
        .uri(&format!("/hooks/guilds/{GUILD}/events"))
        .insert_header(("Authorization", auth_header.as_str()))
        .set_json(json!({
            "name": "フック予定",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T19:00:00",
            "end_at": "2030-08-22T21:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": VOICE_OK
        }))
        .to_request();
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let created: Value = test::read_body_json(res).await;
    let event_id = created["id"].as_i64().unwrap() as i32;

    // 同じ Idempotency-Key で「省略 (維持)」の更新を実行
    let req = test::TestRequest::put()
        .uri(&format!("/hooks/guilds/{GUILD}/events/{event_id}"))
        .insert_header(("Authorization", auth_header.as_str()))
        .insert_header(("Idempotency-Key", "channel-null-vs-omitted"))
        .set_json(json!({
            "name": "フック予定 (更新)",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T19:00:00",
            "end_at": "2030-08-22T21:00:00",
            "discord_scheduled_event": true
        }))
        .to_request();
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);
    let updated: Value = test::read_body_json(res).await;
    assert_eq!(updated["discord_scheduled_event_channel_id"], VOICE_OK);

    // 同じ Idempotency-Key で「明示 null (外部切替)」を送ると 409 Conflict になる
    let req = test::TestRequest::put()
        .uri(&format!("/hooks/guilds/{GUILD}/events/{event_id}"))
        .insert_header(("Authorization", auth_header.as_str()))
        .insert_header(("Idempotency-Key", "channel-null-vs-omitted"))
        .set_json(json!({
            "name": "フック予定 (更新)",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T19:00:00",
            "end_at": "2030-08-22T21:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": null
        }))
        .to_request();
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);

    // 非公開チャンネル (VOICE_PRIVATE) で作成した冪等応答は、発行者の閲覧権限剥奪後に再送すると ID が伏せられる
    let private_body = json!({
        "name": "フック限定予定",
        "color": "#5865F2",
        "is_all_day": false,
        "start_at": "2030-08-22T19:00:00",
        "end_at": "2030-08-22T21:00:00",
        "discord_scheduled_event": true,
        "discord_scheduled_event_channel_id": VOICE_PRIVATE
    });
    let req = test::TestRequest::post()
        .uri(&format!("/hooks/guilds/{GUILD}/events"))
        .insert_header(("Authorization", auth_header.as_str()))
        .insert_header(("Idempotency-Key", "private-replay-redaction"))
        .set_json(private_body.clone())
        .to_request();
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let created_private: Value = test::read_body_json(res).await;
    assert_eq!(
        created_private["discord_scheduled_event_channel_id"],
        VOICE_PRIVATE
    );

    creator_revoked.store(true, Ordering::SeqCst);
    let req = test::TestRequest::post()
        .uri(&format!("/hooks/guilds/{GUILD}/events"))
        .insert_header(("Authorization", auth_header.as_str()))
        .insert_header(("Idempotency-Key", "private-replay-redaction"))
        .set_json(private_body)
        .to_request();
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::CREATED);
    let replayed_private: Value = test::read_body_json(res).await;
    assert!(replayed_private["discord_scheduled_event_channel_id"].is_null());

    handle.stop(true).await;
}
