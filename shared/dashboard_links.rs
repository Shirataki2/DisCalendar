//! 予定の詳細・日程調整のページを開く、メンバー向けのリンク (api と bot で共有)。
//!
//! 予定は web の `/dashboard/{guild_id}?date=YYYY-MM-DD&event={id}` が受け口 (`web/src/app/dashboard/[id]/page.tsx`)。
//! ログインとサーバーの閲覧権限が要るので、ログインなしで見られる共有リンク (`/share/{token}`) とは違う。
//!
//! - `date` が無いと web は `event` を読まないので、必ず両方を付ける
//! - `date` / `event` 以外のクエリを足さない (未ログインで開いたときの戻り先が `/dashboard` に落ちる)
//! - リンクを作った後に日時が変わっても、web が ID で引き直して今の日時で開く (#542)

use chrono::NaiveDateTime;

/// 予定の詳細を開くパス (オリジンなし)。`start_at` は DB の値 (JST) をそのまま渡す
pub fn event_path(guild_id: &str, event_id: i32, start_at: NaiveDateTime) -> String {
    format!(
        "/dashboard/{guild_id}?date={}&event={event_id}",
        start_at.format("%Y-%m-%d")
    )
}

/// 予定の詳細を開く URL。`site_base_url` は `SITE_BASE_URL` (末尾の `/` は有っても無くてもよい)
pub fn event_url(
    site_base_url: &str,
    guild_id: &str,
    event_id: i32,
    start_at: NaiveDateTime,
) -> String {
    format!(
        "{}{}",
        site_base_url.trim_end_matches('/'),
        event_path(guild_id, event_id, start_at)
    )
}

/// 日程調整のページを開くパス (オリジンなし)
pub fn poll_path(guild_id: &str, poll_id: i32) -> String {
    format!("/dashboard/{guild_id}/polls/{poll_id}")
}

/// 日程調整のページを開く URL。`site_base_url` の扱いは [`event_url`] と同じ
pub fn poll_url(site_base_url: &str, guild_id: &str, poll_id: i32) -> String {
    format!(
        "{}{}",
        site_base_url.trim_end_matches('/'),
        poll_path(guild_id, poll_id)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_links_carry_the_stored_date_and_the_event_id() {
        // 日付は JST の値をそのまま使う (UTC に直すと前日になる時刻で確かめる)
        let start_at = "2026-08-23T00:30:00".parse().unwrap();
        assert_eq!(
            event_path("782502586817314816", 42, start_at),
            "/dashboard/782502586817314816?date=2026-08-23&event=42"
        );
        for base in ["https://discalendar.app", "https://discalendar.app/"] {
            assert_eq!(
                event_url(base, "782502586817314816", 42, start_at),
                "https://discalendar.app/dashboard/782502586817314816?date=2026-08-23&event=42"
            );
            assert_eq!(
                poll_url(base, "782502586817314816", 42),
                "https://discalendar.app/dashboard/782502586817314816/polls/42"
            );
        }
    }
}
