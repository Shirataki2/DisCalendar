//! 購読の本人境界・上限・外部キー・配信対象を実 DB で確認する。
use actix_web::{App, HttpResponse, HttpServer, web};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use discalendar_api::{
    models::{
        push::{self, PushScope, SubscriptionInput},
        user_activity,
    },
    push::expand,
};
use sqlx::PgPool;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::time::Duration;

fn input(id: usize) -> SubscriptionInput {
    let mut public = [1; 65];
    public[0] = 4;
    SubscriptionInput {
        locale: "ja".into(),
        endpoint: format!("https://fcm.googleapis.com/fcm/send/test-{id}"),
        p256dh: URL_SAFE_NO_PAD.encode(public),
        auth: URL_SAFE_NO_PAD.encode([1; 16]),
        device_name: format!("端末{id}"),
    }
}
#[test]
fn validates_subscription_without_allowing_arbitrary_http_targets() {
    assert!(input(1).validate().is_ok());
    for endpoint in [
        "http://fcm.googleapis.com/a",
        "https://localhost/a",
        "https://127.0.0.1/a",
        "https://fcm.googleapis.com.evil.example/a",
        "https://user@fcm.googleapis.com/a",
        "https://fcm.googleapis.com:444/a",
        "https://evil.example/?host=fcm.googleapis.com",
    ] {
        let mut i = input(1);
        i.endpoint = endpoint.into();
        assert!(i.validate().is_err());
    }
    let mut i = input(1);
    i.auth = "bad".into();
    assert!(i.validate().is_err());
    i = input(1);
    i.device_name = " ".into();
    assert!(i.validate().is_err());
}
#[sqlx::test(migrations = "./migrations")]
async fn owns_devices_and_serializes_the_ten_device_limit(pool: PgPool) {
    push::update_settings(&pool, "u1", Some(&PushScope::Created), None)
        .await
        .unwrap();
    for n in 0..9 {
        push::subscribe(&pool, "u1", &input(n)).await.unwrap();
    }
    let a = input(9);
    let b = input(10);
    let (a, b) = tokio::join!(
        push::subscribe(&pool, "u1", &a),
        push::subscribe(&pool, "u1", &b)
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert!(matches!(
        push::subscribe(&pool, "u2", &input(0)).await,
        Err(discalendar_api::error::ApiError::Conflict(_))
    ));
    let settings = push::get(&pool, "u1").await.unwrap();
    assert_eq!(settings.scope, "created");
    assert_eq!(settings.subscriptions.len(), 10);
    assert!(
        push::get(&pool, "u2")
            .await
            .unwrap()
            .subscriptions
            .is_empty()
    );
    let id = settings.subscriptions[0].id;
    push::remove(&pool, "u2", id).await.unwrap();
    push::remove_endpoint(&pool, "u2", &input(0).endpoint)
        .await
        .unwrap();
    assert_eq!(
        push::get(&pool, "u1").await.unwrap().subscriptions.len(),
        10
    );
    let json = serde_json::to_string(&settings).unwrap();
    assert!(!json.contains("endpoint"));
    assert!(!json.contains("p256dh"));
    assert!(!json.contains("auth"));
    push::remove(&pool, "u1", id).await.unwrap();
    assert_eq!(push::get(&pool, "u1").await.unwrap().subscriptions.len(), 9);
    push::subscribe(&pool, "u1", &input(1)).await.unwrap();
    assert_eq!(push::get(&pool, "u1").await.unwrap().subscriptions.len(), 9);
}
#[sqlx::test(migrations = "./migrations")]
async fn fk_is_added_after_better_auth_and_cascades_deletion(pool: PgPool) {
    let mut conn = pool.acquire().await.unwrap();
    assert!(!user_activity::ensure_user_fk(&mut conn).await.unwrap());
    let complete = tokio::spawn(user_activity::complete_user_fks(pool.clone()));
    push::subscribe(&pool, "ghost", &input(0)).await.unwrap();
    push::update_settings(&pool, "ghost", Some(&PushScope::All), None)
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE \"user\" (id TEXT PRIMARY KEY); INSERT INTO \"user\" VALUES ('u1');",
    )
    .execute(&pool)
    .await
    .unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(5), complete)
        .await
        .unwrap()
        .unwrap();
    assert!(user_activity::ensure_user_fk(&mut conn).await.unwrap());
    assert!(
        push::get(&pool, "ghost")
            .await
            .unwrap()
            .subscriptions
            .is_empty()
    );
    assert_eq!(push::get(&pool, "ghost").await.unwrap().scope, "off");
    push::subscribe(&pool, "u1", &input(1)).await.unwrap();
    push::update_settings(&pool, "u1", Some(&PushScope::All), None)
        .await
        .unwrap();
    sqlx::query("DELETE FROM \"user\" WHERE id='u1'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        push::get(&pool, "u1")
            .await
            .unwrap()
            .subscriptions
            .is_empty()
    );
    assert_eq!(push::get(&pool, "u1").await.unwrap().scope, "off");
}
#[sqlx::test(migrations = "./migrations")]
async fn outbox_targets_scope_creator_and_registration_time_idempotently(pool: PgPool) {
    sqlx::raw_sql(r#"
      CREATE TABLE "account" ("userId" TEXT, "providerId" TEXT, "accountId" TEXT);
      INSERT INTO "account" VALUES ('all','discord','1'),('created','discord','2'),('other','discord','3'),('off','discord','4'),('new','discord','5'),('nonmember','discord','6'),('retry','discord','7');
      INSERT INTO guilds (guild_id,name,locale) VALUES ('111','サーバー','ja');
      INSERT INTO guild_config (guild_id,restricted) VALUES ('111',true);
      INSERT INTO events (guild_id,name,color,is_all_day,start_at,end_at,created_by)
        SELECT '111','予定','#5865F2',false,now() AT TIME ZONE 'Asia/Tokyo',now() AT TIME ZONE 'Asia/Tokyo','2' FROM generate_series(1,101);
    "#).execute(&pool).await.unwrap();
    for (n, user, scope) in [
        (0, "all", PushScope::All),
        (1, "created", PushScope::Created),
        (2, "other", PushScope::Created),
        (3, "off", PushScope::Off),
        (4, "new", PushScope::All),
        (5, "nonmember", PushScope::All),
        (6, "retry", PushScope::All),
    ] {
        push::subscribe(&pool, user, &input(n)).await.unwrap();
        push::update_settings(&pool, user, Some(&scope), None)
            .await
            .unwrap();
    }
    sqlx::raw_sql(r#"
      UPDATE push_subscriptions SET created_at = now() - interval '1 hour' WHERE user_id <> 'new';
      INSERT INTO push_outbox (event_id,fire_at,start_at) SELECT id, (now() AT TIME ZONE 'Asia/Tokyo') - interval '1 minute', start_at FROM events;
    "#).execute(&pool).await.unwrap();
    let single_pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with((*pool.connect_options()).clone())
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let unavailable = Arc::new(AtomicBool::new(true));
    let server_unavailable = unavailable.clone();
    let server_calls = calls.clone();
    let server_pool = single_pool.clone();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(move || {
        let calls = server_calls.clone();
        let unavailable = server_unavailable.clone();
        let pool = server_pool.clone();
        App::new().route(
            "/guilds/111/members/{id}",
            web::get().to(move |id: web::Path<String>| {
                let calls = calls.clone();
                let unavailable = unavailable.clone();
                let pool = pool.clone();
                async move {
                    // 所属確認中に唯一の接続を占有していないことも確認する。
                    sqlx::query("SELECT 1").execute(&pool).await.unwrap();
                    calls.fetch_add(1, Ordering::SeqCst);
                    match id.as_str() {
                        "6" => HttpResponse::NotFound().finish(),
                        "7" if unavailable.load(Ordering::SeqCst) => {
                            HttpResponse::InternalServerError().finish()
                        }
                        _ => HttpResponse::Ok().json(serde_json::json!({"roles":[]})),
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
    let discord =
        discalendar_api::discord::DiscordClient::new("test", &format!("http://{address}")).unwrap();
    let mut cursor = 0;
    tokio::time::timeout(
        Duration::from_secs(5),
        expand(&single_pool, &discord, &mut cursor),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4); // 100予定でも所属確認は利用者ごとに1回。
    let targets: Vec<String>=sqlx::query_scalar("SELECT s.user_id FROM push_deliveries d JOIN push_subscriptions s ON s.id=d.subscription_id ORDER BY s.user_id").fetch_all(&pool).await.unwrap();
    assert_eq!(targets, [vec!["all"; 100], vec!["created"; 100]].concat());
    let expanded: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox WHERE expanded")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(expanded, 0);
    expand(&single_pool, &discord, &mut cursor).await.unwrap();
    expand(&single_pool, &discord, &mut cursor).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 4); // 継続エラーの再照会は利用者ごとに60秒あける。
    let targets: Vec<String>=sqlx::query_scalar("SELECT s.user_id FROM push_deliveries d JOIN push_subscriptions s ON s.id=d.subscription_id ORDER BY s.user_id").fetch_all(&pool).await.unwrap();
    assert_eq!(targets, [vec!["all"; 101], vec!["created"; 101]].concat());
    // 障害復旧後の再照会を、新しいクライアントでキャッシュ期限を待たずに検証する。
    unavailable.store(false, Ordering::SeqCst);
    let discord =
        discalendar_api::discord::DiscordClient::new("test", &format!("http://{address}")).unwrap();
    expand(&single_pool, &discord, &mut cursor).await.unwrap();
    expand(&single_pool, &discord, &mut cursor).await.unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 8);
    let targets: Vec<String>=sqlx::query_scalar("SELECT s.user_id FROM push_deliveries d JOIN push_subscriptions s ON s.id=d.subscription_id ORDER BY s.user_id").fetch_all(&pool).await.unwrap();
    assert_eq!(
        targets,
        [vec!["all"; 101], vec!["created"; 101], vec!["retry"; 101]].concat()
    );
    let expanded: bool = sqlx::query_scalar("SELECT bool_and(expanded) FROM push_outbox")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(expanded);
    handle.stop(true).await;
    push::remove_endpoint(&pool, "all", &input(0).endpoint)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_deliveries")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 202);
    sqlx::query("DELETE FROM events")
        .execute(&pool)
        .await
        .unwrap();
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_deliveries")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn rollback_removes_only_push_tables_and_its_migration(pool: PgPool) {
    // push_subscriptions を参照する表を後から足したので、新しい順に戻す
    sqlx::raw_sql(include_str!(
        "../rollback/20261231093020_drop_user_notification_push.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20260907090000_drop_push_notifications.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    let missing: bool=sqlx::query_scalar("SELECT to_regclass('push_subscriptions') IS NULL AND to_regclass('user_push_settings') IS NULL AND to_regclass('push_outbox') IS NULL AND to_regclass('push_deliveries') IS NULL AND to_regclass('events') IS NOT NULL AND to_regclass('user_daily_activity') IS NOT NULL")
        .fetch_one(&pool).await.unwrap();
    assert!(missing);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM _sqlx_migrations WHERE version = 20260907090000")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = "./migrations")]
async fn subscription_language_follows_each_device_and_preserves_ownership(pool: PgPool) {
    let mut english = input(1);
    english.locale = "en-US".into();
    push::subscribe(&pool, "u1", &english).await.unwrap();
    push::subscribe(&pool, "u1", &input(2)).await.unwrap();
    let locales: Vec<String> =
        sqlx::query_scalar("SELECT locale FROM push_subscriptions ORDER BY endpoint")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(locales, ["en", "ja"]);
    // 他人の登録と、誰の登録でもない端末は同じ結果になる (登録の有無を他人に教えない)
    assert!(
        !push::set_locale(&pool, "u2", &english.endpoint, "ja")
            .await
            .unwrap()
    );
    assert!(
        !push::set_locale(&pool, "u2", &input(3).endpoint, "ja")
            .await
            .unwrap()
    );
    let locale: String =
        sqlx::query_scalar("SELECT locale FROM push_subscriptions WHERE endpoint=$1")
            .bind(&english.endpoint)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(locale, "en", "他人の端末は更新できない");
    assert_eq!(
        push::get(&pool, "u1").await.unwrap().subscriptions.len(),
        2,
        "他人が確認しても登録は消えない"
    );
    assert!(
        push::set_locale(&pool, "u1", &english.endpoint, "fr")
            .await
            .unwrap()
    );
    let locale: String =
        sqlx::query_scalar("SELECT locale FROM push_subscriptions WHERE endpoint=$1")
            .bind(&english.endpoint)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(locale, "ja", "未対応言語は日本語に戻す");
    push::subscribe(&pool, "u1", &english).await.unwrap();
    let locale: String =
        sqlx::query_scalar("SELECT locale FROM push_subscriptions WHERE endpoint=$1")
            .bind(&english.endpoint)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(locale, "en", "同じ端末の再登録でも言語を更新する");
    assert_eq!(push::get(&pool, "u1").await.unwrap().subscriptions.len(), 2);
    let old = serde_json::json!({"endpoint":english.endpoint,"p256dh":english.p256dh,"auth":english.auth,"device_name":english.device_name});
    let old: SubscriptionInput = serde_json::from_value(old).unwrap();
    assert_eq!(old.locale, "ja", "旧クライアントの登録は日本語を維持する");
}

/// (範囲, 自分宛てのお知らせ)。設定の行が無ければ `None`
async fn stored_settings(pool: &PgPool, user: &str) -> Option<(String, bool)> {
    sqlx::query_as("SELECT scope, personal FROM user_push_settings WHERE user_id = $1")
        .bind(user)
        .fetch_optional(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn personal_notifications_start_on_and_change_independently(pool: PgPool) {
    // 端末を登録するだけで受け取れる。予定の通知はオフのまま
    let settings = push::get(&pool, "u1").await.unwrap();
    assert_eq!((settings.scope.as_str(), settings.personal), ("off", true));
    assert_eq!(stored_settings(&pool, "u1").await, None);
    push::subscribe(&pool, "u1", &input(1)).await.unwrap();
    assert_eq!(
        stored_settings(&pool, "u1").await,
        Some(("off".into(), true))
    );

    // 端末の登録より先に予定の通知範囲を選んだ人も、オンで始まる
    push::update_settings(&pool, "u2", Some(&PushScope::Created), None)
        .await
        .unwrap();
    push::subscribe(&pool, "u2", &input(2)).await.unwrap();
    assert_eq!(
        stored_settings(&pool, "u2").await,
        Some(("created".into(), true))
    );

    // 先にオフを選んだ人は、端末を登録し (直し) てもオフのまま
    push::update_settings(&pool, "u3", None, Some(false))
        .await
        .unwrap();
    for _ in 0..2 {
        push::subscribe(&pool, "u3", &input(3)).await.unwrap();
    }
    assert_eq!(
        stored_settings(&pool, "u3").await,
        Some(("off".into(), false))
    );

    // 一方を変えても、もう一方と他人の設定は変わらない
    push::update_settings(&pool, "u2", None, Some(false))
        .await
        .unwrap();
    push::update_settings(&pool, "u2", Some(&PushScope::All), None)
        .await
        .unwrap();
    let settings = push::get(&pool, "u2").await.unwrap();
    assert_eq!((settings.scope.as_str(), settings.personal), ("all", false));
    assert_eq!(
        stored_settings(&pool, "u1").await,
        Some(("off".into(), true))
    );
}

/// 適用したときに、予定の通知をオフにしている人へ勝手に送り始めず、過去のお知らせもまとめて送らない
#[sqlx::test(migrations = false)]
async fn migration_respects_existing_choices_and_skips_past_notifications(pool: PgPool) {
    const VERSION: i64 = 20261231093020;
    let mut before = sqlx::migrate!("./migrations");
    before.migrations = std::borrow::Cow::Owned(
        before
            .iter()
            .filter(|m| m.version < VERSION)
            .cloned()
            .collect(),
    );
    before.run(&pool).await.unwrap();
    sqlx::raw_sql(
        r#"
        INSERT INTO user_push_settings (user_id, scope) VALUES ('all','all'), ('created','created'), ('off','off');
        INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, device_name)
            SELECT u, 'https://fcm.googleapis.com/' || u, 'key', 'auth', '端末' FROM unnest(ARRAY['all','off','unsaved']) u;
        INSERT INTO user_notifications (discord_user_id, guild_id, kind, params) VALUES ('1','111','poll_confirmed','{}');
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();

    for (user, expected) in [
        ("all", Some(("all".to_owned(), true))),
        ("created", Some(("created".to_owned(), true))),
        ("off", Some(("off".to_owned(), false))),
        // 範囲を保存せずに端末だけを登録していた人は、オフにしている人と同じ
        ("unsaved", Some(("off".to_owned(), false))),
        ("new", None),
    ] {
        assert_eq!(stored_settings(&pool, user).await, expected, "{user}");
    }
    sqlx::query("INSERT INTO user_notifications (discord_user_id, guild_id, kind, params) VALUES ('1','111','poll_confirmed','{}')")
        .execute(&pool)
        .await
        .unwrap();
    let expanded: Vec<bool> =
        sqlx::query_scalar("SELECT push_expanded FROM user_notifications ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(expanded, [true, false], "適用後に書かれた分だけを送る");

    // 戻してから、もう一度適用できる (後から入ったマイグレーションを先に戻す)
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
    sqlx::raw_sql(include_str!(
        "../rollback/20270101120000_drop_guild_all_day_notification_times.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261231093020_drop_user_notification_push.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    before.run(&pool).await.unwrap();
    let devices: i64 = sqlx::query_scalar("SELECT count(*) FROM push_subscriptions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(devices, 3, "端末の登録は残る");
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
}
