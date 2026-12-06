//! 本番と同じ `App` 構成 (`discalendar_api::build_app`) で、401 / 403 / 400 / 404 / 406 などの
//! 4xx を含むすべてのリクエストに対してリクエスト完了ログ (`request completed`) が 1 行出ること、
//! 想定内の 4xx (特に一般利用者の `GET /admin/me` 403 や 401) で WARN ログが増えないこと、
//! 想定外の `/admin/*` 403 や 5xx が引き続き WARN / ERROR で追えることを検証する統合テスト (#133, #134)。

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

const PROD_LOG_FILTER: &str = "info,discalendar_api=info,sqlx=warn";
const DEV_LOG_FILTER: &str = "info,discalendar_api=debug,sqlx=warn";
const SESSION_COOKIE: &str = "better-auth.session_token";
const ADMIN_DISCORD_ID: &str = "100000000000000001";
const MEMBER_DISCORD_ID: &str = "100000000000000002";
const GUILD_ID: &str = "111111111111111111";

/// テストごとにランダムな署名鍵を生成する (固定値だと CodeQL のハードコード鍵警告に掛かるため)。
fn test_auth_secret() -> String {
    STANDARD.encode(rand::random::<[u8; 32]>())
}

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

    fn warn_or_error(&self) -> Vec<Value> {
        self.all_lines()
            .into_iter()
            .filter(|line| matches!(line["level"].as_str(), Some("WARN" | "ERROR")))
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

fn sign_cookie(token: &str, secret: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(token.as_bytes());
    let sig = STANDARD.encode(mac.finalize().into_bytes());
    format!("{token}.{sig}")
}

fn session_cookie(token: &str, secret: &str) -> Cookie<'static> {
    Cookie::new(SESSION_COOKIE, sign_cookie(token, secret))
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

fn build_state(pool: PgPool, auth_secret: &str) -> web::Data<AppState> {
    web::Data::new(AppState {
        pool: pool.clone(),
        sql_console_pool: pool,
        sql_known_words: Default::default(),
        discord: DiscordClient::new("test-bot-token", "http://127.0.0.1:1").unwrap(),
        site_base_url: "https://discalendar.app".into(),
        event_update_locks: Default::default(),
        auth: AuthConfig {
            secret: auth_secret.into(),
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
async fn admin_me_401_403_and_200_emit_completed_logs_without_warn(pool: PgPool) {
    seed_auth_tables(&pool).await;
    let auth_secret = test_auth_secret();
    let buf = LogBuf::default();
    let _guard = tracing::subscriber::set_default(subscriber(&buf, PROD_LOG_FILTER));

    let app = test::init_service(build_app(
        build_state(pool, &auth_secret),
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
            .cookie(session_cookie("token-expired", &auth_secret))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

    // 2. 非管理者アクセス → 403 × 3 (認可判定自体は変わらず 403 forbidden を返す)
    for _ in 0..3 {
        let res = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/admin/me")
                .cookie(session_cookie("token-member", &auth_secret))
                .to_request(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        let body: Value = test::read_body_json(res).await;
        assert_eq!(body["error"], "forbidden");
    }

    // 3. 管理者アクセス → 200 × 1
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/me")
            .cookie(session_cookie("token-admin", &auth_secret))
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

    // GET /admin/me の非管理者 403 は DEBUG のため、本番相当フィルタでは discalendar_api::admin が 0 件 (#133)
    let admin_logs = buf.by_target("discalendar_api::admin");
    assert!(
        admin_logs.is_empty(),
        "unexpected discalendar_api::admin logs at info filter: {admin_logs:#?}"
    );

    // tracing-actix-web は emit_event_on_error を切っているため 0 件
    let middleware_logs = buf.by_target("tracing_actix_web::middleware");
    assert!(
        middleware_logs.is_empty(),
        "unexpected tracing_actix_web::middleware logs: {middleware_logs:#?}"
    );

    // 401 / 403 いずれでも WARN / ERROR は 1 行も出ない
    let warn_or_error = buf.warn_or_error();
    assert!(
        warn_or_error.is_empty(),
        "unexpected WARN/ERROR logs for expected /admin/me responses: {warn_or_error:#?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn admin_me_403_logs_debug_while_other_admin_routes_keep_warn(pool: PgPool) {
    seed_auth_tables(&pool).await;
    let auth_secret = test_auth_secret();

    let app = test::init_service(build_app(
        build_state(pool, &auth_secret),
        web::Data::new(None),
        web::Data::new(AttachmentStorage::default()),
    ))
    .await;

    // 1. DEBUG 有効時 (ローカル開発の既定) は GET /admin/me の 403 でも拒否対象を DEBUG で追える
    {
        let buf = LogBuf::default();
        let _guard = tracing::subscriber::set_default(subscriber(&buf, DEV_LOG_FILTER));

        let res = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/admin/me")
                .cookie(session_cookie("token-member", &auth_secret))
                .to_request(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        let admin_logs = buf.by_target("discalendar_api::admin");
        assert_eq!(admin_logs.len(), 1, "admin logs: {admin_logs:#?}");
        assert_eq!(admin_logs[0]["level"], "DEBUG");
        assert_eq!(admin_logs[0]["fields"]["user_id"], "u-member");
        assert_eq!(
            admin_logs[0]["fields"]["discord_user_id"],
            MEMBER_DISCORD_ID
        );
        assert_eq!(admin_logs[0]["fields"]["path"], "/admin/me");
        assert!(
            buf.warn_or_error().is_empty(),
            "GET /admin/me 403 must not emit WARN/ERROR: {:#?}",
            buf.warn_or_error()
        );
    }

    // 2. 他の /admin/* への非管理者アクセスは UI からは発生しないため、本番フィルタでも WARN を維持する
    {
        let buf = LogBuf::default();
        let _guard = tracing::subscriber::set_default(subscriber(&buf, PROD_LOG_FILTER));

        let res = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/admin/stats")
                .cookie(session_cookie("token-member", &auth_secret))
                .to_request(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        let res = test::call_service(
            &app,
            test::TestRequest::get()
                .uri("/admin/guilds")
                .cookie(session_cookie("token-member", &auth_secret))
                .to_request(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        let res = test::call_service(
            &app,
            test::TestRequest::post()
                .uri("/admin/ops/delete-guild-events")
                .cookie(session_cookie("token-member", &auth_secret))
                .insert_header((header::CONTENT_TYPE, "application/json"))
                .set_payload(format!(r#"{{"guild_id":"{GUILD_ID}"}}"#))
                .to_request(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        let completed = buf.completed();
        assert_eq!(completed.len(), 3, "completed logs: {completed:#?}");
        assert!(completed.iter().all(|l| {
            l["level"] == "INFO"
                && l["fields"]["status"].as_u64() == Some(403)
                && l["fields"]["error"] == "forbidden"
        }));

        let admin_warns = buf.by_target("discalendar_api::admin");
        assert_eq!(admin_warns.len(), 3, "admin warns: {admin_warns:#?}");
        let paths: Vec<_> = admin_warns
            .iter()
            .map(|l| l["fields"]["path"].as_str())
            .collect();
        assert_eq!(
            paths,
            vec![
                Some("/admin/stats"),
                Some("/admin/guilds"),
                Some("/admin/ops/delete-guild-events"),
            ]
        );
        assert!(admin_warns.iter().all(|l| {
            l["level"] == "WARN"
                && l["fields"]["user_id"] == "u-member"
                && l["fields"]["discord_user_id"] == MEMBER_DISCORD_ID
        }));
        assert!(buf.by_target("tracing_actix_web::middleware").is_empty());
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn all_4xx_paths_compress_406_and_mcp_routes_emit_one_completed_line(pool: PgPool) {
    seed_auth_tables(&pool).await;
    let auth_secret = test_auth_secret();
    let buf = LogBuf::default();
    let _guard = tracing::subscriber::set_default(subscriber(&buf, PROD_LOG_FILTER));

    let app = test::init_service(build_app(
        build_state(pool, &auth_secret),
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
            .cookie(session_cookie("token-member", &auth_secret))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 3. JsonConfig の抽出エラー → 400
    let res = test::call_service(
        &app,
        test::TestRequest::post()
            .uri("/admin/ops/delete-guild-events")
            .cookie(session_cookie("token-admin", &auth_secret))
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
            .cookie(session_cookie("token-admin", &auth_secret))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);

    // 5. ハンドラの ApiError::NotFound → 404
    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/users/missing-user-id/sessions")
            .cookie(session_cookie("token-admin", &auth_secret))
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

    // 7. メソッド不一致 → 405 (actix-web 4.20 から、メソッドだけ合わないときは 404 ではなく 405 を返す)
    let res = test::call_service(
        &app,
        test::TestRequest::post().uri("/admin/me").to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::METHOD_NOT_ALLOWED);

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

    // 7. POST /admin/me 405
    assert_eq!(completed[6]["fields"]["status"].as_u64(), Some(405));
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
    // 想定内の 4xx (401 / 400 / 404 / 405 / 406) で WARN / ERROR が出ないこと (#133)
    assert!(
        buf.warn_or_error().is_empty(),
        "unexpected WARN/ERROR logs for expected 4xx responses: {:#?}",
        buf.warn_or_error()
    );
}

#[sqlx::test(migrations = "./migrations")]
async fn unexpected_5xx_still_emits_error_log_correlated_with_completed_log(pool: PgPool) {
    let auth_secret = test_auth_secret();
    let buf = LogBuf::default();
    let _guard = tracing::subscriber::set_default(subscriber(&buf, PROD_LOG_FILTER));

    // テスト専用のプールを閉じて DB 障害 (500 ApiError::Database) を再現する
    let app = test::init_service(build_app(
        build_state(pool.clone(), &auth_secret),
        web::Data::new(None),
        web::Data::new(AttachmentStorage::default()),
    ))
    .await;
    pool.close().await;

    let res = test::call_service(
        &app,
        test::TestRequest::get()
            .uri("/admin/me")
            .cookie(session_cookie("token-member", &auth_secret))
            .to_request(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);

    let completed = buf.completed();
    assert_eq!(completed.len(), 1, "completed logs: {completed:#?}");
    assert_eq!(completed[0]["level"], "INFO");
    assert_eq!(completed[0]["fields"]["status"].as_u64(), Some(500));
    assert_eq!(completed[0]["fields"]["route"], "/admin/me");
    assert_eq!(completed[0]["fields"]["error"], "database_error");
    let request_id = completed[0]["fields"]["request_id"]
        .as_str()
        .expect("request_id must be present");
    assert!(!request_id.is_empty());

    let error_logs: Vec<_> = buf
        .all_lines()
        .into_iter()
        .filter(|line| line["level"] == "ERROR")
        .collect();
    assert_eq!(error_logs.len(), 1, "error logs: {error_logs:#?}");
    assert_eq!(error_logs[0]["target"], "discalendar_api::error");
    assert_eq!(error_logs[0]["span"]["request_id"], request_id);
    assert!(buf.by_target("tracing_actix_web::middleware").is_empty());
}
