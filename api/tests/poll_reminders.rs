//! 日程調整で回答してほしい人の指定と、未回答の人への呼びかけ (#545) を、モックの Discord と HTTP で検証する。

use std::sync::{Arc, Mutex};

use actix_web::{App, HttpMessage, HttpResponse, HttpServer, http::StatusCode, test, web};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::DiscordClient,
    models::polls::{self, OptionInput, PollInput},
    openapi::ApiDoc,
    routes,
    state::{AdminConfig, AppState},
};
use serde_json::{Value, json};
use sqlx::PgPool;
use utoipa::OpenApi as _;
use utoipa_actix_web::AppExt;

const GUILD: &str = "111111111111111111";
const CHANNEL: &str = "777777777777777777";
/// 操作する人。権限は持たない
const USER: &str = "333333333333333333";
const MEMBER: &str = "444444444444444444";
/// サーバーを抜けた人 (メンバー取得が 404)
const DEPARTED: &str = "555555555555555555";
const OTHER_DEPARTED: &str = "666666666666666666";
const BOT: &str = "900000000000000001";

/// 投稿への応答と、受け取ったリクエスト
#[derive(Default)]
struct Discord {
    post_status: Mutex<u16>,
    posts: Mutex<Vec<(String, Value)>>,
    searches: Mutex<Vec<Vec<(String, String)>>>,
}

fn member_json(id: &str) -> Value {
    json!({
        "roles": [],
        "nick": format!("表示名{id}"),
        "user": { "id": id, "username": format!("user{id}"), "bot": id == BOT }
    })
}

async fn start_mock_discord(discord: Arc<Discord>) -> (String, actix_web::dev::ServerHandle) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::from(discord.clone()))
            .route(
                "/users/@me",
                web::get().to(|| async { HttpResponse::Ok().json(json!({"id": BOT})) }),
            )
            .route(
                "/guilds/{guild_id}",
                web::get().to(|guild_id: web::Path<String>| async move {
                    let id = guild_id.into_inner();
                    HttpResponse::Ok().json(json!({
                        "id": id, "name": "テストサーバー", "icon": null,
                        "owner_id": "999999999999999999",
                        "roles": [{
                            "id": id, "permissions": "0", "name": "@everyone", "color": 0,
                            "position": 0, "managed": false, "mentionable": false
                        }]
                    }))
                }),
            )
            .route(
                "/guilds/{guild_id}/members/search",
                web::get().to(
                    |query: web::Query<Vec<(String, String)>>, discord: web::Data<Discord>| async move {
                        discord.searches.lock().unwrap().push(query.into_inner());
                        HttpResponse::Ok().json([member_json(BOT), member_json(MEMBER)])
                    },
                ),
            )
            .route(
                "/guilds/{guild_id}/members/{user_id}",
                web::get().to(|path: web::Path<(String, String)>| async move {
                    match path.1.as_str() {
                        id @ (USER | MEMBER | BOT) => HttpResponse::Ok().json(member_json(id)),
                        _ => HttpResponse::NotFound().finish(),
                    }
                }),
            )
            .route(
                "/channels/{channel_id}/messages",
                web::post().to(
                    |path: web::Path<String>, body: web::Json<Value>, discord: web::Data<Discord>| async move {
                        discord
                            .posts
                            .lock()
                            .unwrap()
                            .push((path.into_inner(), body.into_inner()));
                        let status = StatusCode::from_u16(*discord.post_status.lock().unwrap());
                        // 429 は待ってやり直さず、すぐに諦める長さにする
                        HttpResponse::build(status.unwrap())
                            .insert_header(("Retry-After", "30"))
                            .json(json!({"id": "1"}))
                    },
                ),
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

/// モックの Discord と、それを使うアプリを立てる。`$call!(リクエスト)` は [`USER`] として送る
macro_rules! setup {
    ($pool:expr, $discord:ident, $call:ident, $handle:ident) => {
        sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テスト', 'ja')")
            .bind(GUILD)
            .execute(&$pool)
            .await
            .unwrap();
        let $discord = Arc::new(Discord {
            post_status: Mutex::new(200),
            ..Discord::default()
        });
        let (origin, $handle) = start_mock_discord($discord.clone()).await;
        let app = test::init_service(
            App::new()
                .into_utoipa_app()
                .openapi(ApiDoc::openapi())
                .app_data(build_state($pool.clone(), &origin))
                .app_data(web::Data::new(
                    discalendar_api::attachments::AttachmentStorage::default(),
                ))
                .configure(routes::configure)
                .into_app(),
        )
        .await;
        macro_rules! $call {
            ($req:expr) => {{
                let req = $req.to_request();
                req.extensions_mut().insert(AuthUser {
                    id: "user".into(),
                    name: "user".into(),
                    discord_user_id: USER.into(),
                });
                let res = test::call_service(&app, req).await;
                let status = res.status();
                let body: Value = test::read_body_json(res).await;
                (status, body)
            }};
        }
    };
}

async fn create_poll(pool: &PgPool, guild: &str, title: &str, invitees: &[&str]) -> i32 {
    let input = PollInput {
        title: title.into(),
        description: None,
        deadline: None,
        invitee_ids: Some(invitees.iter().map(|id| id.to_string()).collect()),
        expected_version: None,
        options: vec![OptionInput {
            id: None,
            start_at: "2099-10-01T20:00:00".parse().unwrap(),
            end_at: "2099-10-01T21:00:00".parse().unwrap(),
            is_all_day: false,
        }],
    };
    polls::save(pool, guild, USER, None, &input)
        .await
        .unwrap()
        .poll
        .id
}

/// 管理権限も編集ロールも無い人には編集させない設定にする
async fn restrict(pool: &PgPool) {
    sqlx::query("INSERT INTO guild_config (guild_id, restricted) VALUES ($1, TRUE)")
        .bind(GUILD)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn remind_mentions_only_invitees_and_reports_why_it_failed(pool: PgPool) {
    setup!(pool, discord, call, handle);
    let title = "@everyone <@1>";
    let poll = create_poll(&pool, GUILD, title, &[MEMBER, DEPARTED]).await;
    macro_rules! remind {
        () => {{
            let uri = format!("/polls/{GUILD}/{poll}/remind");
            let (status, body) = call!(test::TestRequest::post().uri(&uri));
            assert_eq!(status, StatusCode::OK, "{body}");
            (
                body["status"].as_str().unwrap().to_owned(),
                body["count"].clone(),
            )
        }};
    }
    let posts = || discord.posts.lock().unwrap().len();

    assert_eq!(remind!(), ("not_configured".into(), json!(0)));
    assert_eq!(posts(), 0);
    sqlx::query("INSERT INTO event_settings (guild_id, channel_id) VALUES ($1, $2)")
        .bind(GUILD)
        .bind(CHANNEL)
        .execute(&pool)
        .await
        .unwrap();

    // 投稿されていないことが確かな失敗なら、続けて押しても too_soon にならない
    for (index, (http, expected)) in [
        (403, "forbidden"),
        (404, "channel_not_found"),
        (400, "failed"),
        (429, "failed"),
        // 投稿されたかもしれないので、次は間隔を空ける
        (500, "unknown"),
    ]
    .into_iter()
    .enumerate()
    {
        *discord.post_status.lock().unwrap() = http;
        assert_eq!(remind!(), (expected.into(), json!(0)), "{http}");
        assert_eq!(posts(), index + 1);
    }
    *discord.post_status.lock().unwrap() = 200;
    assert_eq!(remind!(), ("too_soon".into(), json!(0)));
    assert_eq!(posts(), 5);

    // 成功。題名のメンションは本文に入れず、通知する相手も対象者に限る
    sqlx::query("UPDATE schedule_poll_reminders SET reminded_at = now() - interval '60 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(remind!(), ("sent".into(), json!(2)));
    let (channel, body) = discord.posts.lock().unwrap().last().unwrap().clone();
    assert_eq!(channel, CHANNEL);
    assert_eq!(
        body["content"],
        format!(
            "<@{MEMBER}> <@{DEPARTED}>\nまだ回答していない候補があります。回答をお願いします。"
        )
    );
    assert_eq!(
        body["allowed_mentions"],
        json!({"parse": [], "users": [MEMBER, DEPARTED]})
    );
    assert!(
        body["embeds"][0]["title"]
            .as_str()
            .unwrap()
            .ends_with(title),
        "{body}"
    );
    assert_eq!(body["enforce_nonce"], true);
    // Discord の nonce は 25 文字まで。ID が最大の桁数 (i32) になっても収まる
    let nonce = body["nonce"].as_str().unwrap();
    assert!(
        nonce.len() - poll.to_string().len() + i32::MAX.to_string().len() <= 25,
        "{nonce}"
    );
    assert_eq!(remind!(), ("too_soon".into(), json!(0)));

    // 締切後と、編集権限の無い人からの呼びかけは投稿しない
    sqlx::query("DELETE FROM schedule_poll_reminders")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE schedule_polls SET status = 'closed'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(remind!(), ("closed".into(), json!(0)));
    sqlx::query("UPDATE schedule_polls SET status = 'open'")
        .execute(&pool)
        .await
        .unwrap();
    let before = posts();
    let elsewhere = create_poll(&pool, "222222222222222222", "別", &[MEMBER]).await;
    let (status, _) =
        call!(test::TestRequest::post().uri(&format!("/polls/{GUILD}/{elsewhere}/remind")));
    assert_eq!(status, StatusCode::NOT_FOUND);
    restrict(&pool).await;
    let (status, _) =
        call!(test::TestRequest::post().uri(&format!("/polls/{GUILD}/{poll}/remind")));
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(posts(), before);
    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn new_invitees_must_be_members_but_departed_ones_can_stay(pool: PgPool) {
    setup!(pool, discord, call, handle);
    let poll = create_poll(&pool, GUILD, "調整", &[DEPARTED]).await;
    let input = |invitees: Value| {
        json!({
            "title": "変更後", "description": null, "deadline": null,
            "options": [{
                "start_at": "2099-10-01T20:00:00", "end_at": "2099-10-01T21:00:00",
                "is_all_day": false
            }],
            "invitee_ids": invitees, "expected_version": 1
        })
    };
    let (status, body) = call!(
        test::TestRequest::post()
            .uri(&format!("/polls/{GUILD}"))
            .set_json(input(json!([MEMBER, DEPARTED])))
    );
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let update = |invitees| {
        test::TestRequest::put()
            .uri(&format!("/polls/{GUILD}/{poll}"))
            .set_json(input(invitees))
    };
    // Bot は回答できないので、ID を直接渡しても指定できない
    let (status, _) = call!(update(json!([DEPARTED, BOT])));
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = call!(update(json!([DEPARTED, OTHER_DEPARTED])));
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    let saved: Vec<(i32, String)> =
        sqlx::query_as("SELECT poll_id, user_id FROM schedule_poll_invitees")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(saved, [(poll, DEPARTED.to_owned())], "拒否したら保存しない");
    assert_eq!(polls::list(&pool, GUILD).await.unwrap().len(), 1);

    // 指定した後に抜けた人がいても編集でき、参加中の人も足せる
    let (status, body) = call!(update(json!([DEPARTED, MEMBER])));
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["title"], "変更後");
    assert_eq!(
        body["invitees"],
        json!([
            {"user_id": MEMBER, "answered": 0},
            {"user_id": DEPARTED, "answered": 0}
        ])
    );
    assert_eq!(body["next_reminder_at"], Value::Null);

    // 指定した人の名前は解決できる。別のサーバーで指定した人の ID は受け付けない
    create_poll(&pool, "222222222222222222", "別", &[OTHER_DEPARTED]).await;
    let (status, body) = call!(
        test::TestRequest::get().uri(&format!("/guilds/{GUILD}/members?ids={MEMBER},{DEPARTED}"))
    );
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body[0]["display_name"], format!("表示名{MEMBER}"));
    assert_eq!(body[1]["display_name"], Value::Null);
    let (status, body) = call!(
        test::TestRequest::get().uri(&format!("/guilds/{GUILD}/members?ids={OTHER_DEPARTED}"))
    );
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert!(discord.posts.lock().unwrap().is_empty());
    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn member_search_needs_edit_permission_and_skips_bots(pool: PgPool) {
    setup!(pool, discord, call, handle);
    macro_rules! search {
        ($q:expr) => {
            call!(
                test::TestRequest::post()
                    .uri(&format!("/guilds/{GUILD}/member-search"))
                    .set_json(json!({ "q": $q }))
            )
        };
    }
    let member = json!([{
        "user_id": MEMBER,
        "display_name": format!("表示名{MEMBER}"),
        "username": format!("user{MEMBER}"),
        "avatar_url": null
    }]);
    // 記号の入った検索語で、Discord へのリクエストの引数を足したり変えたりできない。短い数字は名前として探す
    for q in ["a&limit=1000", "12345"] {
        assert_eq!(search!(q), (StatusCode::OK, member.clone()));
        let last = discord.searches.lock().unwrap().pop().unwrap();
        assert_eq!(
            last,
            [
                ("query".to_owned(), q.to_owned()),
                ("limit".to_owned(), "10".to_owned())
            ]
        );
    }
    // ユーザー ID なら、その人だけを返す (Bot・参加していない人は出さない)
    for (q, expected) in [(MEMBER, member), (BOT, json!([])), (DEPARTED, json!([]))] {
        assert_eq!(search!(q), (StatusCode::OK, expected), "{q}");
    }
    for q in [" ", &"a".repeat(33)] {
        assert_eq!(search!(q).0, StatusCode::BAD_REQUEST, "{q}");
    }
    restrict(&pool).await;
    assert_eq!(search!("a").0, StatusCode::FORBIDDEN);
    assert!(discord.searches.lock().unwrap().is_empty());
    handle.stop(false).await;
}
