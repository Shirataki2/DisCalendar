//! Discord スケジュールイベントのボイス / ステージチャンネル連携 (#325) の統合テスト。

use std::sync::{Arc, Mutex};

use actix_web::{App, HttpMessage, HttpResponse, HttpServer, http::StatusCode, test, web};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::{DiscordClient, Permissions},
    models::event_history,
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

#[derive(Default)]
struct RecordedRequests {
    created: Vec<Value>,
    modified: Vec<(String, Value)>,
}

async fn start_mock_discord() -> (
    String,
    Arc<Mutex<RecordedRequests>>,
    actix_web::dev::ServerHandle,
) {
    let recorded = Arc::new(Mutex::new(RecordedRequests::default()));
    let recorded_srv = recorded.clone();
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
                web::get().to(|path: web::Path<(String, String)>| async move {
                    let (_guild_id, user_id) = path.into_inner();
                    match user_id.as_str() {
                        BOT_ID => {
                            HttpResponse::Ok().json(json!({"roles": ["777777777777777777"]}))
                        }
                        CREATOR_ID => {
                            HttpResponse::Ok().json(json!({"roles": ["666666666666666666"]}))
                        }
                        PLAIN_MEMBER_ID => HttpResponse::Ok().json(json!({"roles": []})),
                        _ => HttpResponse::NotFound().finish(),
                    }
                }),
            )
            .route(
                "/guilds/{guild_id}/channels",
                web::get().to(|| async {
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
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    tokio::spawn(server);
    (format!("http://{address}"), recorded, handle)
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
    let (discord_origin, recorded, handle) = start_mock_discord().await;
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
    assert_eq!(ids, [VOICE_OK, STAGE_OK, VOICE_DENY_USER, VOICE_DENY_BOT]);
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

    // 5. 一般メンバー (CREATE_EVENTS 無し): チャンネル維持のままタイトル編集は許可、別チャンネル切替は 403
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
    req.extensions_mut().insert(auth_user(PLAIN_MEMBER_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::OK);

    let req = test::TestRequest::put()
        .uri(&format!("/events/{GUILD}/{event_id}"))
        .set_json(json!({
            "name": "ゲーム会 (場所乗っ取り)",
            "location": "集合メモ",
            "color": "#5865F2",
            "is_all_day": false,
            "start_at": "2030-08-22T20:00:00",
            "end_at": "2030-08-22T22:00:00",
            "discord_scheduled_event": true,
            "discord_scheduled_event_channel_id": VOICE_OK
        }))
        .to_request();
    req.extensions_mut().insert(auth_user(PLAIN_MEMBER_ID));
    let res = test::call_service(&app, req).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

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
