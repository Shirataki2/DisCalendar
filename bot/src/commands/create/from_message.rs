//! メッセージの候補をモーダルで修正し、`/quick` と同じ確認・保存経路へ渡す。

use std::time::Duration as Timeout;

use chrono::NaiveDateTime;
use poise::serenity_prelude as serenity;

use super::{ValidatedEvent, confirm_and_save, quick_input};
use crate::{
    data::{Context, Data},
    date_phrases,
    error::BotError,
    models::{events::NAME_MAX_CHARS, now_jst},
};

#[derive(Debug, poise::Modal)]
#[name = "予定にする（日本時間 / JST）"]
struct MessageEvent {
    #[name = "タイトル"]
    #[max_length = 32]
    name: String,
    #[name = "日付（1/9・土曜・来週の土曜・YYYY-MM-DD など）"]
    #[placeholder = "例: 2026-10-03"]
    date: String,
    #[name = "開始時刻（21:00・25:00 は翌日の 1:00）"]
    #[placeholder = "例: 21:00"]
    time: String,
    #[name = "所要時間（分・1〜10080）"]
    #[placeholder = "例: 120"]
    duration: String,
}

/// メッセージから予定の候補を読み取り、確認して作成します
#[poise::command(context_menu_command = "予定にする", guild_only, ephemeral)]
pub async fn from_message(
    ctx: poise::ApplicationContext<'_, Data, BotError>,
    message: serenity::Message,
) -> Result<(), BotError> {
    // 実行時の JST を使う。古い投稿の「明日」も実行日の翌日として表示し、必ず確認する。
    let now = now_jst();
    let locale = crate::i18n::user_locale(Context::Application(ctx));
    let defaults = LocalizedModal {
        input: MessageEvent::from_content(&message.content, now, locale),
        locale,
    };
    // 元の interaction の有効期間 (15 分) 内に、入力と確認 (2 分) を終える。
    let Some(input) =
        poise::execute_modal(ctx, Some(defaults), Some(Timeout::from_secs(300))).await?
    else {
        return Ok(());
    };
    // resolved の Message には guild_id がない場合があるため、コマンドのサーバー ID を使う。
    let jump_url = message.id.link(message.channel_id, ctx.guild_id());
    let validated = input.input.validate_localized(&jump_url, now, locale)?;
    confirm_and_save(Context::Application(ctx), validated).await
}

impl MessageEvent {
    fn from_content(content: &str, now: NaiveDateTime, locale: crate::i18n::Locale) -> Self {
        let found = date_phrases::find(content, now, locale);
        // 複数候補がある項目は決めつけず、空欄にして手入力を促す。
        Self {
            name: content
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or_default()
                .chars()
                .take(NAME_MAX_CHARS)
                .collect(),
            date: found.date.map(|date| date.to_string()).unwrap_or_default(),
            // 25:00 はそのまま入れる。日付の欄が空いていても、翌日であることが失われない
            time: found.time.map(|time| time.to_string()).unwrap_or_default(),
            duration: found
                .minutes
                .map(|minutes| minutes.to_string())
                .unwrap_or_default(),
        }
    }

    #[cfg(test)]
    fn validate(self, jump_url: &str, now: NaiveDateTime) -> Result<ValidatedEvent, BotError> {
        self.validate_localized(jump_url, now, crate::i18n::Locale::Ja)
    }

    fn validate_localized(
        self,
        jump_url: &str,
        now: NaiveDateTime,
        locale: crate::i18n::Locale,
    ) -> Result<ValidatedEvent, BotError> {
        let minutes = self.duration.trim().parse().map_err(|_| {
            crate::user_error!(
                "所要時間は 1〜10080 分（7 日）の整数で入力してください",
                "Duration must be a whole number from 1 to 10080 minutes (7 days)."
            )
        })?;
        let mut event = quick_input(
            self.name,
            self.date.trim(),
            self.time.trim(),
            Some(minutes),
            now,
            locale,
        )?;
        // 本文は転載せず、リンクのみを保存するので説明の 1000 文字制限にも収まる。
        event.description = Some(crate::tr!(
            locale,
            "元メッセージ: {jump_url}",
            "Source message: {jump_url}"
        ));
        Ok(event)
    }
}

/// Modal のラベルをコマンド実行者の言語に合わせる。
struct LocalizedModal {
    input: MessageEvent,
    locale: crate::i18n::Locale,
}
impl poise::Modal for LocalizedModal {
    fn create(defaults: Option<Self>, custom_id: String) -> serenity::CreateInteractionResponse {
        let Self { input, locale } = defaults.expect("modal defaults");
        let fields = [
            ("name", "タイトル", input.name, ""),
            (
                "date",
                "日付（1/9・土曜・来週の土曜・YYYY-MM-DD など）",
                input.date,
                "例: 2026-10-03",
            ),
            (
                "time",
                "開始時刻（21:00・25:00 は翌日の 1:00）",
                input.time,
                "例: 21:00",
            ),
            (
                "duration",
                "所要時間（分・1〜10080）",
                input.duration,
                "例: 120",
            ),
        ];
        let rows = fields
            .into_iter()
            .map(|(id, label, value, placeholder)| {
                let mut field = serenity::CreateInputText::new(
                    serenity::InputTextStyle::Short,
                    crate::messages::message(locale, label),
                    id,
                )
                .value(value)
                .placeholder(crate::messages::message(locale, placeholder));
                if id == "name" {
                    field = field.max_length(32);
                }
                serenity::CreateActionRow::InputText(field)
            })
            .collect();
        serenity::CreateInteractionResponse::Modal(
            serenity::CreateModal::new(
                custom_id,
                crate::messages::message(locale, "予定にする（日本時間 / JST）"),
            )
            .components(rows),
        )
    }
    fn parse(data: serenity::ModalInteractionData) -> Result<Self, &'static str> {
        Ok(Self {
            input: MessageEvent::parse(data)?,
            locale: crate::i18n::Locale::Ja,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;
    use poise::Modal;

    #[test]
    fn reads_jst_relative_dates_weekdays_and_time_formats() {
        let now = "2026-12-31T23:59:59".parse().unwrap(); // 木曜
        for (content, date, time, duration) in [
            ("今日21時から2時間集まろう", "2026-12-31", "21:00", "120"),
            ("明日 9:05 30分", "2027-01-01", "09:05", "30"),
            ("土曜 21時30分 1時間30分", "2027-01-02", "21:30", "90"),
            ("木曜日 ２１：００ ２時間", "2026-12-31", "21:00", "120"),
            ("月曜21時半 60分", "2027-01-04", "21:30", "60"),
            ("2028-02-29 0:00 1分", "2028-02-29", "00:00", "1"),
        ] {
            let input = MessageEvent::from_content(content, now, Locale::Ja);
            assert_eq!(
                (
                    input.date.as_str(),
                    input.time.as_str(),
                    input.duration.as_str()
                ),
                (date, time, duration),
                "{content}"
            );
        }
    }

    #[test]
    fn reads_english_relative_dates_weekdays_and_durations() {
        let now = "2026-12-31T23:59:00".parse().unwrap();
        for (text, date, duration) in [
            ("tomorrow 21:00 2 hours", "2027-01-01", "120"),
            ("Saturday 09:05 30 minutes", "2027-01-02", "30"),
            ("TODAY 21:00 1 hour", "2026-12-31", "60"),
        ] {
            let input = MessageEvent::from_content(text, now, Locale::En);
            assert_eq!(input.date, date);
            assert_eq!(input.duration, duration);
            assert!(!input.time.is_empty());
        }
        let [response, japanese] = [Locale::En, Locale::Ja].map(|locale| {
            let input = MessageEvent::from_content("", now, locale);
            LocalizedModal::create(Some(LocalizedModal { input, locale }), "test".into())
        });
        let json = serde_json::to_value(response).unwrap();
        // 英語だけを直し忘れると日本語のまま出る。ラベルは Discord の上限 (45 文字) も確かめる
        for (locale, json) in [
            (Locale::En, json.clone()),
            (Locale::Ja, serde_json::to_value(japanese).unwrap()),
        ] {
            for row in json["data"]["components"].as_array().unwrap() {
                let label = row["components"][0]["label"].as_str().unwrap();
                assert!(label.chars().count() <= 45, "{label}");
                assert_eq!(label.is_ascii(), locale == Locale::En, "{label}");
            }
        }
        assert_eq!(json["data"]["title"], "Create event (Japan time / JST)");
        assert_eq!(
            json["data"]["components"][0]["components"][0]["label"],
            "Title"
        );
    }

    #[test]
    fn leaves_unknown_invalid_and_ambiguous_fields_empty() {
        let now = "2026-09-27T00:00:00".parse().unwrap();
        for content in [
            "",
            "集まろう",
            "2026-02-30 30:00 0分",
            "2100-01-01 21:60 10081分",
            "今日か明日 20時か21時 1時間か2時間",
        ] {
            let input = MessageEvent::from_content(content, now, Locale::Ja);
            assert_eq!(
                (input.date, input.time, input.duration),
                (String::new(), String::new(), String::new()),
                "{content}"
            );
        }
        // 日付が決まらなくても、翌日の時刻であることは残す
        let late = MessageEvent::from_content("2026-02-30 25:00", now, Locale::Ja);
        assert_eq!((late.date.as_str(), late.time.as_str()), ("", "25:00"));
        let duration_only = MessageEvent::from_content("2時間", now, Locale::Ja);
        assert!(duration_only.time.is_empty());
        assert_eq!(duration_only.duration, "120");
        for content in ["999999999999999999999時間", "-2時間", "1.5時間", "1時間半"] {
            assert!(
                MessageEvent::from_content(content, now, Locale::Ja)
                    .duration
                    .is_empty(),
                "{content}"
            );
        }
        assert!(
            MessageEvent::from_content("明日21時", now, Locale::Ja)
                .duration
                .is_empty()
        );
    }

    /// 入力画面に入った値をそのまま送ると、書かれていたとおりの日時になる
    #[test]
    fn prefilled_phrases_become_the_written_date_and_time() {
        let now = "2027-01-01T12:00:00".parse().unwrap(); // 金曜
        let input = MessageEvent::from_content("レイド 1/9(土) 25:00〜27:30", now, Locale::Ja);
        assert_eq!(
            (
                input.date.as_str(),
                input.time.as_str(),
                input.duration.as_str()
            ),
            ("2027-01-09", "25:00", "150")
        );
        let event = input.validate("https://discord.com/", now).unwrap();
        assert_eq!(event.start, "2027-01-10T01:00:00".parse().unwrap());
        assert_eq!(event.end, "2027-01-10T03:30:00".parse().unwrap());
    }

    #[test]
    fn validates_manual_input_and_keeps_source_link_across_midnight() {
        let now = "2026-12-31T23:59:59".parse().unwrap();
        let jump_url =
            "https://discord.com/channels/123456789012345678/234567890123456789/345678901234567890";
        let mut input = MessageEvent::from_content(
            &format!("\n{}\n明日23:30 2時間", "あ".repeat(40)),
            now,
            Locale::Ja,
        );
        assert_eq!(input.name.chars().count(), NAME_MAX_CHARS);
        let event = input.validate(jump_url, now).unwrap();
        assert_eq!(
            event.start,
            "2027-01-01T23:30:00".parse::<NaiveDateTime>().unwrap()
        );
        assert_eq!(
            event.end,
            "2027-01-02T01:30:00".parse::<NaiveDateTime>().unwrap()
        );
        assert_eq!(
            event.description.as_deref(),
            Some(format!("元メッセージ: {jump_url}").as_str())
        );
        assert!(
            event.description.unwrap().chars().count()
                <= crate::models::events::DESCRIPTION_MAX_CHARS
        );
        input = MessageEvent {
            name: "定例".into(),
            date: " 今日 ".into(),
            time: " 21:00 ".into(),
            duration: " 60 ".into(),
        };
        assert!(input.validate(jump_url, now).is_ok());
        for duration in ["", "0", "-1", "10081", "1.5", "999999999999999999999"] {
            let input = MessageEvent {
                name: "定例".into(),
                date: "今日".into(),
                time: "21:00".into(),
                duration: duration.into(),
            };
            assert!(matches!(
                input.validate(jump_url, now),
                Err(BotError::User(_))
            ));
        }
    }
}
