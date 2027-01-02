//! ルーティング。`utoipa_actix_web` 経由で登録することで OpenAPI にも自動で載る。

mod admin;
mod admin_analytics;
mod admin_announcements;
mod admin_audit;
mod admin_guilds;
mod admin_ops;
mod admin_sql;
mod admin_status;
mod admin_users;
mod announcements;
mod api_tokens;
mod attachments;
mod event_ics;
pub(crate) mod events;
mod external_calendars;
mod feeds;
mod guilds;
mod health;
mod hooks;
mod imports;
mod invite_clicks;
mod member;
mod members;
mod polls;
mod push;
mod shares;
mod user_notifications;
mod webhooks;

pub use member::GuildMember;
use utoipa_actix_web::{scope, service_config::ServiceConfig};

pub fn configure(cfg: &mut ServiceConfig) {
    cfg.service(health::index)
        .service(health::healthz)
        .service(
            scope("/polls")
                .service(polls::list)
                .service(polls::detail)
                .service(polls::create)
                .service(polls::update)
                .service(polls::vote)
                .service(polls::close)
                .service(polls::remove)
                .service(polls::confirm)
                .service(polls::remind),
        )
        .service(push::list)
        .service(push::subscribe)
        .service(push::locale)
        .service(push::settings)
        .service(push::remove)
        .service(push::remove_current)
        // 自分宛てのお知らせ (#526)
        .service(user_notifications::list)
        .service(user_notifications::unread_count)
        .service(user_notifications::read)
        .service(
            scope("/guilds")
                // `/joined` は `/{guild_id}` より先に登録しないと guild_id として解釈される
                .service(attachments::limits)
                .service(guilds::joined)
                .service(guilds::get_guild)
                .service(members::profiles)
                .service(members::mention_profiles)
                .service(members::search)
                .service(guilds::my_permissions)
                .service(guilds::refresh_my_permissions)
                // 通知先に選べるチャンネル (#181)
                .service(guilds::channels)
                .service(guilds::event_channels)
                .service(guilds::roles)
                .service(guilds::get_config)
                .service(guilds::put_config)
                .service(guilds::get_digest)
                // 予定の有無 (#377)
                .service(guilds::event_summary)
                .service(guilds::put_digest)
                // iCal フィードの発行状況と発行・無効化 (#95)
                .service(feeds::get_feed)
                .service(feeds::issue_feed)
                .service(feeds::revoke_feed)
                .service(external_calendars::list)
                .service(external_calendars::create)
                .service(external_calendars::update)
                .service(external_calendars::remove)
                .service(external_calendars::refresh)
                .service(webhooks::list)
                .service(webhooks::create)
                .service(webhooks::set_enabled)
                .service(webhooks::remove)
                .service(webhooks::rotate)
                .service(webhooks::test_send)
                .service(api_tokens::list)
                .service(api_tokens::create)
                .service(api_tokens::rotate)
                .service(api_tokens::revoke)
                .service(api_tokens::remove),
        )
        // サーバー用 API トークンで呼び出す外部公開ルート (#405)
        // `/external/{external_id}` は `/{event_id}` より先に登録する必要がある
        .service(
            scope("/hooks")
                .service(hooks::create_event)
                .service(hooks::upsert_by_external_id)
                .service(hooks::delete_by_external_id)
                .service(hooks::update_event)
                .service(hooks::delete_event),
        )
        // iCal フィードの配信 (#95)。認証なしのデータ取得ルート (トークンが URL に入る)
        .service(feeds::download_feed)
        .service(shares::public_share)
        // 共有リンクの予定 1 件分の ICS (#348)。認証なし
        .service(event_ics::shared_event_ics)
        // 招待リンクの導入元ごとのクリック数 (#374)。web の `/invite` が呼ぶ認証なしのルート
        .service(invite_clicks::record)
        // 表示中のお知らせ (#502)。ログイン前の LP からも呼ぶ認証なしのルート
        .service(announcements::active)
        .service(
            scope("/events")
                .app_data(actix_web::web::PayloadConfig::new(
                    imports::PAYLOAD_MAX_BYTES,
                ))
                // `/@me` (横断カレンダー #98) は `/{guild_id}` より先に登録しないと guild_id として解釈される
                .service(attachments::list)
                .service(attachments::reserve)
                .service(attachments::complete)
                .service(attachments::read_url)
                .service(attachments::remove)
                .service(attachments::set_cover)
                .service(events::list_joined)
                .service(events::history)
                .service(events::search)
                // ゴミ箱 (#159)
                .service(events::trash)
                .service(events::restore)
                .service(events::purge)
                .service(shares::get_share)
                .service(shares::issue_share)
                .service(shares::revoke_share)
                // 予定 1 件分の ICS (#348)
                .service(event_ics::event_ics)
                .service(crate::recurring::preview)
                .service(imports::preview)
                .service(imports::bulk)
                .service(external_calendars::events)
                .service(events::list)
                // `/{guild_id}/search` `/trash` `/external` より後ろに置く (先だと event_id として解釈される)
                .service(events::detail)
                .service(events::create)
                .service(events::update)
                .service(events::delete),
        )
        // 管理コンソール。各ハンドラが AdminUser を要求する (#34)
        .service(
            scope("/admin")
                .service(admin::me)
                .service(admin_status::stats)
                .service(admin_analytics::analytics)
                .service(admin_status::status)
                // `/guilds/sync-check` は `/guilds/{guild_id}` より先に登録する
                // (後だと sync-check が guild_id として解釈される)
                .service(admin_status::sync_check)
                .service(crate::recurring::admin_preview)
                .service(admin_guilds::list_guilds)
                .service(admin_guilds::get_guild)
                .service(admin_guilds::list_events)
                .service(admin_guilds::create_event)
                .service(admin_guilds::update_event)
                .service(admin_guilds::delete_event)
                .service(admin_guilds::put_config)
                .service(admin_sql::run_sql)
                .service(admin_sql::history)
                .service(admin_ops::delete_guild_events)
                .service(admin_ops::purge_expired_sessions)
                .service(admin_users::list_users)
                .service(admin_users::list_sessions)
                .service(admin_users::revoke_sessions)
                .service(admin_audit::list_audit_logs)
                // 利用者向けのお知らせ (#502)
                .service(admin_announcements::list)
                .service(admin_announcements::create)
                .service(admin_announcements::update)
                .service(admin_announcements::end)
                .service(admin_announcements::remove),
        );
}
