//! 購読情報はセッション本人だけが操作する。URL と鍵は一覧・ログに出さない。
use crate::{
    auth::AuthUser,
    error::{ApiError, ErrorBody},
    models::push::{self, DeviceStatus, PushScope, PushSettings, SubscriptionInput},
    state::AppState,
};
use actix_web::{HttpResponse, delete, get, post, put, web};
use serde::Deserialize;
use utoipa::ToSchema;

#[utoipa::path(tag = "push", responses((status = 200, body = PushSettings), (status = 401, body = ErrorBody)))]
#[get("/users/@me/push-subscriptions")]
pub async fn list(
    user: AuthUser,
    state: web::Data<AppState>,
) -> Result<web::Json<PushSettings>, ApiError> {
    Ok(web::Json(push::get(&state.pool, &user.id).await?))
}
#[utoipa::path(tag = "push", request_body = SubscriptionInput, responses((status = 204), (status = 400, body = ErrorBody), (status = 409, body = ErrorBody), (status = 401, body = ErrorBody)))]
#[post("/users/@me/push-subscriptions")]
pub async fn subscribe(
    user: AuthUser,
    state: web::Data<AppState>,
    body: web::Json<SubscriptionInput>,
) -> Result<HttpResponse, ApiError> {
    push::subscribe(&state.pool, &user.id, &body).await?;
    Ok(HttpResponse::NoContent().finish())
}
/// 変える項目だけを指定する (どちらか一方でも、両方でもよい)
#[derive(Deserialize, ToSchema)]
pub struct SettingsInput {
    /// 予定の通知範囲
    pub scope: Option<PushScope>,
    /// 自分宛てのお知らせ (Web の 🔔) を端末にも送るか
    pub personal: Option<bool>,
}
#[utoipa::path(tag = "push", request_body = SettingsInput, responses((status = 204), (status = 400, body = ErrorBody), (status = 401, body = ErrorBody)))]
#[put("/users/@me/push-settings")]
pub async fn settings(
    user: AuthUser,
    state: web::Data<AppState>,
    body: web::Json<SettingsInput>,
) -> Result<HttpResponse, ApiError> {
    if body.scope.is_none() && body.personal.is_none() {
        return Err(ApiError::BadRequest("specify scope or personal".into()));
    }
    push::update_settings(&state.pool, &user.id, body.scope.as_ref(), body.personal).await?;
    Ok(HttpResponse::NoContent().finish())
}
#[utoipa::path(tag = "push", params(("id" = i32, Path)), responses((status = 204), (status = 401, body = ErrorBody)))]
#[delete("/users/@me/push-subscriptions/{id}")]
pub async fn remove(
    user: AuthUser,
    state: web::Data<AppState>,
    id: web::Path<i32>,
) -> Result<HttpResponse, ApiError> {
    push::remove(&state.pool, &user.id, *id).await?;
    Ok(HttpResponse::NoContent().finish())
}
#[derive(Deserialize, ToSchema)]
pub struct EndpointInput {
    pub endpoint: String,
}
#[utoipa::path(tag = "push", request_body = EndpointInput, responses((status = 204), (status = 401, body = ErrorBody)))]
#[delete("/users/@me/push-subscriptions")]
pub async fn remove_current(
    user: AuthUser,
    state: web::Data<AppState>,
    body: web::Json<EndpointInput>,
) -> Result<HttpResponse, ApiError> {
    push::remove_endpoint(&state.pool, &user.id, &body.endpoint).await?;
    Ok(HttpResponse::NoContent().finish())
}

#[derive(Deserialize, ToSchema)]
pub struct LocaleInput {
    pub endpoint: String,
    pub locale: String,
}
/// 現在の端末の言語を更新し、本人の登録かどうかを返す。
/// web は `registered` が `false` ならブラウザの購読を解除し、前にログインしていた人宛ての通知を止める (#531)
#[utoipa::path(tag = "push", request_body = LocaleInput, responses((status = 200, body = DeviceStatus), (status = 401, body = ErrorBody)))]
#[put("/users/@me/push-subscriptions")]
pub async fn locale(
    user: AuthUser,
    state: web::Data<AppState>,
    body: web::Json<LocaleInput>,
) -> Result<web::Json<DeviceStatus>, ApiError> {
    let registered = push::set_locale(&state.pool, &user.id, &body.endpoint, &body.locale).await?;
    Ok(web::Json(DeviceStatus { registered }))
}
