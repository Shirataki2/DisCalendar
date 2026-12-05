use chrono::{Datelike, Duration, NaiveDateTime};
use poise::serenity_prelude::CreateEmbed;

use crate::datetime::format_datetime_localized;
use crate::{
    data::Context,
    error::BotError,
    models::{
        events::{self, Event},
        notifications::Notification,
        now_jst,
    },
    paginator::Paginator,
};

/// 1 ページに表示する予定の数
const PER_PAGE: usize = 4;

/// 予定の一覧を表示します
#[poise::command(slash_command, guild_only)]
pub async fn list(
    ctx: Context<'_>,
    #[description = "表示する予定の範囲 (省略時は未来)"] range: Option<EventRange>,
) -> Result<(), BotError> {
    let locale = crate::i18n::user_locale(ctx);
    let range = range.unwrap_or_default();
    let Some(guild_id_obj) = ctx.guild_id() else {
        return Err(crate::user_error!(
            "このコマンドはサーバー内でのみ実行できます",
            "This command can only be used in a server."
        ));
    };
    let guild_id = guild_id_obj.to_string();
    let pool = &ctx.data().pool;

    // DB を読む前に「処理中」を返し、3 秒の初回応答期限を過ぎて interaction が失敗扱いになるのを防ぐ
    ctx.defer().await?;

    let now = now_jst();
    crate::recurring_events::ensure_range(
        pool,
        &guild_id,
        now - Duration::days(366),
        now + Duration::days(730),
    )
    .await?;
    let mut events = match range {
        EventRange::Past => events::list_past(pool, &guild_id, now).await?,
        EventRange::Future => events::list_future(pool, &guild_id, now).await?,
        EventRange::Today | EventRange::Week => {
            let (start, end) = range.period(now);
            events::list_period(pool, &guild_id, start, end).await?
        }
        EventRange::Next => events::list_next(pool, &guild_id, now).await?,
        EventRange::All => events::list_all(pool, &guild_id).await?,
    };
    if events.is_empty() {
        ctx.say(crate::messages::message(locale, range.empty_message()))
            .await?;
        return Ok(());
    }
    crate::checks::redact_private_event_channels_for_everyone(
        Some(ctx.cache()),
        ctx.http(),
        guild_id_obj,
        &mut events,
    )
    .await;

    let template = CreateEmbed::new()
        .title(crate::messages::message(locale, "予定一覧"))
        .description(crate::messages::message(
            locale,
            "繰り返し予定は過去366日〜未来730日を表示します",
        ))
        .colour(0x0000ff);
    let mut paginator = Paginator::new(PER_PAGE, template);
    for event in &events {
        paginator.add(&event.name, describe_localized(event, locale), false);
    }
    paginator.start(ctx).await
}

/// 一覧の 1 件分の本文
pub(crate) fn describe_localized(event: &Event, locale: crate::i18n::Locale) -> String {
    let notifications = notifications_text(event, locale);
    crate::tr!(
        locale,
        "`開始時刻`: {}\n`終了時刻`: {}{}\n`　通知　`: {}",
        "`Start`: {}\n`End`: {}{}\n`Reminders`: {}",
        format_datetime_localized(event.start_at, event.is_all_day, locale),
        format_datetime_localized(event.end_at, event.is_all_day, locale),
        event
            .location_inline()
            .map(|location| crate::tr!(
                locale,
                "\n`　場所　`: {location}",
                "\n`Location`: {location}"
            ))
            .unwrap_or_default(),
        notifications
    )
}

/// 事前通知の表示 (`30分前, 1日前`。なければ「なし」)
pub(crate) fn notifications_text(event: &Event, locale: crate::i18n::Locale) -> String {
    // 重複をまとめて届く順に並べる (#256)。配信も同じタイミングは 1 回しか送らない
    let notifications = Notification::in_firing_order(&event.notifications());
    if notifications.is_empty() {
        crate::messages::message(locale, "なし").to_owned()
    } else {
        notifications
            .iter()
            .map(|n| n.localized(locale))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, poise::ChoiceParameter)]
pub enum EventRange {
    #[name = "過去"]
    Past,
    #[default]
    #[name = "未来"]
    Future,
    #[name = "全て"]
    All,
    #[name = "今日"]
    Today,
    #[name = "今週"]
    Week,
    #[name = "次の予定"]
    Next,
}

impl EventRange {
    /// JST の月曜始まり。終了境界は翌日または翌週月曜の 0 時。
    fn period(self, now: NaiveDateTime) -> (NaiveDateTime, NaiveDateTime) {
        let midnight = now.date().and_time(chrono::NaiveTime::MIN);
        if self == Self::Week {
            let start = midnight - Duration::days(now.weekday().num_days_from_monday().into());
            (start, start + Duration::days(7))
        } else {
            (midnight, midnight + Duration::days(1))
        }
    }

    fn empty_message(self) -> &'static str {
        match self {
            Self::Today => "今日の予定はありません",
            Self::Week => "今週の予定はありません",
            Self::Next => "これから開催される予定はありません",
            Self::Past => "過去の予定はありません",
            Self::Future => "これから開催される予定はありません",
            Self::All => "登録されている予定はありません",
        }
    }
}

#[cfg(test)]
fn describe(event: &Event) -> String {
    describe_localized(event, crate::i18n::Locale::Ja)
}
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn periods_use_jst_midnight_and_monday_across_years() {
        for now in ["2026-12-28T00:00:00", "2027-01-03T23:59:59"] {
            let (start, end) = EventRange::Week.period(now.parse().unwrap());
            assert_eq!(start, "2026-12-28T00:00:00".parse().unwrap());
            assert_eq!(end, "2027-01-04T00:00:00".parse().unwrap());
        }
        let (start, end) = EventRange::Today.period("2026-12-31T23:59:59".parse().unwrap());
        assert_eq!(start, "2026-12-31T00:00:00".parse().unwrap());
        assert_eq!(end, "2027-01-01T00:00:00".parse().unwrap());
        for range in [EventRange::Today, EventRange::Week, EventRange::Next] {
            assert!(range.empty_message().contains("予定はありません"));
        }
    }

    fn event(notifications: serde_json::Value, all_day: bool) -> Event {
        Event {
            notification_mentions: serde_json::json!([]),
            id: 1,
            guild_id: "1".to_owned(),
            name: "定例".to_owned(),
            description: None,
            location: None,
            notifications,
            color: "#2196F3".to_owned(),
            is_all_day: all_day,
            start_at: "2026-08-23T10:00:00".parse().unwrap(),
            end_at: "2026-08-24T11:30:00".parse().unwrap(),
            created_at: "2026-08-01T00:00:00".parse().unwrap(),
            created_by: None,
            updated_by: None,
            updated_at: None,
            discord_entity_type: None,
            discord_channel_id: None,
        }
    }

    #[test]
    fn describes_timed_event_with_notifications() {
        let e = event(
            json!([
                { "num": 30, "unit": "minutes" },
                { "num": 1, "unit": "days" },
            ]),
            false,
        );
        assert_eq!(
            describe(&e),
            "`開始時刻`: <t:1787446800:F> (<t:1787446800:R>)\n`終了時刻`: <t:1787538600:F> (<t:1787538600:R>)\n`　通知　`: 1日前, 30分前"
        );
    }

    #[test]
    fn lists_notifications_in_firing_order_without_duplicates() {
        // 「60分前」と「1時間前」は同じタイミングなので 1 回だけ出す (配信も 1 回、#256)
        let e = event(
            json!([
                { "num": 1, "unit": "hours" },
                { "num": 2, "unit": "hours" },
                { "num": 2, "unit": "hours" },
                { "num": 60, "unit": "minutes" },
                { "num": 1, "unit": "days" },
            ]),
            false,
        );
        assert_eq!(
            notifications_text(&e, crate::i18n::Locale::Ja),
            "1日前, 2時間前, 1時間前"
        );
    }

    #[test]
    fn describes_all_day_event_without_notifications() {
        let e = event(json!([]), true);
        assert_eq!(
            describe(&e),
            "`開始時刻`: 2026/08/23\n`終了時刻`: 2026/08/24\n`　通知　`: なし"
        );
    }

    #[test]
    fn describes_discord_channel_link_in_list() {
        let mut e = event(json!([]), true);
        e.discord_entity_type = Some("voice".into());
        e.discord_channel_id = Some("400000000000000004".into());
        assert_eq!(
            describe(&e),
            "`開始時刻`: 2026/08/23\n`終了時刻`: 2026/08/24\n`　場所　`: <#400000000000000004>\n`　通知　`: なし"
        );
        e.location = Some("補足メモ".into());
        assert_eq!(
            describe(&e),
            "`開始時刻`: 2026/08/23\n`終了時刻`: 2026/08/24\n`　場所　`: <#400000000000000004> / 補足メモ\n`　通知　`: なし"
        );
    }
}
