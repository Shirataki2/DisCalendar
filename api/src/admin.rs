//! 管理コンソール (`/admin/*`) の認可。
//!
//! 認証 (Better Auth のセッション) は通常の API と同じ [`AuthUser`] で行い、その上で
//! 連携済み Discord アカウントのユーザー ID が `ADMIN_DISCORD_USER_IDS` に含まれるかで判定する。
//! ギルドのメンバーシップ ([`crate::routes::GuildMember`]) は見ないので、管理者は所属していない
//! ギルドのデータも扱える。web 側の表示制御とは独立に、必ずこの extractor で拒否する。

use std::{future::Future, pin::Pin};

use actix_web::{FromRequest, HttpRequest, dev::Payload, http::Method, web};
use anyhow::anyhow;

use crate::{auth::AuthUser, error::ApiError, state::AppState};

/// 管理者かどうかの判定だけに使うエンドポイント。
///
/// web がダッシュボード等を開くたびに一般利用者からも `GET /admin/me` が呼ばれるため、
/// ここでの 403 は障害ではなく想定内の通常トラフィック。WARN で出すと本番ログの大半が
/// これで埋まる (#133) ため、このルートだけは DEBUG に落とし、それ以外の `/admin/*` への
/// 非管理者アクセスは従来どおり WARN で残す
const ADMIN_CHECK_PATH: &str = "/admin/me";

/// ホワイトリストに含まれる認証済みユーザー。ハンドラの引数に書くだけで、
/// 未認証なら 401、管理者でなければ 403 が返る
#[derive(Debug, Clone)]
pub struct AdminUser(pub AuthUser);

impl std::ops::Deref for AdminUser {
    type Target = AuthUser;

    fn deref(&self) -> &AuthUser {
        &self.0
    }
}

impl FromRequest for AdminUser {
    type Error = ApiError;
    type Future = Pin<Box<dyn Future<Output = Result<Self, ApiError>>>>;

    fn from_request(req: &HttpRequest, payload: &mut Payload) -> Self::Future {
        let user_fut = AuthUser::from_request(req, payload);
        let req = req.clone();
        Box::pin(async move {
            let user = user_fut.await?;
            let state = req
                .app_data::<web::Data<AppState>>()
                .ok_or_else(|| anyhow!("AppState is not registered"))?;
            if !state.admin.is_admin(&user.discord_user_id) {
                log_non_admin_access(&req, &user);
                return Err(ApiError::Forbidden("administrator only".into()));
            }
            Ok(AdminUser(user))
        })
    }
}

/// 非管理者による `/admin/*` へのアクセス拒否をログに記録する。
///
/// 誰が拒否されたかは運用上知りたいのでレスポンスには出さずログへ残す。
/// ただし `GET /admin/me` は一般利用者がダッシュボードを開くたびに呼ばれる確認用エンドポイントのため
/// DEBUG に落とし、本番 (`discalendar_api=info`) で WARN が増えるのを抑える (#133)。
/// 403 の発生件数自体は `request completed` (INFO) から追える。
/// 他の `/admin/*` への非管理者アクセスは UI からは発生しないため、直接アクセスや認可設定ミスの
/// 検知用に WARN のまま残す
fn log_non_admin_access(req: &HttpRequest, user: &AuthUser) {
    // `tracing::event!` はレベルを `static` の初期化式に埋めるため、実行時に決まる `Level` を渡せない。
    // フィールドとメッセージを 1 か所に保ったままレベルだけ差し替えるためにローカルマクロにする
    macro_rules! non_admin_event {
        ($level:expr) => {
            tracing::event!(
                $level,
                user_id = %user.id,
                discord_user_id = %user.discord_user_id,
                path = %req.path(),
                "non-admin user tried to access the admin API"
            )
        };
    }

    if req.method() == Method::GET && req.path() == ADMIN_CHECK_PATH {
        non_admin_event!(tracing::Level::DEBUG);
    } else {
        non_admin_event!(tracing::Level::WARN);
    }
}
