//! 予定 1 件分の ICS (#348)。自分のカレンダー (Apple カレンダーなど) へ 1 回取り込むためのファイルを返す。
//! 購読するフィード (#95) とは違い、取り込んだあとの変更は反映されない。
//!
//! - `/events/{guild_id}/{event_id}/ics`: メンバー向け。閲覧の認可 ([`GuildMember`]) だけを要求し、編集権限は見ない
//!   (restricted モードは編集の制限で、閲覧はメンバー全員ができる)。Discord のチャンネルで開催する予定は、
//!   本人が閲覧できるチャンネルだけ場所に出す (予定一覧の `redact_event_channels` と同じ基準)
//! - `/share/{token}/ics`: 共有リンク (#154) を知っている人向け。**認証なし**。共有ページと同じ取得
//!   ([`shares::find`]) を通すので、失効・削除済み・Bot 退出済みは 404 になり、載る項目も共有ページと同じになる

use std::collections::HashSet;

use actix_web::{
    HttpResponse, get,
    http::header::{
        self, Charset, ContentDisposition, DispositionParam, DispositionType, ExtendedValue,
    },
    web,
};
use chrono::Utc;

use super::{
    GuildMember,
    events::{EventPath, fetch_visible_channel_ids_or_empty},
};
use crate::{
    error::{ApiError, ErrorBody},
    ical::{self, VEvent},
    models::{events, feed_tokens, shares},
    state::AppState,
};

/// 予定名をファイル名にできないとき (記号だけの予定名など) と、`filename*` を読まないクライアント向けの名前
const FALLBACK_FILE_NAME: &str = "event.ics";

/// メンバー向けの 1 件分の ICS。`UID` はフィードと同じなので、フィードで取り込んだ予定と同じ予定として扱える
#[utoipa::path(
    tag = "events",
    params(EventPath),
    responses(
        (status = 200, description = "iCalendar (text/calendar)", content_type = "text/calendar", body = String),
        (status = 401, body = ErrorBody),
        (status = 403, description = "非メンバー / Bot 未参加", body = ErrorBody),
        (status = 404, description = "予定がない (他のサーバーの予定・削除済みを含む)", body = ErrorBody),
    )
)]
#[get("/{guild_id}/{event_id}/ics")]
pub async fn event_ics(
    member: GuildMember,
    path: web::Path<EventPath>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let row = events::find_by_id(&state.pool, member.guild_id(), path.event_id)
        .await?
        .ok_or_else(|| ApiError::NotFound("event not found".into()))?;
    // 場所が入力されていればチャンネルは使わないので、Discord へ問い合わせない
    let needs_channel = row.location.as_deref().is_none_or(str::is_empty)
        && row.discord_scheduled_event_channel_id.is_some();
    let visible_channel_ids = if needs_channel {
        // 確認できなければ空集合 (= チャンネルを出さない) になる
        fetch_visible_channel_ids_or_empty(&state.discord, member.guild_id(), &member.access).await
    } else {
        HashSet::new()
    };
    // カレンダー画面でこの予定を開くリンク (web の `?date=&event=`)
    let link = format!(
        "{}/dashboard/{}?date={}&event={}",
        state.site_base_url,
        row.guild_id,
        row.start_at.format("%Y-%m-%d"),
        row.id
    );
    let event = VEvent::from_row(&row, &visible_channel_ids, &link).with_link_in_description(&link);
    Ok(ics_response(
        ical::render_event(&event, Utc::now()),
        &row.name,
    ))
}

/// 共有リンクの 1 件分の ICS。**認証なし** (トークンを知っていることが条件)。
/// 形の合わないトークン・失効・削除済み・Bot が退出済みのギルドはいずれも 404 で、存在の有無は区別しない。
/// 受け取る人はメンバーとは限らないので、リンクはカレンダー画面ではなく共有ページにする
#[utoipa::path(
    tag = "shares",
    params(("token" = String, Path, description = "共有リンクのトークン (64 文字の 16 進)")),
    responses(
        (status = 200, description = "iCalendar (text/calendar)", content_type = "text/calendar", body = String),
        (status = 404, body = ErrorBody),
    ),
    security(())
)]
#[get("/share/{token}/ics")]
pub async fn shared_event_ics(
    path: web::Path<String>,
    state: web::Data<AppState>,
) -> Result<HttpResponse, ApiError> {
    let token = path.into_inner();
    let not_found = || ApiError::NotFound("share not found".into());
    if !feed_tokens::is_token(&token) {
        return Err(not_found());
    }
    let shared = shares::find(&state.pool, &token)
        .await?
        .ok_or_else(not_found)?;
    let link = format!("{}/share/{token}", state.site_base_url);
    let event = VEvent::from_shared(&shared, ical::share_uid(&token), &link)
        .with_link_in_description(&link);
    Ok(ics_response(
        ical::render_event(&event, Utc::now()),
        &shared.name,
    ))
}

/// ファイルとして保存させる応答。予定は編集・削除・失効で変わるので、どこにもキャッシュさせない
fn ics_response(body: String, event_name: &str) -> HttpResponse {
    HttpResponse::Ok()
        .content_type("text/calendar; charset=utf-8")
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .insert_header(attachment(event_name))
        .body(body)
}

/// `Content-Disposition: attachment`。ASCII の `filename` に加えて、予定名から作った名前を
/// `filename*` (RFC 5987。対応するブラウザはこちらを優先する) で渡す
fn attachment(event_name: &str) -> ContentDisposition {
    let mut parameters = vec![DispositionParam::Filename(FALLBACK_FILE_NAME.to_owned())];
    let stem = file_stem(event_name);
    if !stem.is_empty() {
        parameters.push(DispositionParam::FilenameExt(ExtendedValue {
            charset: Charset::Ext("UTF-8".to_owned()),
            language_tag: None,
            value: format!("{stem}.ics").into_bytes(),
        }));
    }
    ContentDisposition {
        disposition: DispositionType::Attachment,
        parameters,
    }
}

/// 予定名からファイル名の本体を作る。OS がファイル名に使えない文字と、表示上の並びを変えて
/// 拡張子を別のものに見せられる制御文字 (双方向テキストの制御) は除く
fn file_stem(event_name: &str) -> String {
    let cleaned: String = event_name
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                && !matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    cleaned
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_stem_drops_characters_unusable_in_file_names() {
        assert_eq!(file_stem("定例ミーティング"), "定例ミーティング");
        assert_eq!(file_stem(" a/b\\c:d*e?f\"g<h>i|j "), "abcdefghij");
        assert_eq!(file_stem("..\u{202E}gnp.exe\r\n"), "gnp.exe");
        assert_eq!(file_stem(" ./. "), "");
    }

    #[test]
    fn attachment_carries_ascii_fallback_and_encoded_event_name() {
        let header = attachment("定例 MTG").to_string();
        assert_eq!(
            header,
            "attachment; filename=\"event.ics\"; filename*=UTF-8''%E5%AE%9A%E4%BE%8B%20MTG.ics"
        );
        // ファイル名にできる文字が残らない予定名は ASCII の名前だけにする
        assert_eq!(
            attachment("///").to_string(),
            "attachment; filename=\"event.ics\""
        );
    }
}
