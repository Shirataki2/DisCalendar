//! 複数予定の一括作成・変更 (#567)。全件を検証してから1トランザクションで保存する。
//!
//! Discord イベント連携は扱わない。外部への反映を伴わないので、操作記録は1回の呼び出しにつき1行で足りる。
//! その行の `action` は単一操作と同じ `create` / `update` (結果照会で要求する scope がそのまま決まる)、
//! `event_id` は先頭の予定を入れる。単一操作とのキーの取り違えは `request_hash` の操作名で区別する
use std::collections::HashSet;

use super::*;
use crate::{
    event_history::{self, Action, Source},
    models::notification_mentions::{self, MENTIONS_MAX, NotificationMention},
};

/// 1回に扱う件数。web の `write-tools.ts` の `BULK_MAX_EVENTS` と揃える
pub const MAX_EVENTS: usize = 50;
/// 本文の上限。全件が文字数の上限いっぱいでも収まる大きさにする。web の `MCP_MAX_BODY_BYTES` と揃える
pub const MAX_BODY_BYTES: usize = 512 * 1024;
/// 1回に確認するメンション先ユーザーの数。1分あたりの確認枠 (120人) を超えると、待っても通らなくなる
const MAX_MENTIONED_USERS: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateManyInput {
    guild_id: String,
    idempotency_key: String,
    events: Vec<serde_json::Map<String, Value>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateManyInput {
    guild_id: String,
    idempotency_key: String,
    events: Vec<UpdateItem>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateItem {
    event_id: i32,
    expected_version: String,
    changes: serde_json::Map<String, Value>,
}

/// 変更対象。作成では持たない
struct Target {
    event_id: i32,
    expected_version: String,
}

struct Item {
    target: Option<Target>,
    changes: serde_json::Map<String, Value>,
}

/// 検証を終えて保存を待つ1件
struct Prepared {
    body: EventInput,
    /// 変更前の予定のID・履歴用の内容・繰り返し予定か
    before: Option<(i32, Option<Value>, bool)>,
}

pub(super) fn configure(cfg: &mut web::ServiceConfig) {
    cfg.service(
        web::resource("/events/create-many")
            .app_data(crate::json_config().limit(MAX_BODY_BYTES))
            .route(web::post().to(create_many)),
    )
    .service(
        web::resource("/events/update-many")
            .app_data(crate::json_config().limit(MAX_BODY_BYTES))
            .route(web::post().to(update_many)),
    );
}

async fn create_many(
    user: McpUser,
    input: web::Json<CreateManyInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let input = input.into_inner();
    let items = input
        .events
        .into_iter()
        .map(|changes| Item {
            target: None,
            changes,
        })
        .collect();
    write_many(
        user,
        &input.guild_id,
        &input.idempotency_key,
        items,
        state,
        "create",
    )
    .await
}

async fn update_many(
    user: McpUser,
    input: web::Json<UpdateManyInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let input = input.into_inner();
    let items = input
        .events
        .into_iter()
        .map(|item| Item {
            target: Some(Target {
                event_id: item.event_id,
                expected_version: item.expected_version,
            }),
            changes: item.changes,
        })
        .collect();
    write_many(
        user,
        &input.guild_id,
        &input.idempotency_key,
        items,
        state,
        "update",
    )
    .await
}

async fn write_many(
    user: McpUser,
    guild_id: &str,
    idempotency_key: &str,
    items: Vec<Item>,
    state: web::Data<AppState>,
    action: &str,
) -> Result<HttpResponse, ApiError> {
    let key = hash_key(idempotency_key)?;
    if items.is_empty() || items.len() > MAX_EVENTS {
        return Err(ApiError::BadRequest(format!(
            "events must contain between 1 and {MAX_EVENTS} items"
        )));
    }
    let (access, _) = authorize(&user, &state, guild_id, action).await?;
    let fingerprint = fingerprint(action, &items)?;
    let _guard = crate::models::event_links::lock_writer(&state.pool, guild_id).await?;
    if let Some(op) = lookup(&state.pool, &user, guild_id, &key).await? {
        if op.request_hash != fingerprint {
            return Err(ApiError::Conflict(
                "idempotency key was used with different content".into(),
            ));
        }
        return Ok(HttpResponse::Ok().json(replay(op)?));
    }

    let mut tx = state.pool.begin().await?;
    crate::models::event_links::lock_guild(&mut *tx, guild_id).await?;
    lock_series(&mut tx, guild_id, &items).await?;
    let prepared = prepare_all(&mut tx, &user, &state, guild_id, &access, &items).await?;

    let now = now_jst();
    let mut events = Vec::with_capacity(prepared.len());
    let mut event_ids = Vec::with_capacity(prepared.len());
    for Prepared { body, before } in &prepared {
        let row = match before {
            None => events::create(&mut *tx, guild_id, body, now, &user.discord_user_id).await?,
            Some((id, _, recurring)) => {
                if *recurring {
                    crate::recurring_events::record_exception(&mut tx, guild_id, *id, false)
                        .await?;
                }
                events::update(&mut *tx, guild_id, *id, body, &user.discord_user_id, now)
                    .await?
                    .ok_or_else(|| ApiError::NotFound("event not found".into()))?
            }
        };
        let history_before = before.as_ref().and_then(|(_, before, _)| before.as_ref());
        let (history_action, webhook) = match before {
            None => (Action::Create, "event.created"),
            Some(_) => (Action::Update, "event.updated"),
        };
        event_history::record(
            &mut tx,
            guild_id,
            row.id,
            Some(&user.discord_user_id),
            Source::Mcp,
            history_action,
            history_before,
        )
        .await?;
        crate::webhook_outbox::enqueue(&mut tx, guild_id, row.id, webhook, &user.discord_user_id)
            .await?;
        event_ids.push(row.id);
        events.push(summary(&state, guild_id, row)?);
    }

    let result = json!({
        "request_id": user.request_id,
        "database": "succeeded",
        "discord": "not_required",
        "count": events.len(),
        "events": events,
    });
    sqlx::query("INSERT INTO mcp_event_operations (user_id,client_id,guild_id,key_hash,request_hash,action,event_id,result,discord_state,requires_discord_create,requires_bot_create) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,'not_required',false,false)")
        .bind(&user.sub).bind(&user.client_id).bind(guild_id).bind(&key).bind(fingerprint).bind(action).bind(event_ids[0]).bind(&result).execute(&mut *tx).await?;
    for id in &event_ids {
        audit(&mut tx, &user, guild_id, *id, action, &result).await?;
    }
    tx.commit().await?;
    tracing::info!(
        guild_id,
        count = event_ids.len(),
        action,
        "MCP bulk event operation completed"
    );
    Ok(HttpResponse::Ok().json(result))
}

fn fingerprint(action: &str, items: &[Item]) -> Result<String, ApiError> {
    let items: Vec<Value> = items
        .iter()
        .map(|item| {
            let target = item.target.as_ref();
            json!({
                "event_id": target.map(|t| t.event_id),
                "expected_version": target.map(|t| &t.expected_version),
                "changes": item.changes,
            })
        })
        .collect();
    let value = json!({"action": format!("{action}_many"), "events": items});
    Ok(hash(
        &serde_json::to_vec(&value).map_err(anyhow::Error::from)?,
    ))
}

/// 対象の予定が属するシリーズを、ID順にまとめてロックする。
///
/// 1件ずつのロックは指定された順になり、一覧取得時の補充 (`recurring_events::ensure_ranges`。ID順に
/// ロックし、ギルド単位のロックは取らない) と逆順になるとデッドロックする
async fn lock_series(
    conn: &mut sqlx::PgConnection,
    guild_id: &str,
    items: &[Item],
) -> sqlx::Result<()> {
    let ids: Vec<i32> = items
        .iter()
        .filter_map(|item| item.target.as_ref().map(|target| target.event_id))
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query("SELECT id FROM event_series WHERE guild_id = $1 AND id IN (SELECT series_id FROM events WHERE guild_id = $1 AND id = ANY($2)) ORDER BY id FOR UPDATE")
        .bind(guild_id)
        .bind(ids)
        .execute(conn)
        .await?;
    Ok(())
}

/// 全件を検証する。直せば通る誤りは最後まで集めて、何件目かを付けてまとめて返す
async fn prepare_all(
    conn: &mut sqlx::PgConnection,
    user: &McpUser,
    state: &AppState,
    guild_id: &str,
    access: &crate::discord::MemberAccess,
    items: &[Item],
) -> Result<Vec<Prepared>, ApiError> {
    let mut prepared = Vec::with_capacity(items.len());
    let mut problems = Vec::new();
    let mut seen = HashSet::new();
    let mut mentioned_users = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let duplicated = item
            .target
            .as_ref()
            .is_some_and(|target| !seen.insert(target.event_id));
        let outcome = if duplicated {
            Err(ApiError::BadRequest(
                "the same event_id appears more than once".into(),
            ))
        } else {
            prepare(conn, guild_id, access, item, &mut mentioned_users).await
        };
        match outcome {
            Ok(item) => prepared.push(item),
            Err(
                error @ (ApiError::BadRequest(_)
                | ApiError::Forbidden(_)
                | ApiError::NotFound(_)
                | ApiError::Conflict(_)
                | ApiError::DiscordUnresolved(_)),
            ) => problems.push((index, item.target.as_ref().map(|t| t.event_id), error)),
            Err(error) => return Err(error),
        }
    }
    if !problems.is_empty() {
        return Err(combine(problems));
    }
    if mentioned_users.len() > MAX_MENTIONED_USERS {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_MENTIONED_USERS} different users can be mentioned in one call; split the events into smaller calls"
        )));
    }
    for users in mentioned_users.chunks(MENTIONS_MAX) {
        notification_mentions::validate_targets(
            &state.discord,
            guild_id,
            Some(&user.discord_user_id),
            Some(users),
        )
        .await?;
    }
    Ok(prepared)
}

async fn prepare(
    conn: &mut sqlx::PgConnection,
    guild_id: &str,
    access: &crate::discord::MemberAccess,
    item: &Item,
    mentioned_users: &mut Vec<NotificationMention>,
) -> Result<Prepared, ApiError> {
    if item.changes.keys().any(|name| {
        matches!(
            name.as_str(),
            "discord_scheduled_event" | "discord_scheduled_event_channel_id"
        )
    }) {
        return Err(ApiError::BadRequest(
            "Discord event fields are not supported in bulk; use create_event or update_event"
                .into(),
        ));
    }
    let old = match &item.target {
        None => None,
        Some(target) => {
            ensure_resolved(&mut *conn, guild_id, target.event_id).await?;
            let row = events::find_by_id_for_update(conn, guild_id, target.event_id)
                .await?
                .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
            if super::super::event_version(&row)? != target.expected_version {
                return Err(ApiError::Conflict(
                    "event version changed; read it again".into(),
                ));
            }
            if row.discord_scheduled_event_id.is_some() {
                return Err(ApiError::BadRequest(
                    "the event is linked to a Discord event; use update_event".into(),
                ));
            }
            Some(row)
        }
    };
    let body = merge(&item.changes, old.as_ref())?;

    let retained: Vec<NotificationMention> = old
        .as_ref()
        .and_then(|row| serde_json::from_value(row.notification_mentions.clone()).ok())
        .unwrap_or_default();
    let mentions = body.notification_mentions.as_deref().unwrap_or_default();
    notification_mentions::validate(mentions)?;
    let added = notification_mentions::added(mentions, &retained);
    notification_mentions::validate_roles(
        &added,
        &access.guild,
        access
            .permissions
            .has(crate::discord::Permissions::MENTION_EVERYONE),
    )?;
    // 所属の確認は Discord への問い合わせになるので、全件分の重複を除いて最後にまとめて行う
    for mention in added {
        if matches!(mention, NotificationMention::User { .. })
            && !mentioned_users.contains(&mention)
        {
            mentioned_users.push(mention);
        }
    }

    let before = match &old {
        None => None,
        Some(row) => {
            let recurring = crate::recurring_events::info(&mut *conn, guild_id, row.id)
                .await?
                .is_some();
            if recurring {
                crate::recurring::validate_recurring_fields(&body)?;
            }
            let snapshot = event_history::snapshot(conn, guild_id, row.id).await?;
            Some((row.id, snapshot, recurring))
        }
    };
    Ok(Prepared { body, before })
}

/// 集めた誤りを1つの応答にする。種別が混ざっていたら入力の誤りとして返す
fn combine(problems: Vec<(usize, Option<i32>, ApiError)>) -> ApiError {
    let message = problems
        .iter()
        .map(|(index, event_id, error)| {
            let event = event_id.map_or_else(String::new, |id| format!(" (event_id {id})"));
            format!("item {}{event}: {error}", index + 1)
        })
        .collect::<Vec<_>>()
        .join("; ");
    let message = format!("nothing was saved; {message}");
    let kind = problems[0].2.kind();
    if problems.iter().any(|(_, _, error)| error.kind() != kind) {
        return ApiError::BadRequest(message);
    }
    match problems[0].2 {
        ApiError::Forbidden(_) => ApiError::Forbidden(message),
        ApiError::NotFound(_) => ApiError::NotFound(message),
        ApiError::Conflict(_) => ApiError::Conflict(message),
        ApiError::DiscordUnresolved(_) => ApiError::DiscordUnresolved(message),
        _ => ApiError::BadRequest(message),
    }
}

/// 続けて変更するのに必要な項目だけを返す。全項目だと50件で応答が大きくなりすぎる
fn summary(state: &AppState, guild_id: &str, row: EventRow) -> Result<Value, ApiError> {
    let id = row.id;
    let url = crate::dashboard_links::event_url(&state.site_base_url, guild_id, id, row.start_at);
    let event = output_event(row)?;
    Ok(json!({
        "event_id": id,
        "name": event["name"],
        "is_all_day": event["is_all_day"],
        "start_at": event["start_at"],
        "end_at": event["end_at"],
        "version": event["version"],
        "url": url,
    }))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{result, test_state, user, write};
    use super::*;
    use actix_web::{App, HttpServer};
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// 権限を持つ本人・Bot と、参加していないユーザー 999 を返す Discord の代わり。
    /// 返り値の数はメンション先 (888) を問い合わせた回数
    async fn discord() -> (String, Arc<AtomicUsize>, actix_web::dev::ServerHandle) {
        let lookups = Arc::new(AtomicUsize::new(0));
        let counter = lookups.clone();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = HttpServer::new(move || {
            let counter = counter.clone();
            App::new().default_service(web::to(move |req: actix_web::HttpRequest| {
                let counter = counter.clone();
                async move {
                    match req.path() {
                        "/users/@me" => HttpResponse::Ok().json(json!({"id":"444"})),
                        "/guilds/111" => HttpResponse::Ok().json(json!({
                            "id":"111","name":"guild","owner_id":"333",
                            "roles":[{"id":"111","name":"everyone","permissions":"0","position":0,"color":0,"managed":false}]
                        })),
                        path if path.ends_with("/999") => HttpResponse::NotFound().finish(),
                        path => {
                            if path.ends_with("/888") {
                                counter.fetch_add(1, Ordering::SeqCst);
                            }
                            HttpResponse::Ok().json(json!({"roles":[]}))
                        }
                    }
                }
            }))
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        let handle = server.handle();
        tokio::spawn(server);
        (origin, lookups, handle)
    }

    fn event(name: &str, day: u32) -> Value {
        json!({
            "name": name, "color": "#123456", "description": "元の説明",
            "notifications": [{"num":30,"unit":"minutes"}],
            "start_at": format!("2099-09-{day:02}T10:00:00+09:00"),
            "end_at": format!("2099-09-{day:02}T11:00:00+09:00"),
        })
    }

    async fn create(
        state: &web::Data<AppState>,
        key: &str,
        events: Value,
    ) -> Result<Value, ApiError> {
        let input =
            serde_json::from_value(json!({"guild_id":"111","idempotency_key":key,"events":events}))
                .unwrap();
        Ok(result(create_many(user(), web::Json(input), state.clone()).await?).await)
    }

    async fn update(
        state: &web::Data<AppState>,
        key: &str,
        events: Value,
    ) -> Result<Value, ApiError> {
        let input =
            serde_json::from_value(json!({"guild_id":"111","idempotency_key":key,"events":events}))
                .unwrap();
        Ok(result(update_many(user(), web::Json(input), state.clone()).await?).await)
    }

    async fn count(pool: &PgPool, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(pool).await.unwrap()
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn creates_all_or_nothing_and_replays(pool: PgPool) {
        let (origin, lookups, handle) = discord().await;
        let state = test_state(pool.clone(), &origin);
        sqlx::raw_sql("INSERT INTO guilds (guild_id,name,locale) VALUES ('111','g','ja'); INSERT INTO guild_webhooks (guild_id,url,kind,secret,created_by) VALUES ('111','http://127.0.0.1','json','test-only','333')")
            .execute(&pool).await.unwrap();

        // 複数の誤りは何件目かを付けてまとめて返し、正しい件も保存しない
        let mut long = event("三件目", 3);
        long["name"] = json!("長".repeat(33));
        let mut linked = event("二件目", 2);
        linked["discord_scheduled_event"] = json!(true);
        let Err(ApiError::BadRequest(message)) =
            create(&state, "batch", json!([event("一件目", 1), linked, long])).await
        else {
            panic!("不正な入力は400");
        };
        assert!(
            message.starts_with("nothing was saved; item 2: "),
            "{message}"
        );
        assert!(message.contains("; item 3: "), "{message}");
        assert!(!message.contains("item 1"), "{message}");
        // 参加していないユーザーへのメンションも全体を止める
        let mut absent = event("二件目", 2);
        absent["notification_mentions"] = json!([{"type":"user","id":"999"}]);
        assert!(matches!(
            create(&state, "batch", json!([event("一件目", 1), absent])).await,
            Err(ApiError::BadRequest(_))
        ));
        for size in [0, MAX_EVENTS + 1] {
            assert!(matches!(
                create(&state, "batch", json!(vec![event("件数", 1); size])).await,
                Err(ApiError::BadRequest(_))
            ));
        }
        assert_eq!(count(&pool, "SELECT count(*) FROM events").await, 0);
        assert_eq!(
            count(&pool, "SELECT count(*) FROM mcp_event_operations").await,
            0
        );

        // 失敗したキーは使われていないので、直して同じキーで送れる。同じ相手の所属確認は1回で済ませる
        let events: Vec<Value> = (1..=3)
            .map(|day| {
                let mut event = event(&format!("試合{day}"), day);
                event["notification_mentions"] = json!([{"type":"user","id":"888"}]);
                event
            })
            .collect();
        let saved = create(&state, "batch", json!(events)).await.unwrap();
        assert_eq!(lookups.load(Ordering::SeqCst), 1);
        assert_eq!(saved["database"], "succeeded");
        assert_eq!(saved["discord"], "not_required");
        assert_eq!(saved["count"], 3);
        assert_eq!(saved["events"][1]["name"], "試合2");
        assert_eq!(saved["events"][1]["start_at"], "2099-09-02T10:00:00+09:00");
        for item in saved["events"].as_array().unwrap() {
            let id = item["event_id"].as_i64().unwrap() as i32;
            let row = events::find_by_id(&pool, "111", id).await.unwrap().unwrap();
            // 返した version は、読み直さずにそのまま変更に使える
            assert_eq!(
                item["version"],
                super::super::super::event_version(&row).unwrap()
            );
            assert!(
                item["url"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!("event={id}"))
            );
        }
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM event_history WHERE source='mcp' AND action='create'"
            )
            .await,
            3
        );
        assert_eq!(
            count(&pool, "SELECT count(*) FROM guild_webhook_outbox").await,
            3
        );
        assert_eq!(count(&pool, "SELECT count(DISTINCT target_id) FROM admin_audit_logs WHERE action='mcp.event.create'").await, 3);

        // 再送と照会は元の結果を返し、予定を増やさない
        assert_eq!(create(&state, "batch", json!(events)).await.unwrap(), saved);
        let lookup: WriteInput =
            serde_json::from_value(json!({"guild_id":"111","idempotency_key":"batch"})).unwrap();
        assert_eq!(
            result(
                status(user(), web::Json(lookup), state.clone())
                    .await
                    .unwrap()
            )
            .await,
            saved
        );
        assert!(matches!(
            create(&state, "batch", json!([events[0]])).await,
            Err(ApiError::Conflict(_))
        ));
        // 単一操作と同じキーを共有しない
        let single: WriteInput = serde_json::from_value(
            json!({"guild_id":"111","idempotency_key":"batch","changes":events[0]}),
        )
        .unwrap();
        assert!(matches!(
            write(user(), single, state.clone(), "create").await,
            Err(ApiError::Conflict(_))
        ));
        assert_eq!(count(&pool, "SELECT count(*) FROM events").await, 3);

        // scope と同意済みサーバーは単一操作と同じ基準
        let input = |guild: &str| -> CreateManyInput {
            serde_json::from_value(
                json!({"guild_id":guild,"idempotency_key":"denied","events":[event("拒否", 1)]}),
            )
            .unwrap()
        };
        let mut reader = user();
        reader.scopes = vec!["events:read".into(), "events:update".into()];
        for (user, guild) in [(reader, "111"), (user(), "222")] {
            assert!(matches!(
                create_many(user, web::Json(input(guild)), state.clone()).await,
                Err(ApiError::Forbidden(_))
            ));
        }
        sqlx::query("INSERT INTO guild_config (guild_id,restricted,editor_role_ids) VALUES ('111',true,ARRAY['555'])")
            .execute(&pool).await.unwrap();
        let mut member = user();
        member.discord_user_id = "777".into();
        assert!(matches!(
            create_many(member, web::Json(input("111")), state.clone()).await,
            Err(ApiError::Forbidden(_))
        ));
        assert_eq!(count(&pool, "SELECT count(*) FROM events").await, 3);
        handle.stop(false).await;
    }

    #[sqlx::test(migrations = "./migrations")]
    async fn updates_all_or_nothing_and_only_the_given_occurrence(pool: PgPool) {
        let (origin, _, handle) = discord().await;
        let state = test_state(pool.clone(), &origin);
        let saved = create(
            &state,
            "create",
            json!([event("一", 1), event("二", 2), event("三", 3)]),
        )
        .await
        .unwrap();
        let change = |index: usize, changes: Value| {
            let item = &saved["events"][index];
            json!({"event_id":item["event_id"],"expected_version":item["version"],"changes":changes})
        };
        let id = |index: usize| saved["events"][index]["event_id"].as_i64().unwrap() as i32;

        // 古い version・無い予定・重複・Discord連携済みは、どれも全体を止める
        let mut stale = change(1, json!({"description":"新しい説明"}));
        stale["expected_version"] = json!("sha256-v1:old");
        let Err(ApiError::Conflict(message)) = update(
            &state,
            "update",
            json!([change(0, json!({"description":"新しい説明"})), stale]),
        )
        .await
        else {
            panic!("古い版は409");
        };
        assert!(
            message.contains(&format!("item 2 (event_id {})", id(1))),
            "{message}"
        );
        let mut missing = change(1, json!({}));
        missing["event_id"] = json!(999_999);
        assert!(matches!(
            update(&state, "update", json!([missing])).await,
            Err(ApiError::NotFound(_))
        ));
        assert!(matches!(
            update(
                &state,
                "update",
                json!([
                    change(0, json!({"name":"a"})),
                    change(0, json!({"name":"b"}))
                ])
            )
            .await,
            Err(ApiError::BadRequest(_))
        ));
        crate::models::event_links::insert(
            &pool,
            "111",
            id(2),
            "777",
            crate::discord::DiscordEventEntityType::External,
            None,
            now_jst(),
        )
        .await
        .unwrap();
        let linked = events::find_by_id(&pool, "111", id(2))
            .await
            .unwrap()
            .unwrap();
        let linked = json!({"event_id":id(2),"expected_version":super::super::super::event_version(&linked).unwrap(),"changes":{"name":"連携済み"}});
        assert!(matches!(
            update(
                &state,
                "update",
                json!([change(0, json!({"name":"a"})), linked])
            )
            .await,
            Err(ApiError::BadRequest(_))
        ));
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM event_history WHERE action='update'"
            )
            .await,
            0
        );
        assert_eq!(
            count(
                &pool,
                "SELECT count(*) FROM events WHERE updated_at IS NOT NULL"
            )
            .await,
            0
        );

        // 指定した項目だけを変え、省略した項目は残す
        let updated = update(
            &state,
            "update",
            json!([
                change(0, json!({"description":"新しい説明"})),
                change(1, json!({"name":"改名","description":null}))
            ]),
        )
        .await
        .unwrap();
        assert_eq!(updated["count"], 2);
        let first = events::find_by_id(&pool, "111", id(0))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.name, "一");
        assert_eq!(first.description.as_deref(), Some("新しい説明"));
        assert_eq!(first.notifications, json!([{"num":30,"unit":"minutes"}]));
        assert_eq!(
            updated["events"][0]["version"],
            super::super::super::event_version(&first).unwrap()
        );
        let second = events::find_by_id(&pool, "111", id(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.name, "改名");
        assert!(second.description.is_none());
        assert_eq!(count(&pool, "SELECT count(*) FROM event_history WHERE source='mcp' AND action='update' AND before IS NOT NULL").await, 2);

        // 繰り返し予定は指定した回だけを変え、例外として記録する
        let start = (now_jst() + chrono::Duration::days(1))
            .date()
            .and_hms_opt(10, 0, 0)
            .unwrap();
        let series: EventInput = serde_json::from_value(json!({
            "name":"定例","color":"#123456","start_at":start,"end_at":start + chrono::Duration::hours(1),
            "recurrence_rule":{"frequency":"daily","end":{"type":"count","count":3}}
        }))
        .unwrap();
        let mut tx = pool.begin().await.unwrap();
        let row = events::create(&mut *tx, "111", &series, now_jst(), "333")
            .await
            .unwrap();
        crate::recurring::attach_created(&mut tx, "111", row.id, &series, "333")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let version = super::super::super::event_version(&row).unwrap();
        update(
            &state,
            "recurring",
            json!([{"event_id":row.id,"expected_version":version,"changes":{"name":"今回だけ"}}]),
        )
        .await
        .unwrap();
        let mut conn = pool.acquire().await.unwrap();
        let info = crate::recurring_events::info(&mut conn, "111", row.id)
            .await
            .unwrap();
        assert_eq!(serde_json::to_value(info).unwrap()["is_exception"], true);
        assert_eq!(
            count(&pool, "SELECT count(*) FROM events WHERE name='定例'").await,
            2
        );
        handle.stop(false).await;
    }

    /// 一覧取得時の補充と逆順にロックしない。小さいIDのシリーズを待つ間、大きいIDのシリーズを掴まない
    #[sqlx::test(migrations = "./migrations")]
    async fn locks_series_in_id_order(pool: PgPool) {
        let (origin, _, handle) = discord().await;
        let state = test_state(pool.clone(), &origin);
        let start = (now_jst() + chrono::Duration::days(1))
            .date()
            .and_hms_opt(10, 0, 0)
            .unwrap();
        let mut events = Vec::new();
        for name in ["先のシリーズ", "後のシリーズ"] {
            let body: EventInput = serde_json::from_value(json!({
                "name":name,"color":"#123456","start_at":start,"end_at":start + chrono::Duration::hours(1),
                "recurrence_rule":{"frequency":"daily","end":{"type":"count","count":2}}
            }))
            .unwrap();
            let mut tx = pool.begin().await.unwrap();
            let row = events::create(&mut *tx, "111", &body, now_jst(), "333")
                .await
                .unwrap();
            crate::recurring::attach_created(&mut tx, "111", row.id, &body, "333")
                .await
                .unwrap();
            tx.commit().await.unwrap();
            events.push(json!({"event_id":row.id,"expected_version":super::super::super::event_version(&row).unwrap(),"changes":{"name":"変更後"}}));
        }
        events.reverse();

        let mut other = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM event_series ORDER BY id LIMIT 1 FOR UPDATE")
            .execute(&mut *other)
            .await
            .unwrap();
        let (updated, ()) = tokio::join!(update(&state, "order", json!(events)), async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while count(&pool, "SELECT count(*) FROM pg_stat_activity WHERE datname = current_database() AND wait_event_type = 'Lock'").await == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .expect("一括変更は先のシリーズのロックを待つ");
            sqlx::query("SELECT id FROM event_series ORDER BY id DESC LIMIT 1 FOR UPDATE NOWAIT")
                .execute(&mut *other)
                .await
                .expect("後のシリーズはまだ掴んでいない");
            other.commit().await.unwrap();
        });
        assert_eq!(updated.unwrap()["count"], 2);
        handle.stop(false).await;
    }
}
