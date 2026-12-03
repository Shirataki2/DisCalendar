//! 本番と同じ `App` 構成 (`discalendar_api::build_app`) で、401 / 403 / 400 / 404 / 406 などの
//! 4xx を含むすべてのリクエストに対してリクエスト完了ログ (`request completed`) が 1 行出ることを
//! 検証する統合テスト (#134)。

use std::sync::{Arc, Mutex};

use actix_web::{
    cookie::Cookie,
    http::{StatusCode, header},
    test, web,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use discalendar_api::{
    attachments::AttachmentStorage,
    auth::AuthConfig,
    build_app,
    discord::DiscordClient,
    state::{AdminConfig, AppState},
};
use hmac::{Hmac, KeyInit as _, Mac as _};
use serde_json::Value;
use sha2::Sha256;
use sqlx::PgPool;
use tracing_subscriber::{EnvFilter, layer::SubscriberExt as _};

const AUTH_SECRET: &str = "test-secret";
const SESSION_COOKIE: &str = "better-auth.session_token";
const ADMIN_DISCORD_ID: &str = "100000000000000001";
const MEMBER_DISCORD_ID: &str = "100000000000000002";
const GUILD_ID: &str = "111111111111111111";

/// テスト中の JSON ログを溜める書き込み先 (`LOG_FORMAT=json` と同じ形)。
#[derive(Clone, Default)]
struct LogBuf(Arc<Mutex<Vec<u8>>>);

impl LogBuf {
    fn all_lines(&self) -> Vec<Value> {
        let raw = String::from_utf8(self.0.lock().unwrap().clone()).unwrap();
        raw.lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect()
    }

    fn completed(&self) -> Vec<Value> {
        self.all_lines()
            .into_iter()
            .filter(|line| {
                line["target"] == "discalendar_api::logging"
                    && line["fields"]["message"] == "request completed"
            })
            .collect()
    }

    fn by_target(&self, target: &str) -> Vec<Value> {
        self.all_lines()
            .into_iter()
            .filter(|line| line["target"] == target)
            .collect()
    }
}

impl std::io::Write for LogBuf {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogBuf {
    type Writer = Self;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

fn subscriber(buf: &LogBuf, filter: &str) -> impl tracing::Subscriber + Send + Sync + 'static {
    tracing_subscriber::registry()
        .with(EnvFilter::new(filter))
        .with(
            tracing_subscriber::fmt::layer()
                .json()
                .with_writer(buf.clone()),
        )
}

fn sign_cookie(token: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(AUTH_SECRET.as_bytes()).unwrap();
    mac.update(token.as_bytes());
    let sig = STANDARD.encode(mac.finalize().into_bytes());
    format!("{token}.{sig}")
}

fn session_cookie(token: &str) -> Cookie<'static> {
    Cookie::new(SESSION_COOKIE, sign_cookie(token))
}

async fn seed_auth_tables(pool: &PgPool) {
    sqlx::raw_sql(
        r#"
        CREATE TABLE "user" (
            id TEXT PRIMARY KEY, name TEXT NOT NULL, email TEXT NOT NULL,
            "emailVerified" BOOLEAN NOT NULL DEFAULT false, image TEXT,
            "createdAt" TIMESTAMPTZ NOT NULL DEFAULT now(), "updatedAt" TIMESTAMPTZ NOT NULL DEFAULT now()
        );
        CREATE TABLE "session" (
            id TEXT PRIMARY KEY, "expiresAt" TIMESTAMPTZ NOT NULL, token TEXT NOT NULL,
            "createdAt" TIMESTAMPTZ NOT NULL DEFAULT now(), "updatedAt" TIMESTAMPTZ NOT NULL DEFAULT now(),
            "ipAddress" TEXT, "userAgent" TEXT, "userId" TEXT NOT NULL
        );
        CREATE TABLE "account" (
            id TEXT PRIMARY KEY, issuer TEXT NOT NULL DEFAULT 'discord', "accountId" TEXT NOT NULL,
            "providerId" TEXT NOT NULL, "userId" TEXT NOT NULL,
            "accessToken" TEXT, "refreshToken" TEXT,
            "createdAt" TIMESTAMPTZ NOT NULL DEFAULT now(), "updatedAt" TIMESTAMPTZ NOT NULL DEFAULT now()
        );
        INSERT INTO "user" (id, name, email) VALUES
            ('u-admin', 'Admin', 'admin@example.com'),
            ('u-member', 'Member', 'member@example.com');
        INSERT INTO "account" (id, "accountId", "providerId", "userId") VALUES
            ('a-admin', '100000000000000001', 'discord', 'u-admin'),
            ('a-member', '100000000000000002', 'discord', 'u-member');
        INSERT INTO "session" (id, "expiresAt", token, "userId") VALUES
            ('s-admin', now() + interval '1 day', 'token-admin', 'u-admin'),
            ('s-member', now() + interval '1 day', 'token-member', 'u-member'),
            ('s-expired', now() - interval '1 day', 'token-expired', 'u-member');
        "#,
    )
    .execute(pool)
    .await
    .unwrap();
}

fn build_state(pool: PgPool) -> web::Data<AppState> {
    web::Data::new(AppState {
        pool: pool.clone(),
        sql_console_pool: pool,
        sql_known_words: Default::default(),
        discord: DiscordClient::new("test-bot-token", "http://127.0.0.1:1").unwrap(),
        site_base_url: "https://discalendar.app".into(),
        event_update_locks: Default::default(),
        auth: AuthConfig {
            secret: AUTH_SECRET.into(),
            cookie_names: vec![SESSION_COOKIE.into()],
        },
        admin: AdminConfig {
            discord_user_ids: [ADMIN_DISCORD_ID.to_owned()].into_iter().collect(),
        },
        activity_days: moka::future::Cache::new(10),
        external_feeds: moka::future::Cache::new(10),
        external_fetch_slots: tokio::sync::Semaphore::new(4),
        api_token_rate_limits: moka::future::Cache::new(100),
        started_at: chrono::Utc::now(),
    })
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_401_403_and_200_emit_one_completed_line_and_match_admin_warn_count(pool: PgPool) {
    seed_auth_tables(&pool).await;
    let buf = LogBuf::default();
    let _guard = tracing::subscriber::set_default(subscriber(&buf, "info"));

    let app = test::init_service(build_app(
        build_state(pool),
        web::Data::new(None),
        web::Data::new(AttachmentStorage::default()),
    ))
    .await;

    // 1. 未認証 (cookie なし / 署名不正 / セッション切れ) → 401 × 3
    let res =
        test::call_service(&app, test::TestRequest::get().uri("/admin/me").to_request()).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/me")
            .cookie(Cookie::new(SESSION_COOKIE, "invalid.signature"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/me")
            .cookie(session_cookie("token-expired"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. 非管理者アクセス → 403 × 3 (AdminUser::from_request が 1 リクエスト 1 回だけ走ることも検証)
    for _ in 0..3 {
        let res = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/admin/me")
                .cookie(session_cookie("token-member"))
                .to_request(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    // 3. 管理者アクセス → 200 × 1
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/me")
            .cookie(session_cookie("token-admin"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);

    let completed = buf.completed();
    assert_eq!(completed.len(), 7, "completed logs: {completed:#?}");

    for line in &completed {
        assert_eq!(line["level"], "INFO");
        assert_eq!(line["fields"]["method"], "GET");
        assert_eq!(line["fields"]["route"], "/admin/me");
        assert!(
            line["fields"]["request_id"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
            "{line}"
        );
        // root span から切り離されていること
        assert!(line["span"].is_null(), "{line}");
        assert!(line["spans"].is_null(), "{line}");
    }

    let status_401: Vec<_> = completed
        .iter()
        .filter(|l| l["fields"]["status"].as_u64() == Some(401))
        .collect();
    assert_eq!(status_401.len(), 3);
    assert!(
        status_401
            .iter()
            .all(|l| l["fields"]["error"] == "unauthorized")
    );

    let status_403: Vec<_> = completed
        .iter()
        .filter(|l| l["fields"]["status"].as_u64() == Some(403))
        .collect();
    assert_eq!(status_403.len(), 3);
    assert!(
        status_403
            .iter()
            .all(|l| l["fields"]["error"] == "forbidden")
    );

    let status_200: Vec<_> = completed
        .iter()
        .filter(|l| l["fields"]["status"].as_u64() == Some(200))
        .collect();
    assert_eq!(status_200.len(), 1);
    assert!(status_200[0]["fields"]["error"].is_null());

    // discalendar_api::admin の認可警告は非管理者 403 と 1:1 で一致する
    let admin_warns = buf.by_target("discalendar_api::admin");
    assert_eq!(admin_warns.len(), 3, "admin warns: {admin_warns:#?}");
    assert!(
        admin_warns.iter().all(|l| {
            l["level"] == "WARN" && l["fields"]["discord_user_id"] == MEMBER_DISCORD_ID
        })
    );

    // tracing-actix-web は emit_event_on_error を切っているため 0 件
    let middleware_logs = buf.by_target("tracing_actix_web::middleware");
    assert!(
        middleware_logs.is_empty(),
        "unexpected tracing_actix_web::middleware logs: {middleware_logs:#?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn all_4xx_paths_compress_406_and_mcp_routes_emit_one_completed_line(pool: PgPool) {
    seed_auth_tables(&pool).await;
    let buf = LogBuf::default();
    let _guard = tracing::subscriber::set_default(subscriber(&buf, "info"));

    let app = test::init_service(build_app(
        build_state(pool),
        web::Data::new(None),
        web::Data::new(AttachmentStorage::default()),
    ))
    .await;

    // 1. GuildMember (AuthUser) の 401
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri(&format!("/guilds/{GUILD_ID}/config"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. GuildMember の不正 Snowflake ID → 400
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/guilds/not-a-snowflake/config")
            .cookie(session_cookie("token-member"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 3. JsonConfig の抽出エラー → 400
    let res = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/admin/ops/delete-guild-events")
            .cookie(session_cookie("token-admin"))
            .insert_header((header::CONTENT_TYPE, "application/json"))
            .set_payload("{invalid-json")
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 4. QueryConfig の抽出エラー → 400
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/guilds?page=not-a-number")
            .cookie(session_cookie("token-admin"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 5. ハンドラの ApiError::NotFound → 404
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/users/missing-user-id/sessions")
            .cookie(session_cookie("token-admin"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // 6. Compress の Accept-Encoding 交渉失敗 → 406 (Compress を log_requests の内側に置くことで取りこぼさない)
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/me")
            .insert_header((header::ACCEPT_ENCODING, "identity;q=0"))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_ACCEPTABLE);

    // 7. メソッド不一致 → 404
    let res = test::call_service(
        &app,
        test::TestRequest::post().uri("/admin/me").to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // 8. 未登録パス → 404 (unmatched)
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/no-such-endpoint/999888777")
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // 9. into_app() の後に登録される MCP ルート → 404 (MCP 無効時)
    let res = test::call_service(
        &app,
        test::TestRequest::post().uri("/mcp/guilds").to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);

    // 10. /healthz は QUIET_PATHS のため info フィルタでは完了ログが出ない
    let res = test::call_service(&app, test::TestRequest::get().uri("/healthz").to_request()).await;
    assert_eq!(res.status(), StatusCode::OK);

    let completed = buf.completed();
    assert_eq!(completed.len(), 9, "completed logs: {completed:#?}");

    // 1. /guilds/{guild_id}/config 401
    assert_eq!(completed[0]["fields"]["status"].as_u64(), Some(401));
    assert_eq!(completed[0]["fields"]["route"], "/guilds/{guild_id}/config");
    assert_eq!(completed[0]["fields"]["error"], "unauthorized");
    assert!(!completed[0].to_string().contains(GUILD_ID));

    // 2. /guilds/{guild_id}/config 400
    assert_eq!(completed[1]["fields"]["status"].as_u64(), Some(400));
    assert_eq!(completed[1]["fields"]["route"], "/guilds/{guild_id}/config");
    assert_eq!(completed[1]["fields"]["error"], "bad_request");
    assert!(!completed[1].to_string().contains("not-a-snowflake"));

    // 3. /admin/ops/delete-guild-events 400
    assert_eq!(completed[2]["fields"]["status"].as_u64(), Some(400));
    assert_eq!(
        completed[2]["fields"]["route"],
        "/admin/ops/delete-guild-events"
    );
    assert_eq!(completed[2]["fields"]["error"], "bad_request");
    assert!(!completed[2].to_string().contains("invalid-json"));

    // 4. QueryConfig 400
    assert_eq!(completed[3]["fields"]["status"].as_u64(), Some(400));
    assert_eq!(completed[3]["fields"]["route"], "/admin/guilds");
    assert_eq!(completed[3]["fields"]["error"], "bad_request");
    assert!(!completed[3].to_string().contains("not-a-number"));

    // 5. ハンドラの NotFound 404
    assert_eq!(completed[4]["fields"]["status"].as_u64(), Some(404));
    assert_eq!(
        completed[4]["fields"]["route"],
        "/admin/users/{user_id}/sessions"
    );
    assert_eq!(completed[4]["fields"]["error"], "not_found");
    assert!(!completed[4].to_string().contains("missing-user-id"));

    // 6. Compress 406
    assert_eq!(completed[5]["fields"]["status"].as_u64(), Some(406));
    assert_eq!(completed[5]["fields"]["route"], "/admin/me");
    assert!(
        completed[5]["fields"]["request_id"]
            .as_str()
            .is_some_and(|id| !id.is_empty()),
        "{}",
        completed[5]
    );

    // 7. POST /admin/me 404
    assert_eq!(completed[6]["fields"]["status"].as_u64(), Some(404));
    assert_eq!(completed[6]["fields"]["method"], "POST");

    // 8. unmatched 404
    assert_eq!(completed[7]["fields"]["status"].as_u64(), Some(404));
    assert_eq!(completed[7]["fields"]["route"], "unmatched");
    assert!(!completed[7].to_string().contains("999888777"));

    // 9. POST /mcp/guilds 404
    assert_eq!(completed[8]["fields"]["status"].as_u64(), Some(404));
    assert_eq!(completed[8]["fields"]["route"], "/mcp/guilds");
    assert_eq!(completed[8]["fields"]["error"], "not_found");

    assert!(buf.by_target("tracing_actix_web::middleware").is_empty());
}
