//! 通知言語の変更を実 API の認可・DB 更新・投票同期で検証する。
use actix_web::{
    App, HttpMessage, HttpResponse, HttpServer, dev::Service, http::StatusCode, test, web,
};
use discalendar_api::{
    auth::{AuthConfig, AuthUser},
    discord::DiscordClient,
    models::guilds,
    routes,
    state::{AdminConfig, AppState},
};
use sqlx::PgPool;
use utoipa_actix_web::AppExt;

#[sqlx::test(migrations = "./migrations")]
async fn server_locale_requires_membership_and_management_permissions(pool: PgPool) {
    sqlx::query("INSERT INTO guilds(guild_id,name) VALUES ('111','日本語の名前')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO push_subscriptions(user_id,endpoint,p256dh,auth,device_name) VALUES ('u3','https://fcm.googleapis.com/test','test','test','device')").execute(&pool).await.unwrap();
    let poll: i32 = sqlx::query_scalar("INSERT INTO schedule_polls(guild_id,title,created_by,created_at) VALUES ('111','日本語の予定','3',now()) RETURNING id").fetch_one(&pool).await.unwrap();
    let revision: i64 =
        sqlx::query_scalar("SELECT discord_revision FROM schedule_polls WHERE id=$1")
            .bind(poll)
            .fetch_one(&pool)
            .await
            .unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = HttpServer::new(|| App::new()
        .route("/guilds/111", web::get().to(|| async { HttpResponse::Ok().json(serde_json::json!({"id":"111","name":"server","icon":null,"owner_id":"9","roles":[{"id":"111","permissions":"0","name":"everyone","color":0,"position":0,"managed":false},{"id":"8","permissions":"32","name":"manager","color":0,"position":1,"managed":false}]})) }))
        .route("/guilds/111/members/{id}", web::get().to(|id: web::Path<String>| async move { match id.as_str() { "2" => HttpResponse::Ok().json(serde_json::json!({"roles":[]})), "3" => HttpResponse::Ok().json(serde_json::json!({"roles":["8"]})), _ => HttpResponse::NotFound().finish() } })))
        .listen(listener).unwrap().run();
    let handle = server.handle();
    tokio::spawn(server);
    let state = web::Data::new(AppState {
        pool: pool.clone(),
        sql_console_pool: pool.clone(),
        sql_known_words: Default::default(),
        discord: DiscordClient::new("test", &format!("http://{address}")).unwrap(),
        site_base_url: "https://example.com".into(),
        event_update_locks: Default::default(),
        auth: AuthConfig {
            secret: "test-secret".into(),
            cookie_names: vec!["test".into()],
        },
        activity_days: moka::future::Cache::new(10),
        external_feeds: moka::future::Cache::new(10),
        external_fetch_slots: tokio::sync::Semaphore::new(4),
        api_token_rate_limits: moka::future::Cache::new(100),
        admin: AdminConfig::default(),
        started_at: chrono::Utc::now(),
    });
    // セッション検証自体は auth の既存テストに任せ、認証後の本人情報をリクエストに注入する。
    for (actor, expected) in [
        (None, StatusCode::UNAUTHORIZED),
        (Some("2"), StatusCode::FORBIDDEN),
        (Some("4"), StatusCode::FORBIDDEN),
        (Some("3"), StatusCode::OK),
    ] {
        let app = test::init_service(
            App::new()
                .into_utoipa_app()
                .app_data(state.clone())
                .configure(routes::configure)
                .into_app()
                .wrap_fn(move |req, srv| {
                    if let Some(id) = actor {
                        req.extensions_mut().insert(AuthUser {
                            id: format!("u{id}"),
                            name: "test".into(),
                            discord_user_id: id.into(),
                        });
                    }
                    srv.call(req)
                }),
        )
        .await;
        let response = test::call_service(
            &app,
            test::TestRequest::put()
                .uri("/users/@me/push-subscriptions")
                .set_json(
                    serde_json::json!({"endpoint":"https://fcm.googleapis.com/test","locale":"en"}),
                )
                .to_request(),
        )
        .await;
        if actor.is_none() {
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(response.status(), StatusCode::OK);
            let json: serde_json::Value = test::read_body_json(response).await;
            // 他人の登録だったことは返さない (未登録と同じ応答)
            assert_eq!(
                json,
                serde_json::json!({"registered": actor == Some("3")}),
                "actor={actor:?}"
            );
        }
        let device_locale: String =
            sqlx::query_scalar("SELECT locale FROM push_subscriptions WHERE user_id='u3'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            device_locale,
            if actor == Some("3") { "en" } else { "ja" },
            "端末言語の API は本人だけが更新できる"
        );
        let request = test::TestRequest::put()
            .uri("/guilds/111/config")
            .set_json(serde_json::json!({"restricted":false,"locale":"en"}))
            .to_request();
        let response = test::call_service(&app, request).await;
        assert_eq!(response.status(), expected, "actor={actor:?}");
        let stored = guilds::get_config(&pool, "111").await.unwrap();
        assert_eq!(
            stored.locale,
            if expected == StatusCode::OK {
                "en"
            } else {
                "ja"
            }
        );
        if expected == StatusCode::OK {
            let saved: String =
                sqlx::query_scalar("SELECT locale FROM guild_config WHERE guild_id='111'")
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(saved, "en", "投稿言語は退出後も残る設定に保存する");
            let json: serde_json::Value = test::read_body_json(response).await;
            assert_eq!(json["locale"], "en");
            let response = test::call_service(
                &app,
                test::TestRequest::put()
                    .uri("/guilds/111/config")
                    .set_json(serde_json::json!({"restricted":true}))
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                guilds::get_config(&pool, "111").await.unwrap().locale,
                "en",
                "省略した言語は維持する"
            );
            let response = test::call_service(
                &app,
                test::TestRequest::put()
                    .uri("/guilds/111/config")
                    .set_json(serde_json::json!({"restricted":true,"locale":"fr"}))
                    .to_request(),
            )
            .await;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
    }
    let updated: i64 =
        sqlx::query_scalar("SELECT discord_revision FROM schedule_polls WHERE id=$1")
            .bind(poll)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        updated,
        revision + 1,
        "言語変更だけでも既存投票投稿が再同期される"
    );
    let title: String = sqlx::query_scalar("SELECT title FROM schedule_polls WHERE id=$1")
        .bind(poll)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "日本語の予定", "利用者の入力は翻訳しない");
    // 後から入ったマイグレーションも新しい順に戻してから検証する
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
    sqlx::raw_sql(include_str!(
        "../rollback/20261231090000_drop_user_notifications.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261228000000_drop_poll_channel.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261217000000_drop_announcements.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261205000000_drop_discord_event_channel.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261128000000_drop_guild_api_tokens.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261121000000_drop_attachment_discord_cover.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261102000000_drop_guild_welcome_messages.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261101000000_drop_invite_clicks.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261027000000_reset_generated_range.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261026000000_revert_multi_monthly_recurrence.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261010000000_drop_events_deleted_at.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261009000000_drop_event_history.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261005000000_persist_guild_locale.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::raw_sql(include_str!(
        "../rollback/20261004000000_notification_locales.sql"
    ))
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE guilds SET locale='ja' WHERE guild_id='111'")
        .execute(&pool)
        .await
        .unwrap();
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_name='push_subscriptions' AND column_name='locale')").fetch_one(&pool).await.unwrap();
    assert!(!exists, "戻し方は追加カラムとトリガーだけを取り除く");
    // 前のイメージと同じマイグレーション集合で起動時検証を通せることを確認する。
    let mut old = sqlx::migrate!("./migrations");
    old.migrations = std::borrow::Cow::Owned(
        old.iter()
            .filter(|m| m.version < 20261004000000)
            .cloned()
            .collect(),
    );
    old.run(&pool)
        .await
        .expect("旧 API のマイグレーション検証が成功する");
    sqlx::migrate!("./migrations")
        .run(&pool)
        .await
        .expect("同じ版を再適用できる");
    assert_eq!(guilds::get_config(&pool, "111").await.unwrap().locale, "ja");
    handle.stop(true).await;
}
