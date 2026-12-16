//! 表示中のお知らせ (`GET /announcements`、#502)。
//!
//! web がダッシュボードと LP の上部にバナーで出すために呼ぶ。ログイン前の LP からも呼ぶので認証なしで、
//! 返すのは本文・リンク・期間などの表示に要る項目だけ (作成者は返さない)。
//! 利用者全員がページを開くたびに呼ぶので、ブラウザに 60 秒キャッシュさせる
//! (お知らせの公開・終了が利用者に届くのは最大でその分だけ遅れる。web 側も終了日時を過ぎたものは出さない)。

use actix_web::{HttpResponse, get, web};

use crate::{
    error::{ApiError, ErrorBody},
    models::announcements::{self, PublicAnnouncement},
    state::AppState,
};

/// ブラウザ・共有キャッシュに置いてよい秒数
const MAX_AGE_SECS: u32 = 60;

/// 表示期間中のお知らせ (障害 → メンテナンス → お知らせの順に最大 3 件)
#[utoipa::path(
    tag = "meta",
    responses(
        (status = 200, body = Vec<PublicAnnouncement>),
        (status = 500, body = ErrorBody),
    ),
    security(())
)]
#[get("/announcements")]
pub async fn active(state: web::Data<AppState>) -> Result<HttpResponse, ApiError> {
    let items = announcements::list_active(&state.pool).await?;
    Ok(HttpResponse::Ok()
        .insert_header(("Cache-Control", format!("public, max-age={MAX_AGE_SECS}")))
        .json(items))
}
