//! 予定 1 件分の ICS (#348)。メンバー向け (`GET /events/{guild_id}/{event_id}/ics`) と
//! 共有リンク向け (`GET /share/{token}/ics`) の認可・公開範囲・日時を確かめる。
//! メンバー向けは、予定 1 件の取得 (`GET /events/{guild_id}/{event_id}`、#542) と認可が同じなので一緒に確かめる。

use actix_web::{App, HttpMessage as _, HttpResponse, HttpServer, http::StatusCode, test, web};
use chrono::NaiveDateTime;
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::{DiscordClient, Permissions},
    ical,
    models::{
        events::{self, EventInput},
        shares,
    },
    openapi::ApiDoc,
    recurring, recurring_events, routes,
    state::{AdminConfig, AppState},
};
use serde_json::json;
use sqlx::PgPool;
use utoipa::OpenApi as _;
use utoipa_actix_web::AppExt as _;

const GUILD: &str = "111111111111111111";
/// Bot が参加していないサーバー (Discord のモックが 404 を返す)
const OTHER_GUILD: &str = "222222222222222222";
const BOT_ID: &str = "900000000000000001";
const MEMBER_ID: &str = "333333333333333333";
const STAFF_ID: &str = "555555555555555555";
const OUTSIDER_ID: &str = "444444444444444444";
const STAFF_ROLE: &str = "666666666666666666";
const VOICE_PUBLIC: &str = "500000000000000001";
/// `@everyone` には見えず、スタッフのロールにだけ見えるチャンネル
const VOICE_PRIVATE: &str = "500000000000000002";
const SITE: &str = "https://discalendar.app";

fn dt(s: &str) -> NaiveDateTime {
    s.parse().unwrap()
}

/// Discord の代わり。GUILD に一般メンバー・スタッフ・Bot が参加している
async fn start_mock_discord() -> (String, actix_web::dev::ServerHandle) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(|| {
        App::new()
            .route(
                "/users/@me",
                web::get().to(|| async { HttpResponse::Ok().json(json!({"id": BOT_ID})) }),
            )
            .route(
                "/guilds/{guild_id}",
                web::get().to(|guild_id: web::Path<String>| async move {
                    if *guild_id != GUILD {
                        return HttpResponse::NotFound().finish();
                    }
                    let role = |id: &str, name: &str, position: u32| {
                        json!({
                            "id": id,
                            "permissions": Permissions::VIEW_CHANNEL.to_string(),
                            "name": name,
                            "color": 0,
                            "position": position,
                            "managed": false,
                            "mentionable": false
                        })
                    };
                    HttpResponse::Ok().json(json!({
                        "id": GUILD,
                        "name": "テストサーバー",
                        "icon": null,
                        "owner_id": "999999999999999999",
                        "roles": [role(GUILD, "@everyone", 0), role(STAFF_ROLE, "Staff", 1)]
                    }))
                }),
            )
            .route(
                "/guilds/{guild_id}/members/{user_id}",
                web::get().to(|path: web::Path<(String, String)>| async move {
                    match path.1.as_str() {
                        MEMBER_ID | BOT_ID => HttpResponse::Ok().json(json!({"roles": []})),
                        STAFF_ID => HttpResponse::Ok().json(json!({"roles": [STAFF_ROLE]})),
                        _ => HttpResponse::NotFound().finish(),
                    }
                }),
            )
            .route(
                "/guilds/{guild_id}/channels",
                web::get().to(|| async {
                    let view = Permissions::VIEW_CHANNEL.to_string();
                    HttpResponse::Ok().json(json!([
                        {
                            "id": VOICE_PUBLIC, "type": 2, "name": "雑談", "position": 0,
                            "permission_overwrites": []
                        },
                        {
                            "id": VOICE_PRIVATE, "type": 2, "name": "スタッフ専用", "position": 1,
                            "permission_overwrites": [
                                {"id": GUILD, "type": 0, "allow": "0", "deny": view},
                                {"id": STAFF_ROLE, "type": 0, "allow": view, "deny": "0"},
                                {"id": BOT_ID, "type": 1, "allow": view, "deny": "0"}
                            ]
                        }
                    ]))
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
        site_base_url: SITE.into(),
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

/// `uri` を `user` (None なら未ログイン) として GET する
macro_rules! get {
    ($app:expr, $uri:expr, $user:expr) => {{
        let req = test::TestRequest::get().uri($uri).to_request();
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

/// 200 の応答から、折り返しを戻した ICS の行を取り出す
macro_rules! ics_lines {
    ($res:expr) => {{
        let res = $res;
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get("content-type").unwrap(),
            "text/calendar; charset=utf-8"
        );
        assert_eq!(res.headers().get("cache-control").unwrap(), "no-store");
        let body = String::from_utf8(test::read_body(res).await.to_vec()).unwrap();
        assert!(body.ends_with("END:VCALENDAR\r\n"));
        body.replace("\r\n ", "")
            .split("\r\n")
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect::<Vec<String>>()
    }};
}

fn has(lines: &[String], line: &str) -> bool {
    lines.iter().any(|l| l == line)
}

struct NewEvent<'a> {
    guild: &'a str,
    name: &'a str,
    description: Option<&'a str>,
    location: Option<&'a str>,
    is_all_day: bool,
    start_at: &'a str,
    end_at: &'a str,
}

impl Default for NewEvent<'_> {
    fn default() -> Self {
        Self {
            guild: GUILD,
            name: "定例ミーティング",
            description: Some("議題の確認"),
            location: Some("会議室 A"),
            is_all_day: false,
            start_at: "2026-09-05T10:00:00",
            end_at: "2026-09-05T11:30:00",
        }
    }
}

/// 予定を直接入れて ID を返す。作成者と通知を入れておき、公開用のファイルに出ないことを確かめられるようにする
async fn insert(pool: &PgPool, event: NewEvent<'_>) -> i32 {
    sqlx::query_scalar(
        "INSERT INTO events (guild_id, name, description, location, notifications, is_all_day, start_at, end_at, created_by)
         VALUES ($1, $2, $3, $4, '[{\"num\": 30, \"unit\": \"minutes\"}]'::jsonb, $5, $6, $7, $8) RETURNING id",
    )
    .bind(event.guild)
    .bind(event.name)
    .bind(event.description)
    .bind(event.location)
    .bind(event.is_all_day)
    .bind(dt(event.start_at))
    .bind(dt(event.end_at))
    .bind(STAFF_ID)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 予定を Discord のボイスチャンネルで開催するイベントに対応付ける
async fn link_channel(pool: &PgPool, event_id: i32, channel_id: &str) {
    sqlx::query(
        "INSERT INTO event_discord_links (event_id, guild_id, scheduled_event_id, created_at, entity_type, channel_id)
         VALUES ($1, $2, $3, $4, 'voice', $5)",
    )
    .bind(event_id)
    .bind(GUILD)
    .bind(format!("9990000{event_id}"))
    .bind(dt("2026-09-01T00:00:00"))
    .bind(channel_id)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_guild(pool: &PgPool, guild_id: &str) {
    sqlx::query("INSERT INTO guilds (guild_id, name, locale) VALUES ($1, 'テストサーバー', 'ja')")
        .bind(guild_id)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrations = "./migrations")]
async fn member_event_and_ics_require_membership_and_an_existing_event(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    let id = insert(&pool, NewEvent::default()).await;
    let other = insert(
        &pool,
        NewEvent {
            guild: OTHER_GUILD,
            name: "他サーバーの予定",
            ..NewEvent::default()
        },
    )
    .await;
    let trashed = insert(
        &pool,
        NewEvent {
            name: "削除した予定",
            ..NewEvent::default()
        },
    )
    .await;
    let mut conn = pool.acquire().await.unwrap();
    assert!(
        events::soft_delete(
            &mut conn,
            GUILD,
            trashed,
            STAFF_ID,
            dt("2026-09-01T00:00:00")
        )
        .await
        .unwrap()
    );

    for (path, user, status) in [
        // 未ログイン・非メンバー・Bot がいないサーバー
        (format!("{GUILD}/{id}"), None, StatusCode::UNAUTHORIZED),
        (
            format!("{GUILD}/{id}"),
            Some(OUTSIDER_ID),
            StatusCode::FORBIDDEN,
        ),
        (
            format!("{OTHER_GUILD}/{other}"),
            Some(MEMBER_ID),
            StatusCode::FORBIDDEN,
        ),
        // 自分のサーバーのパスで他サーバーの予定 ID を指定しても読めない
        (
            format!("{GUILD}/{other}"),
            Some(MEMBER_ID),
            StatusCode::NOT_FOUND,
        ),
        // ゴミ箱 (#159) の予定・存在しない ID
        (
            format!("{GUILD}/{trashed}"),
            Some(MEMBER_ID),
            StatusCode::NOT_FOUND,
        ),
        (
            format!("{GUILD}/2147483647"),
            Some(MEMBER_ID),
            StatusCode::NOT_FOUND,
        ),
    ] {
        for suffix in ["", "/ics"] {
            let uri = format!("/events/{path}{suffix}");
            let res = get!(app, &uri, user);
            assert_eq!(res.status(), status, "{uri} {user:?}");
            // 失敗した応答に予定の中身は入らない
            let body = String::from_utf8(test::read_body(res).await.to_vec()).unwrap();
            for content in [
                "VEVENT",
                "定例ミーティング",
                "他サーバーの予定",
                "削除した予定",
            ] {
                assert!(!body.contains(content), "{uri}: {body}");
            }
        }
    }

    // 編集を制限したサーバー (restricted) でも、閲覧できるメンバーは編集権限なしで取得できる
    sqlx::query("INSERT INTO guild_config (guild_id, restricted) VALUES ($1, TRUE)")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();
    let res = get!(app, &format!("/events/{GUILD}/{id}"), Some(MEMBER_ID));
    assert_eq!(res.status(), StatusCode::OK);
    let event: serde_json::Value = test::read_body_json(res).await;
    assert_eq!(event["id"], id);
    assert_eq!(event["guild_id"], GUILD);
    assert_eq!(event["name"], "定例ミーティング");
    assert_eq!(event["start_at"], "2026-09-05T10:00:00");

    let res = get!(app, &format!("/events/{GUILD}/{id}/ics"), Some(MEMBER_ID));
    assert_eq!(
        res.headers().get("content-disposition").unwrap(),
        "attachment; filename=\"event.ics\"; \
         filename*=UTF-8''%E5%AE%9A%E4%BE%8B%E3%83%9F%E3%83%BC%E3%83%86%E3%82%A3%E3%83%B3%E3%82%B0.ics"
    );
    let lines = ics_lines!(res);
    let link = format!("{SITE}/dashboard/{GUILD}?date=2026-09-05&event={id}");
    assert_eq!(lines.iter().filter(|l| *l == "BEGIN:VEVENT").count(), 1);
    // フィードと同じ UID (予定 ID から決まる)
    assert!(has(&lines, &format!("UID:{}", ical::event_uid(id))));
    assert!(has(&lines, "SUMMARY:定例ミーティング"));
    assert!(has(&lines, "LOCATION:会議室 A"));
    assert!(has(&lines, "DTSTART;TZID=Asia/Tokyo:20260905T100000"));
    assert!(has(&lines, "DTEND;TZID=Asia/Tokyo:20260905T113000"));
    // 説明の末尾と URL に、カレンダー画面でこの予定を開くリンクが入る
    assert!(has(
        &lines,
        &format!("DESCRIPTION:議題の確認\\n\\nDisCalendar: {link}")
    ));
    assert!(has(&lines, &format!("URL:{link}")));
    // 通知 (VALARM)・作成者は載せない
    assert!(!lines.iter().any(|l| l.contains("VALARM")));
    assert!(!lines.iter().any(|l| l.contains(STAFF_ID)));
    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn member_ics_shows_only_channels_the_viewer_can_see(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    let public = insert(
        &pool,
        NewEvent {
            name: "公開チャンネルの予定",
            location: None,
            ..NewEvent::default()
        },
    )
    .await;
    link_channel(&pool, public, VOICE_PUBLIC).await;
    let private = insert(
        &pool,
        NewEvent {
            name: "スタッフ会議",
            location: None,
            ..NewEvent::default()
        },
    )
    .await;
    link_channel(&pool, private, VOICE_PRIVATE).await;
    // 場所を入力した予定は、チャンネルではなくその場所を出す
    let with_location = insert(
        &pool,
        NewEvent {
            name: "場所のある予定",
            location: Some("https://meet.example.com/room"),
            ..NewEvent::default()
        },
    )
    .await;
    link_channel(&pool, with_location, VOICE_PRIVATE).await;

    let location =
        |channel: &str| format!("LOCATION:https://discord.com/channels/{GUILD}/{channel}");
    for (user, event, expected) in [
        (MEMBER_ID, public, Some(location(VOICE_PUBLIC))),
        (STAFF_ID, public, Some(location(VOICE_PUBLIC))),
        // 一般メンバーには見えないチャンネルは ID ごと出さない
        (MEMBER_ID, private, None),
        (STAFF_ID, private, Some(location(VOICE_PRIVATE))),
        (
            MEMBER_ID,
            with_location,
            Some("LOCATION:https://meet.example.com/room".to_owned()),
        ),
    ] {
        let lines = ics_lines!(get!(
            app,
            &format!("/events/{GUILD}/{event}/ics"),
            Some(user)
        ));
        let actual: Vec<&String> = lines
            .iter()
            .filter(|l| l.starts_with("LOCATION:"))
            .collect();
        assert_eq!(
            actual,
            expected.iter().collect::<Vec<_>>(),
            "{user} {event}"
        );
        if expected.is_none() {
            assert!(
                !lines.iter().any(|l| l.contains(VOICE_PRIVATE)),
                "{lines:?}"
            );
        }
    }
    // 場所が URL の予定はそれが URL になり、DisCalendar のリンクは説明に残る
    let lines = ics_lines!(get!(
        app,
        &format!("/events/{GUILD}/{with_location}/ics"),
        Some(MEMBER_ID)
    ));
    assert!(has(&lines, "URL:https://meet.example.com/room"));
    assert!(lines.iter().any(|l| {
        l.starts_with("DESCRIPTION:")
            && l.ends_with(&format!(
                "{SITE}/dashboard/{GUILD}?date=2026-09-05&event={with_location}"
            ))
    }));
    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn member_ics_dates_for_all_day_overnight_and_recurring_events(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    // VEVENT の中の開始・終了だけを取り出す (VTIMEZONE にも DTSTART がある)
    let dates = |lines: &[String]| -> Vec<String> {
        lines
            .iter()
            .skip_while(|l| *l != "BEGIN:VEVENT")
            .filter(|l| l.starts_with("DTSTART") || l.starts_with("DTEND"))
            .cloned()
            .collect()
    };

    for (event, expected) in [
        // 1 日だけの終日予定: DTEND は翌日 (排他的)
        (
            NewEvent {
                is_all_day: true,
                start_at: "2026-09-05T00:00:00",
                end_at: "2026-09-05T00:00:00",
                ..NewEvent::default()
            },
            ["DTSTART;VALUE=DATE:20260905", "DTEND;VALUE=DATE:20260906"],
        ),
        // 月をまたぐ 3 日間の終日予定 (DB の end_at は終了日の 0:00)
        (
            NewEvent {
                is_all_day: true,
                start_at: "2026-09-29T00:00:00",
                end_at: "2026-10-01T00:00:00",
                ..NewEvent::default()
            },
            ["DTSTART;VALUE=DATE:20260929", "DTEND;VALUE=DATE:20261002"],
        ),
        // 日をまたぐ時刻指定の予定
        (
            NewEvent {
                start_at: "2026-09-05T22:00:00",
                end_at: "2026-09-06T02:30:00",
                ..NewEvent::default()
            },
            [
                "DTSTART;TZID=Asia/Tokyo:20260905T220000",
                "DTEND;TZID=Asia/Tokyo:20260906T023000",
            ],
        ),
    ] {
        let id = insert(&pool, event).await;
        let lines = ics_lines!(get!(
            app,
            &format!("/events/{GUILD}/{id}/ics"),
            Some(MEMBER_ID)
        ));
        assert_eq!(dates(&lines), expected, "{lines:?}");
    }

    // 繰り返し予定 (毎週月曜、8 回) は開催回ごとに予定の行がある。3 回目を指定するとその回の日時だけになる
    let input: EventInput = serde_json::from_value(json!({
        "name": "毎週の定例",
        "color": "#2196F3",
        "start_at": "2026-09-21T19:30:00",
        "end_at": "2026-09-21T21:00:00",
        "notifications": [],
        "recurrence_rule": {"frequency": "weekly", "weekdays": [0], "end": {"type": "count", "count": 8}}
    }))
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    let first = events::create(&mut *tx, GUILD, &input, input.start_at, STAFF_ID)
        .await
        .unwrap();
    recurring::attach_created(&mut tx, GUILD, first.id, &input, STAFF_ID)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    recurring_events::ensure_range(
        &pool,
        GUILD,
        dt("2026-09-01T00:00:00"),
        dt("2026-12-01T00:00:00"),
    )
    .await
    .unwrap();
    let occurrences: Vec<i32> = sqlx::query_scalar(
        "SELECT id FROM events WHERE guild_id = $1 AND series_id IS NOT NULL ORDER BY start_at",
    )
    .bind(GUILD)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(occurrences.len(), 8);
    let third = occurrences[2];
    let lines = ics_lines!(get!(
        app,
        &format!("/events/{GUILD}/{third}/ics"),
        Some(MEMBER_ID)
    ));
    assert_eq!(
        dates(&lines),
        [
            "DTSTART;TZID=Asia/Tokyo:20261005T193000",
            "DTEND;TZID=Asia/Tokyo:20261005T210000",
        ]
    );
    assert_eq!(lines.iter().filter(|l| *l == "BEGIN:VEVENT").count(), 1);
    // 繰り返しの規則は出さず (取り込み先でシリーズにならない)、UID とリンクはその回のものになる
    assert!(
        !lines
            .iter()
            .any(|l| l.starts_with("RRULE") || l.starts_with("RECURRENCE-ID"))
    );
    assert!(has(&lines, &format!("UID:{}", ical::event_uid(third))));
    assert!(has(
        &lines,
        &format!("URL:{SITE}/dashboard/{GUILD}?date=2026-10-05&event={third}")
    ));
    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn shared_ics_follows_the_share_link_and_exposes_only_public_fields(pool: PgPool) {
    let (origin, handle) = start_mock_discord().await;
    let app = app!(build_state(pool.clone(), &origin));
    insert_guild(&pool, GUILD).await;
    let id = insert(
        &pool,
        NewEvent {
            name: "公開イベント",
            description: Some("どなたでもどうぞ"),
            location: None,
            ..NewEvent::default()
        },
    )
    .await;
    // 公開チャンネルで開催する予定でも、共有ページが出していないチャンネルは載せない
    link_channel(&pool, id, VOICE_PUBLIC).await;

    // 共有リンクが無い予定・形の合わないトークンは 404 (予定 ID では取得できない)
    for token in [
        "0".repeat(64),
        "Z".repeat(64),
        "abc".to_owned(),
        id.to_string(),
    ] {
        let res = get!(app, &format!("/share/{token}/ics"), None);
        assert_eq!(res.status(), StatusCode::NOT_FOUND, "{token}");
    }

    let token = shares::issue(&pool, GUILD, id)
        .await
        .unwrap()
        .unwrap()
        .token;
    // 未ログインで取得できる
    let res = get!(app, &format!("/share/{token}/ics"), None);
    assert_eq!(
        res.headers().get("content-disposition").unwrap(),
        "attachment; filename=\"event.ics\"; \
         filename*=UTF-8''%E5%85%AC%E9%96%8B%E3%82%A4%E3%83%99%E3%83%B3%E3%83%88.ics"
    );
    let lines = ics_lines!(res);
    let link = format!("{SITE}/share/{token}");
    assert!(has(&lines, "SUMMARY:公開イベント"));
    assert!(has(&lines, "DTSTART;TZID=Asia/Tokyo:20260905T100000"));
    assert!(has(&lines, "DTEND;TZID=Asia/Tokyo:20260905T113000"));
    // リンクはメンバー向けのカレンダー画面ではなく共有ページ
    assert!(has(
        &lines,
        &format!("DESCRIPTION:どなたでもどうぞ\\n\\nDisCalendar: {link}")
    ));
    assert!(has(&lines, &format!("URL:{link}")));
    // UID は共有リンクから決まり、予定 ID を含まない
    assert!(has(&lines, &format!("UID:{}", ical::share_uid(&token))));
    let body = lines.join("\n");
    // 失敗時のメッセージには値そのものではなく、何が出てしまったかの名前を出す
    for (what, hidden) in [
        ("予定 ID から決まる UID", ical::event_uid(id)),
        ("予定 ID を含むリンク", format!("event={id}")),
        ("カレンダー画面へのリンク", "/dashboard/".to_owned()),
        ("サーバー ID", GUILD.to_owned()),
        ("Discord のチャンネル ID", VOICE_PUBLIC.to_owned()),
        ("作成者の ID", STAFF_ID.to_owned()),
        ("場所", "LOCATION".to_owned()),
        ("通知", "VALARM".to_owned()),
        ("サーバー名", "テストサーバー".to_owned()),
    ] {
        assert!(
            !body.contains(&hidden),
            "共有用の ICS に {what} が含まれている"
        );
    }

    // 編集は次の取得に反映される (発行時点の写しではない)
    sqlx::query(
        "UPDATE events SET name = '変更後の公開イベント', location = '中央公園' WHERE id = $1",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let lines = ics_lines!(get!(app, &format!("/share/{token}/ics"), None));
    assert!(has(&lines, "SUMMARY:変更後の公開イベント"));
    assert!(has(&lines, "LOCATION:中央公園"));

    // 失効すると取得できず、再発行したリンクは別の UID になる
    shares::revoke(&pool, GUILD, id).await.unwrap();
    let res = get!(app, &format!("/share/{token}/ics"), None);
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    let reissued = shares::issue(&pool, GUILD, id)
        .await
        .unwrap()
        .unwrap()
        .token;
    assert_ne!(reissued, token);
    let lines = ics_lines!(get!(app, &format!("/share/{reissued}/ics"), None));
    assert!(has(&lines, &format!("UID:{}", ical::share_uid(&reissued))));
    assert_ne!(ical::share_uid(&reissued), ical::share_uid(&token));

    // ゴミ箱 (#159) に入れた予定は取得できない
    let mut conn = pool.acquire().await.unwrap();
    assert!(
        events::soft_delete(&mut conn, GUILD, id, STAFF_ID, dt("2026-09-01T00:00:00"))
            .await
            .unwrap()
    );
    let res = get!(app, &format!("/share/{reissued}/ics"), None);
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // Bot が退出したサーバー (guilds の行が無い) の予定も取得できない
    let left = insert(&pool, NewEvent::default()).await;
    let left_token = shares::issue(&pool, GUILD, left)
        .await
        .unwrap()
        .unwrap()
        .token;
    let res = get!(app, &format!("/share/{left_token}/ics"), None);
    assert_eq!(res.status(), StatusCode::OK);
    sqlx::query("DELETE FROM guilds WHERE guild_id = $1")
        .bind(GUILD)
        .execute(&pool)
        .await
        .unwrap();
    let res = get!(app, &format!("/share/{left_token}/ics"), None);
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    handle.stop(false).await;
}
