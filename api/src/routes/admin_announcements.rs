//! 利用者向けのお知らせの管理 (`/admin/announcements*`、#502)。
//!
//! どれも [`AdminUser`] を要求し、書き込みは操作と同じトランザクションで `admin_audit_logs` に
//! 記録する (`announcement.create` / `announcement.update` / `announcement.end` / `announcement.delete`)。
//! 利用者に表示する側は認証なしの `GET /announcements` ([`super::announcements`])。

use actix_web::{HttpResponse, delete, get, post, put, web};

use crate::{
    admin::AdminUser,
    error::{ApiError, ErrorBody},
    models::{
        admin_audit::{self, AuditEntry},
        announcements::{self, Announcement, AnnouncementInput},
    },
    state::AppState,
};

const TARGET_TYPE: &str = "announcement";

fn not_found() -> ApiError {
    ApiError::NotFound("announcement not found".into())
}

fn snapshot(announcement: &Announcement) -> Result<serde_json::Value, ApiError> {
    serde_json::to_value(announcement).map_err(|err| ApiError::Internal(err.into()))
}

/// お知らせの一覧 (表示開始の新しい順に 200 件。公開中・予約中・終了済みをすべて含む)
#[utoipa::path(
    tag = "admin",
    responses(
        (status = 200, body = Vec<Announcement>),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
    )
)]
#[get("/announcements")]
pub async fn list(
    _admin: AdminUser,
    state: web::Data<AppState>,
) -> Result<web::Json<Vec<Announcement>>, ApiError> {
    Ok(web::Json(announcements::list(&state.pool).await?))
}

/// お知らせの作成 (201)。表示開始が過去なら作成した時点で公開される
#[utoipa::path(
    tag = "admin",
    request_body = AnnouncementInput,
    responses(
        (status = 201, body = Announcement),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
    )
)]
#[post("/announcements")]
pub async fn create(
    admin: AdminUser,
    body: web::Json<AnnouncementInput>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let input = body.into_inner().validate()?;
    let mut tx = state.pool.begin().await?;
    let created = announcements::create(&mut *tx, &input, &admin.discord_user_id).await?;
    let id = created.id.to_string();
    admin_audit::record(
        &mut *tx,
        &admin,
        AuditEntry {
            action: "announcement.create",
            target_type: Some(TARGET_TYPE),
            target_id: Some(&id),
            after: Some(snapshot(&created)?),
            ..Default::default()
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(announcement_id = created.id, admin = %admin.discord_user_id, "announcement created by admin");
    Ok(HttpResponse::Created().json(created))
}

/// お知らせの更新。`reshow` が true なら `revision` が増え、閉じた人にももう一度表示される
#[utoipa::path(
    tag = "admin",
    params(("id" = i64, Path, description = "お知らせの ID")),
    request_body = AnnouncementInput,
    responses(
        (status = 200, body = Announcement),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
#[put("/announcements/{id}")]
pub async fn update(
    admin: AdminUser,
    path: web::Path<i64>,
    body: web::Json<AnnouncementInput>,
    state: web::Data<AppState>,
) -> Result<web::Json<Announcement>, ApiError> {
    let id = path.into_inner();
    let input = body.into_inner().validate()?;
    let mut tx = state.pool.begin().await?;
    let before = announcements::get_for_update(&mut *tx, id)
        .await?
        .ok_or_else(not_found)?;
    let after = announcements::update(&mut *tx, id, &input)
        .await?
        .ok_or_else(not_found)?;
    let target_id = id.to_string();
    admin_audit::record(
        &mut *tx,
        &admin,
        AuditEntry {
            action: "announcement.update",
            target_type: Some(TARGET_TYPE),
            target_id: Some(&target_id),
            before: Some(snapshot(&before)?),
            after: Some(snapshot(&after)?),
            detail: Some(serde_json::json!({ "reshow": input.reshow })),
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(announcement_id = id, admin = %admin.discord_user_id, "announcement updated by admin");
    Ok(web::Json(after))
}

/// お知らせの表示を今すぐ終える (終了日時を現在時刻にする)。予約中のものは表示されないまま終了済みになる
#[utoipa::path(
    tag = "admin",
    params(("id" = i64, Path, description = "お知らせの ID")),
    responses(
        (status = 200, body = Announcement),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
#[post("/announcements/{id}/end")]
pub async fn end(
    admin: AdminUser,
    path: web::Path<i64>,
    state: web::Data<AppState>,
) -> Result<web::Json<Announcement>, ApiError> {
    let id = path.into_inner();
    let mut tx = state.pool.begin().await?;
    let before = announcements::get_for_update(&mut *tx, id)
        .await?
        .ok_or_else(not_found)?;
    let after = announcements::end_now(&mut *tx, id)
        .await?
        .ok_or_else(not_found)?;
    let target_id = id.to_string();
    admin_audit::record(
        &mut *tx,
        &admin,
        AuditEntry {
            action: "announcement.end",
            target_type: Some(TARGET_TYPE),
            target_id: Some(&target_id),
            before: Some(snapshot(&before)?),
            after: Some(snapshot(&after)?),
            ..Default::default()
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(announcement_id = id, admin = %admin.discord_user_id, "announcement ended by admin");
    Ok(web::Json(after))
}

/// お知らせの削除 (204)。消した内容は監査ログの `before` に残る
#[utoipa::path(
    tag = "admin",
    params(("id" = i64, Path, description = "お知らせの ID")),
    responses(
        (status = 204),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
    )
)]
#[delete("/announcements/{id}")]
pub async fn remove(
    admin: AdminUser,
    path: web::Path<i64>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let id = path.into_inner();
    let mut tx = state.pool.begin().await?;
    let deleted = announcements::delete(&mut *tx, id)
        .await?
        .ok_or_else(not_found)?;
    let target_id = id.to_string();
    admin_audit::record(
        &mut *tx,
        &admin,
        AuditEntry {
            action: "announcement.delete",
            target_type: Some(TARGET_TYPE),
            target_id: Some(&target_id),
            before: Some(snapshot(&deleted)?),
            ..Default::default()
        },
    )
    .await?;
    tx.commit().await?;
    tracing::info!(announcement_id = id, admin = %admin.discord_user_id, "announcement deleted by admin");
    Ok(HttpResponse::NoContent().finish())
}
