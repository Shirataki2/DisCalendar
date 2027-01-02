//! Discord への反映のテスト (#568)。消えているイベントの後始末と、カバー画像を確かめる
use std::sync::{Arc, Mutex};

use actix_web::{App, HttpRequest, HttpServer, dev::ServerHandle, http::Method};

use super::{
    tests::{result, test_state, user},
    *,
};
use crate::{attachments::AttachmentStorage, discord::DiscordEventEntityType, models::event_links};

/// 保存先 (S3) が返すカバー画像の中身
const COVER: &[u8] = b"\x89PNG\r\n\x1a\ncover";

type Posted = Arc<Mutex<Vec<Value>>>;

/// Discord と添付の保存先のモック。スケジュールイベントは作成だけ受け付け、変更・削除には 404 を返す
fn mock(posted: Posted) -> (String, ServerHandle) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = HttpServer::new(move || {
        App::new()
            .app_data(web::Data::new(posted.clone()))
            .default_service(web::to(
                |req: HttpRequest, body: web::Bytes, posted: web::Data<Posted>| async move {
                    let path = req.path();
                    if path.contains("scheduled-events") {
                        if req.method() != Method::POST {
                            return HttpResponse::NotFound()
                                .json(json!({"code": 10070, "message": "Unknown Guild Scheduled Event"}));
                        }
                        posted
                            .lock()
                            .unwrap()
                            .push(serde_json::from_slice(&body).unwrap());
                        return HttpResponse::Ok().json(json!({"id": "777"}));
                    }
                    if path.starts_with("/bucket/") {
                        return HttpResponse::Ok().body(COVER);
                    }
                    match path {
                        "/users/@me" => HttpResponse::Ok().json(json!({"id": "444"})),
                        "/guilds/111" => HttpResponse::Ok().json(json!({
                            "id": "111", "name": "guild", "owner_id": "333",
                            "roles": [{"id": "111", "name": "everyone", "permissions": "17592186044416",
                                       "position": 0, "color": 0, "managed": false}]
                        })),
                        _ => HttpResponse::Ok().json(json!({"roles": []})),
                    }
                },
            ))
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    let handle = server.handle();
    tokio::spawn(server);
    (origin, handle)
}

/// 予定を1件作る。`linked` なら Discord 側で既に消えているイベント (999) に対応付ける
async fn seed(pool: &PgPool, linked: bool) -> EventRow {
    sqlx::query("INSERT INTO guilds (guild_id,name,locale) VALUES ('111','guild','ja') ON CONFLICT DO NOTHING")
        .execute(pool)
        .await
        .unwrap();
    let body: EventInput = serde_json::from_value(json!({
        "name": "予定", "color": "#123456",
        "start_at": "2099-09-13T10:00:00", "end_at": "2099-09-13T11:00:00",
    }))
    .unwrap();
    let row = events::create(pool, "111", &body, now_jst(), "333")
        .await
        .unwrap();
    if linked {
        event_links::insert(
            pool,
            "111",
            row.id,
            "999",
            DiscordEventEntityType::External,
            None,
            now_jst(),
        )
        .await
        .unwrap();
    }
    events::find_by_id(pool, "111", row.id)
        .await
        .unwrap()
        .unwrap()
}

fn request(row: &EventRow, key: &str, changes: Value) -> WriteInput {
    serde_json::from_value(json!({
        "guild_id": "111", "idempotency_key": key, "event_id": row.id,
        "expected_version": super::super::event_version(row).unwrap(), "changes": changes,
    }))
    .unwrap()
}

#[sqlx::test(migrations = "./migrations")]
async fn missing_scheduled_event_is_cleaned_up_and_does_not_block_the_event(pool: PgPool) {
    let (origin, handle) = mock(Posted::default());
    let state = test_state(pool.clone(), &origin);
    let storage = AttachmentStorage::default();

    // 連携の解除: 成功として返り、続けて編集できる
    let row = seed(&pool, true).await;
    let input = request(&row, "unlink", json!({"discord_scheduled_event": null}));
    let unlinked = result(
        write(user(), input, state.clone(), &storage, "update")
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(unlinked["discord"], "succeeded");
    assert!(unlinked["event"]["discord_scheduled_event_id"].is_null());
    let row = events::find_by_id(&pool, "111", row.id)
        .await
        .unwrap()
        .unwrap();
    let input = request(&row, "edit", json!({"name": "編集できる"}));
    let edited = result(
        write(user(), input, state.clone(), &storage, "update")
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(edited["event"]["name"], "編集できる");

    // 削除: 成功として返り、ゴミ箱からの復元も止めない
    let row = seed(&pool, true).await;
    let deleted = result(
        write(
            user(),
            request(&row, "delete", json!({})),
            state.clone(),
            &storage,
            "delete",
        )
        .await
        .unwrap(),
    )
    .await;
    assert_eq!(deleted["discord"], "succeeded");
    ensure_resolved(&pool, "111", None).await.unwrap();

    handle.stop(false).await;
}

#[sqlx::test(migrations = "./migrations")]
async fn created_scheduled_event_has_the_cover_image(pool: PgPool) {
    use base64::Engine as _;

    let posted = Posted::default();
    let (origin, handle) = mock(posted.clone());
    let state = test_state(pool.clone(), &origin);
    let storage = AttachmentStorage(Some(crate::attachments::Store::new(
        &origin, "bucket", "key", "secret",
    )));

    // 新しい連携と、Discord 側で消えていたイベントの作り直し
    for (key, linked, changes) in [
        ("link", false, json!({"discord_scheduled_event": true})),
        ("recreate", true, json!({"name": "作り直す"})),
    ] {
        let row = seed(&pool, linked).await;
        sqlx::query("INSERT INTO event_attachments (id,guild_id,event_id,filename,content_type,size,temporary_key,object_key,ready,discord_cover) VALUES ($1,'111',$2,'c.png','image/png',$3,'tmp/' || $1,'cover/' || $1,true,true)")
            .bind(key)
            .bind(row.id)
            .bind(COVER.len() as i64)
            .execute(&pool)
            .await
            .unwrap();
        let response = result(
            write(
                user(),
                request(&row, key, changes),
                state.clone(),
                &storage,
                "update",
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(response["discord"], "succeeded", "{key}");
        assert_eq!(
            posted.lock().unwrap().pop().unwrap()["image"],
            format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(COVER)
            ),
            "{key}"
        );
    }

    // 画像を読み出せなくても連携は続ける
    let row = seed(&pool, false).await;
    sqlx::query("UPDATE event_attachments SET event_id=$1 WHERE id='link'")
        .bind(row.id)
        .execute(&pool)
        .await
        .unwrap();
    let input = request(
        &row,
        "unavailable",
        json!({"discord_scheduled_event": true}),
    );
    let response = result(
        write(
            user(),
            input,
            state,
            &AttachmentStorage::default(),
            "update",
        )
        .await
        .unwrap(),
    )
    .await;
    assert_eq!(response["discord"], "succeeded");
    assert!(posted.lock().unwrap().pop().unwrap().get("image").is_none());

    handle.stop(false).await;
}
