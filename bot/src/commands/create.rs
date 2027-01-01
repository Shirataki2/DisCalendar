//! `/create`: 予定の作成 (旧 `commands/create.rs`)。
//!
//! 予定の入力は web のフォームに寄せる方針なので、引数は旧版と同じ最低限
//! (名称 / 開始・終了の年月日時分 / 説明 / 終日 / 色 / 事前通知 4 つまで)。
//! 保存形式は api と同じ (タイムゾーンなしの JST、通知は JSONB、終日予定は開始日 0:00 〜 終了日 0:00) で、
//! ここで作った予定は web のカレンダーにそのまま表示される
#![allow(clippy::too_many_arguments)]

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Timelike};
use poise::serenity_prelude::{self as serenity, CreateEmbed, Timestamp};

use crate::datetime::format_datetime_localized;
use crate::{
    checks,
    data::Context,
    date_phrases::{self, DateProblem},
    error::BotError,
    models::{
        events::{self, DESCRIPTION_MAX_CHARS, LOCATION_MAX_CHARS, NAME_MAX_CHARS, NewEvent},
        guild_config,
        notifications::{Notification, NotificationUnit},
        now_jst,
    },
};

mod channel_notice;
pub mod from_message;

/// 予定を新たに作成します
#[poise::command(slash_command, guild_only)]
pub async fn create(
    ctx: Context<'_>,
    #[description = "予定の名称 (32 文字まで)"]
    #[max_length = 32]
    name: String,
    #[description = "開始日時 (年)"]
    #[min = 1970]
    #[max = 2099]
    start_year: i32,
    #[description = "開始日時 (月)"]
    #[min = 1]
    #[max = 12]
    start_month: u32,
    #[description = "開始日時 (日)"]
    #[min = 1]
    #[max = 31]
    start_day: u32,
    #[description = "開始日時 (時)"]
    #[min = 0]
    #[max = 23]
    start_hour: u32,
    #[description = "開始日時 (分)"]
    #[min = 0]
    #[max = 59]
    start_minute: u32,
    #[description = "終了日時 (年)"]
    #[min = 1970]
    #[max = 2099]
    end_year: i32,
    #[description = "終了日時 (月)"]
    #[min = 1]
    #[max = 12]
    end_month: u32,
    #[description = "終了日時 (日)"]
    #[min = 1]
    #[max = 31]
    end_day: u32,
    #[description = "終了日時 (時)"]
    #[min = 0]
    #[max = 23]
    end_hour: u32,
    #[description = "終了日時 (分)"]
    #[min = 0]
    #[max = 59]
    end_minute: u32,
    #[description = "予定の説明 (1000 文字まで)"]
    #[max_length = 1000]
    description: Option<String>,
    #[description = "場所または URL (200 文字まで)"]
    #[max_length = 200]
    location: Option<String>,
    #[description = "終日の予定にする (時・分は無視されます)"] is_all_day: Option<bool>,
    #[description = "予定の色 (省略時は青)"] color: Option<Color>,
    #[description = "事前通知 (1 つ目)"] notify_1: Option<NotifyBefore>,
    #[description = "事前通知 (2 つ目)"] notify_2: Option<NotifyBefore>,
    #[description = "事前通知 (3 つ目)"] notify_3: Option<NotifyBefore>,
    #[description = "事前通知 (4 つ目)"] notify_4: Option<NotifyBefore>,
) -> Result<(), BotError> {
    // 入力の検証は I/O なしで済むので先に行う (エラーは本人にだけ見える初回応答になる)
    let input = EventInput {
        name,
        description,
        location,
        start: DateTimeInput::new(start_year, start_month, start_day, start_hour, start_minute),
        end: DateTimeInput::new(end_year, end_month, end_day, end_hour, end_minute),
        is_all_day: is_all_day.unwrap_or(false),
        color: color.unwrap_or_default(),
        notifications: [notify_1, notify_2, notify_3, notify_4]
            .into_iter()
            .flatten()
            .collect(),
    };
    let validated = input.validate()?;

    // Discord は 3 秒以内に初回応答がないと interaction を失敗扱いにする。
    // ここから先は DB と (キャッシュにないときは) Discord API を呼ぶので、先に「処理中」を返しておく。
    // defer 後の返信は公開メッセージになる (ephemeral 指定は初回応答の種別に従う) が、
    // 保存だけ成功して利用者には失敗に見える (再試行で重複登録される) 事態を防ぐ方を優先する
    ctx.defer().await?;

    save(ctx, validated).await?;
    channel_notice::show_if_unset(ctx).await;
    Ok(())
}

/// `/create`・`/quick`・「予定にする」の共通保存経路。確認待ちの後も最新の設定で認可する。
async fn save(ctx: Context<'_>, validated: ValidatedEvent) -> Result<(), BotError> {
    let locale = crate::i18n::user_locale(ctx);
    let Some(guild_id) = ctx.guild_id() else {
        return Err(crate::user_error!(
            "このコマンドはサーバー内でのみ実行できます",
            "This command can only be used in a server."
        ));
    };
    let guild_id = guild_id.to_string();
    let pool = &ctx.data().pool;

    // restricted モードのサーバーでは管理権限または編集ロールを持つユーザーが予定を作れる (api の `ensure_can_edit` と同じ)
    let config = guild_config::get(pool, &guild_id).await?;
    if !checks::author_can_edit_events(ctx, &config).await? {
        return Err(restricted_creation_error());
    }

    let event = events::create(
        pool,
        &NewEvent {
            guild_id: &guild_id,
            name: &validated.name,
            description: validated.description.as_deref(),
            location: validated.location.as_deref(),
            notifications: &validated.notifications,
            color: validated.color.hex(),
            is_all_day: validated.is_all_day,
            start_at: validated.start,
            end_at: validated.end,
            created_at: now_jst(),
            created_by: &ctx.author().id.to_string(),
        },
    )
    .await?;
    tracing::info!(
        guild_id,
        event_id = event.id,
        user_id = ctx.author().id.get(),
        "event created"
    );

    let mut embed = CreateEmbed::new()
        .title(&event.name)
        // 作った予定の詳細を開く (#542)
        .url(crate::dashboard_links::event_url(
            &ctx.data().site_base_url,
            &event.guild_id,
            event.id,
            event.start_at,
        ))
        .colour(validated.color.rgb())
        .timestamp(Timestamp::now())
        .fields([
            (
                crate::messages::message(locale, "開始"),
                format_datetime_localized(event.start_at, event.is_all_day, locale),
                true,
            ),
            (
                crate::messages::message(locale, "終了"),
                format_datetime_localized(event.end_at, event.is_all_day, locale),
                true,
            ),
        ]);
    if let Some(description) = &event.description {
        embed = embed.description(description);
    }
    if let Some(location) = &event.location {
        embed = embed.field(crate::messages::message(locale, "場所"), location, false);
    }
    if !validated.notifications.is_empty() {
        embed = embed.field(
            crate::messages::message(locale, "通知"),
            // 保存した内容 (重複をまとめたもの) を届く順に出す (#256)
            Notification::in_firing_order(&validated.notifications)
                .iter()
                .map(|n| n.localized(locale))
                .collect::<Vec<_>>()
                .join(", "),
            true,
        );
    }
    ctx.send(
        poise::CreateReply::default()
            .content(crate::messages::message(locale, "予定を作成しました"))
            .embed(embed),
    )
    .await?;
    Ok(())
}

fn restricted_creation_error() -> BotError {
    BotError::User(crate::error::UserMessage {
        ja: format!(
            "このサーバーでは予定の作成が制限されています。{}",
            checks::EDIT_PERMISSIONS_REQUIRED
        ),
        en: Some(format!(
            "Creating events is restricted in this server. {}",
            crate::messages::message(crate::i18n::Locale::En, checks::EDIT_PERMISSIONS_REQUIRED)
        )),
    })
}

/// 少ない入力で予定を作成します（保存前に日時を確認）
#[poise::command(slash_command, guild_only)]
pub async fn quick(
    ctx: Context<'_>,
    #[description = "予定の名称 (32 文字まで)"]
    #[max_length = 32]
    name: String,
    #[description = "日本時間の日付: 今日・土曜・来週の土曜・1/9・1月9日・YYYY-MM-DD など"]
    date: String,
    #[description = "日本時間の開始時刻: 21:00・21時半・25:00 (翌日の 1:00)・21:00〜23:00 など"]
    time: String,
    #[description = "所要時間 (分)。1〜10080 分。省略時は 60 分 (時刻を範囲で書いたときはその長さ)"]
    duration: Option<i64>,
) -> Result<(), BotError> {
    let locale = crate::i18n::user_locale(ctx);
    let validated = quick_input(name, &date, &time, duration, now_jst(), locale)?;
    confirm_and_save(ctx, validated).await
}

async fn confirm_and_save(ctx: Context<'_>, validated: ValidatedEvent) -> Result<(), BotError> {
    let locale = crate::i18n::user_locale(ctx);
    let confirm_id = format!("{}:quick:confirm", ctx.id());
    let cancel_id = format!("{}:quick:cancel", ctx.id());
    let reply = ctx.send(poise::CreateReply::default()
        .ephemeral(true)
        .embed(CreateEmbed::new().title(&validated.name).description(crate::tr!(locale, "開始: {} JST\n終了: {} JST\n所要時間: {} 分\n事前通知: なし（開始時の通知はサーバー設定に従います）\nこの内容で保存しますか？（2 分以内）", "Start: {} JST\nEnd: {} JST\nDuration: {} minutes\nReminders: none (start notifications follow server settings)\nSave this event? (within 2 minutes)",
            locale.datetime_with_weekday(validated.start),
            locale.datetime_with_weekday(validated.end),
            locale.count((validated.end - validated.start).num_minutes()),
        )))
        .components(vec![serenity::CreateActionRow::Buttons(vec![
            serenity::CreateButton::new(&confirm_id).label(crate::messages::message(locale, "作成する")).style(serenity::ButtonStyle::Success),
            serenity::CreateButton::new(&cancel_id).label(crate::messages::message(locale, "キャンセル")).style(serenity::ButtonStyle::Secondary),
        ])])).await?;
    let press = serenity::ComponentInteractionCollector::new(ctx.serenity_context())
        .author_id(ctx.author().id)
        .channel_id(ctx.channel_id())
        .message_id(reply.message().await?.id)
        .filter({
            let confirm_id = confirm_id.clone();
            move |press| press.data.custom_id == confirm_id || press.data.custom_id == cancel_id
        })
        .timeout(std::time::Duration::from_secs(120))
        .await;
    let confirmed = if let Some(press) = press {
        press
            .create_response(ctx.http(), serenity::CreateInteractionResponse::Acknowledge)
            .await?;
        press.data.custom_id == confirm_id
    } else {
        false
    };
    reply
        .edit(
            ctx,
            poise::CreateReply::default()
                .content(if confirmed {
                    crate::messages::message(locale, "保存しています…")
                } else {
                    crate::messages::message(
                        locale,
                        "作成を取り消しました。もう一度コマンドを実行して入力できます",
                    )
                })
                .components(vec![]),
        )
        .await?;
    if confirmed {
        let result = save(ctx, validated).await;
        reply
            .edit(
                ctx,
                poise::CreateReply::default()
                    .content(if result.is_ok() {
                        crate::messages::message(locale, "作成処理が完了しました")
                    } else {
                        crate::messages::message(
                            locale,
                            "作成処理を完了できませんでした。エラーの案内を確認してください",
                        )
                    })
                    .components(vec![]),
            )
            .await?;
        result?;
        channel_notice::show_if_unset(ctx).await;
    }
    Ok(())
}

fn quick_input(
    name: String,
    date: &str,
    time: &str,
    duration: Option<i64>,
    now: NaiveDateTime,
    locale: crate::i18n::Locale,
) -> Result<ValidatedEvent, BotError> {
    let date = date_phrases::parse_date(date, now, locale)?;
    let time = date_phrases::parse_time(time)?;
    if duration.is_some_and(|minutes| !date_phrases::DURATION_MINUTES.contains(&minutes)) {
        return Err(crate::user_error!(
            "所要時間は 1〜10080 分（7 日）の整数で指定してください。省略すると 60 分、時刻を範囲で書いたときはその長さです",
            "Duration must be a whole number from 1 to 10080 minutes (7 days). Default: 60 minutes, or the length of the time range."
        ));
    }
    if let (Some(range), Some(minutes)) = (time.minutes, duration)
        && range != minutes
    {
        return Err(crate::user_error!(
            "時刻の範囲（{range} 分）と所要時間（{minutes} 分）が合っていません。どちらかに揃えてください",
            "The time range ({range} minutes) and the duration ({minutes} minutes) do not match. Make them the same."
        ));
    }
    let minutes = duration.or(time.minutes).unwrap_or(60);
    // 24:00 以降の開始や日をまたぐ終了で、使える年の範囲を出ることがある
    let (start, end) = time
        .clock
        .on(date)
        .and_then(|start| Some((start, start.checked_add_signed(Duration::minutes(minutes))?)))
        .filter(|(_, end)| date_phrases::YEARS.contains(&end.year()))
        .ok_or(DateProblem::NotExist)?;
    let parts = |dt: NaiveDateTime| {
        DateTimeInput::new(dt.year(), dt.month(), dt.day(), dt.hour(), dt.minute())
    };
    EventInput {
        name,
        description: None,
        location: None,
        start: parts(start),
        end: parts(end),
        is_all_day: false,
        color: Color::default(),
        notifications: vec![],
    }
    .validate()
}

/// コマンドの引数をまとめたもの。`validate` で保存できる形にする
#[derive(Debug, Clone, PartialEq, Eq)]
struct EventInput {
    name: String,
    description: Option<String>,
    location: Option<String>,
    start: DateTimeInput,
    end: DateTimeInput,
    is_all_day: bool,
    color: Color,
    notifications: Vec<NotifyBefore>,
}

/// 検証済みの入力
#[derive(Debug, Clone, PartialEq, Eq)]
struct ValidatedEvent {
    name: String,
    description: Option<String>,
    location: Option<String>,
    start: NaiveDateTime,
    end: NaiveDateTime,
    is_all_day: bool,
    color: Color,
    notifications: Vec<Notification>,
}

impl EventInput {
    /// 上限値は api の `EventInput::validate` と同じ。Discord 側でも `max_length` / `min` / `max` で弾かれるが、
    /// 保存するのは Bot なのでここでも確認する
    fn validate(self) -> Result<ValidatedEvent, BotError> {
        let name = self.name.trim().to_owned();
        if name.is_empty() {
            return Err(crate::user_error!(
                "予定の名称を入力してください",
                "Enter an event title."
            ));
        }
        if name.chars().count() > NAME_MAX_CHARS {
            return Err(crate::user_error!(
                "予定の名称は {NAME_MAX_CHARS} 文字以内で入力してください",
                "The event title must be at most {NAME_MAX_CHARS} characters."
            ));
        }
        let description = self
            .description
            .map(|d| d.trim().to_owned())
            .filter(|d| !d.is_empty());
        if description
            .as_ref()
            .is_some_and(|d| d.chars().count() > DESCRIPTION_MAX_CHARS)
        {
            return Err(crate::user_error!(
                "予定の説明は {DESCRIPTION_MAX_CHARS} 文字以内で入力してください",
                "The event description must be at most {DESCRIPTION_MAX_CHARS} characters."
            ));
        }
        let location = self
            .location
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if let Some(value) = &location {
            if value.chars().count() > LOCATION_MAX_CHARS {
                return Err(crate::user_error!(
                    "場所 / URL は {LOCATION_MAX_CHARS} 文字以内で入力してください",
                    "The location or URL must be at most {LOCATION_MAX_CHARS} characters."
                ));
            }
            if let Some((scheme, rest)) = value.split_once(':')
                && !rest.chars().next().is_some_and(char::is_whitespace)
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                && scheme
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphabetic())
            {
                let parsed = url::Url::parse(value).map_err(|_| {
                    crate::user_error!(
                        "場所の URL が正しくありません",
                        "The location URL is invalid."
                    )
                })?;
                if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                    return Err(crate::user_error!(
                        "場所の URL は http または https で入力してください",
                        "The location URL must use http or https."
                    ));
                }
            }
        }
        let start = self.start.resolve(self.is_all_day)?;
        let end = self.end.resolve(self.is_all_day)?;
        // 同時刻は許可 (api と同じ)
        if end < start {
            return Err(crate::user_error!(
                "終了日時が開始日時より前になっています",
                "The end date/time is before the start."
            ));
        }
        // 同じ通知を 2 回指定しても 1 回にまとめる
        let mut notifications: Vec<Notification> = Vec::new();
        for n in self
            .notifications
            .into_iter()
            .map(NotifyBefore::notification)
        {
            if !notifications.contains(&n) {
                notifications.push(n);
            }
        }
        Ok(ValidatedEvent {
            name,
            description,
            location,
            start,
            end,
            is_all_day: self.is_all_day,
            color: self.color,
            notifications,
        })
    }
}

/// 年月日時分の引数。存在しない日付 (2/30 など) は `resolve` で弾く
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DateTimeInput {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
}

impl DateTimeInput {
    /// 旧 Bot の `check_date` と同じ範囲 (Discord の `min` / `max` と二重だが、保存前の最終確認)
    const YEARS: std::ops::RangeInclusive<i32> = date_phrases::YEARS;

    fn new(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> Self {
        Self {
            year,
            month,
            day,
            hour,
            minute,
        }
    }

    /// 終日予定は時・分を無視して 0:00 にする (web と同じ表現: 開始日 0:00 〜 終了日 0:00)
    fn resolve(self, all_day: bool) -> Result<NaiveDateTime, BotError> {
        let date = Self::YEARS
            .contains(&self.year)
            .then(|| NaiveDate::from_ymd_opt(self.year, self.month, self.day))
            .flatten()
            .ok_or_else(|| {
                crate::user_error!(
                    "日付が正しくありません: {}/{}/{}",
                    "Invalid date: {}/{}/{}",
                    self.year,
                    self.month,
                    self.day
                )
            })?;
        let time = if all_day {
            NaiveTime::MIN
        } else {
            NaiveTime::from_hms_opt(self.hour, self.minute, 0).ok_or_else(|| {
                crate::user_error!(
                    "時刻が正しくありません: {}:{:02}",
                    "Invalid time: {}:{:02}",
                    self.hour,
                    self.minute
                )
            })?
        };
        Ok(date.and_time(time))
    }
}

/// 予定の色。web のカラーピッカーの swatch (`COLOR_SWATCHES`) から選ぶので、web 側でもそのまま選択できる
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, poise::ChoiceParameter)]
pub enum Color {
    #[name = "赤"]
    Red,
    /// 旧 Bot と同じく既定は青
    #[default]
    #[name = "青"]
    Blue,
    #[name = "緑"]
    Green,
    #[name = "黄"]
    Yellow,
    #[name = "紫"]
    Purple,
    #[name = "水色"]
    LightBlue,
    #[name = "橙"]
    Orange,
    #[name = "ピンク"]
    Pink,
    #[name = "灰"]
    Gray,
    #[name = "黒"]
    Black,
}

impl Color {
    /// DB に保存する `#RRGGBB`
    pub fn hex(self) -> &'static str {
        match self {
            Self::Red => "#F44336",
            Self::Blue => "#2196F3",
            Self::Green => "#4CAF50",
            Self::Yellow => "#FFEB3B",
            Self::Purple => "#9C27B0",
            Self::LightBlue => "#03A9F4",
            Self::Orange => "#FF9800",
            Self::Pink => "#E91E63",
            Self::Gray => "#9E9E9E",
            Self::Black => "#212121",
        }
    }

    /// 埋め込みの色
    pub fn rgb(self) -> u32 {
        u32::from_str_radix(&self.hex()[1..], 16).expect("hex() is always #RRGGBB")
    }
}

/// 事前通知の選択肢 (旧 Bot と同じ 13 種類)
#[derive(Debug, Clone, Copy, PartialEq, Eq, poise::ChoiceParameter)]
pub enum NotifyBefore {
    #[name = "5分前"]
    Minutes5,
    #[name = "10分前"]
    Minutes10,
    #[name = "15分前"]
    Minutes15,
    #[name = "30分前"]
    Minutes30,
    #[name = "1時間前"]
    Hours1,
    #[name = "2時間前"]
    Hours2,
    #[name = "3時間前"]
    Hours3,
    #[name = "6時間前"]
    Hours6,
    #[name = "12時間前"]
    Hours12,
    #[name = "1日前"]
    Days1,
    #[name = "2日前"]
    Days2,
    #[name = "3日前"]
    Days3,
    #[name = "7日前"]
    Days7,
}

impl NotifyBefore {
    pub fn notification(self) -> Notification {
        let (num, unit) = match self {
            Self::Minutes5 => (5, NotificationUnit::Minutes),
            Self::Minutes10 => (10, NotificationUnit::Minutes),
            Self::Minutes15 => (15, NotificationUnit::Minutes),
            Self::Minutes30 => (30, NotificationUnit::Minutes),
            Self::Hours1 => (1, NotificationUnit::Hours),
            Self::Hours2 => (2, NotificationUnit::Hours),
            Self::Hours3 => (3, NotificationUnit::Hours),
            Self::Hours6 => (6, NotificationUnit::Hours),
            Self::Hours12 => (12, NotificationUnit::Hours),
            Self::Days1 => (1, NotificationUnit::Days),
            Self::Days2 => (2, NotificationUnit::Days),
            Self::Days3 => (3, NotificationUnit::Days),
            Self::Days7 => (7, NotificationUnit::Days),
        };
        Notification::new(num, unit)
    }
}

#[cfg(test)]
mod tests {
    use poise::ChoiceParameter as _;
    #[test]
    fn restricted_creation_guidance_is_fully_localized() {
        let BotError::User(message) = restricted_creation_error() else {
            panic!("user error expected")
        };
        assert!(message.ja.contains(checks::EDIT_PERMISSIONS_REQUIRED));
        let english = message.localized(crate::i18n::Locale::En);
        assert!(english.contains("Creating events is restricted"));
        assert!(english.contains(crate::messages::message(
            crate::i18n::Locale::En,
            checks::EDIT_PERMISSIONS_REQUIRED
        )));
        assert!(!english.contains(checks::EDIT_PERMISSIONS_REQUIRED));
    }

    #[test]
    fn quick_input_accepts_english_and_localizes_validation_errors() {
        let now = "2026-12-31T23:59:00".parse().unwrap();
        let event = quick_input(
            "タイトル".into(),
            "tomorrow",
            "23:30",
            Some(120),
            now,
            Locale::Ja,
        )
        .unwrap();
        assert_eq!(event.name, "タイトル");
        assert_eq!(event.end, "2027-01-02T01:30:00".parse().unwrap());
        let BotError::User(error) =
            quick_input("".into(), "today", "21:00", None, now, Locale::Ja).unwrap_err()
        else {
            panic!("入力エラー");
        };
        assert_eq!(
            error.localized(crate::i18n::Locale::En),
            "Enter an event title."
        );
    }

    use super::*;
    use crate::i18n::Locale;

    #[test]
    fn quick_resolves_dates_and_reuses_create_defaults() {
        let now = "2026-12-31T23:59:59".parse().unwrap();
        for (date, expected) in [
            ("今日", "2026-12-31T23:30:00"),
            ("明日", "2027-01-01T23:30:00"),
            ("2028-02-29", "2028-02-29T23:30:00"),
        ] {
            let value = quick_input(" 定例 ".into(), date, "23:30", None, now, Locale::Ja).unwrap();
            assert_eq!(value.start, expected.parse::<NaiveDateTime>().unwrap());
            assert_eq!(value.end, value.start + Duration::hours(1));
            assert_eq!(value.name, "定例");
            assert_eq!(value.color, Color::Blue);
            assert!(value.notifications.is_empty());
            assert!(!value.is_all_day);
        }
        for minutes in [1, 90, 10080] {
            let value = quick_input(
                "定例".into(),
                "今日",
                "00:00",
                Some(minutes),
                now,
                Locale::Ja,
            )
            .unwrap();
            assert_eq!((value.end - value.start).num_minutes(), minutes);
        }
    }

    /// 日付・時刻の書き方は `date_phrases` のテストで確かめる。ここでは予定の開始・終了への組み立てを見る
    #[test]
    fn quick_reads_date_phrases_late_times_and_ranges() {
        let now = "2027-01-01T12:00:00".parse().unwrap(); // 金曜
        for (date, time, duration, start, end) in [
            (
                "1/9(土)",
                "21:00〜25:00",
                None,
                "2027-01-09T21:00",
                "2027-01-10T01:00",
            ),
            (
                "来週の土曜",
                "21:00",
                None,
                "2027-01-09T21:00",
                "2027-01-09T22:00",
            ),
            (
                "1月9日",
                "25:00",
                None,
                "2027-01-10T01:00",
                "2027-01-10T02:00",
            ),
            (
                "12/31",
                "24:00",
                Some(30),
                "2028-01-01T00:00",
                "2028-01-01T00:30",
            ),
            (
                "1/9",
                "21時から23時",
                Some(120),
                "2027-01-09T21:00",
                "2027-01-09T23:00",
            ),
            ("今日", "9:00", None, "2027-01-01T09:00", "2027-01-01T10:00"),
        ] {
            let value = quick_input("定例".into(), date, time, duration, now, Locale::Ja).unwrap();
            let expected = |value: &str| format!("{value}:00").parse::<NaiveDateTime>().unwrap();
            assert_eq!(value.start, expected(start), "{date} {time}");
            assert_eq!(value.end, expected(end), "{date} {time}");
        }
        // 範囲と所要時間の食い違いは、どちらかに決めつけない
        assert_user_error(
            quick_input(
                "定例".into(),
                "1/9",
                "21:00〜23:00",
                Some(60),
                now,
                Locale::Ja,
            ),
            "120 分）と所要時間（60 分）が合っていません",
        );
        // 24:00 以降の開始で、使える年の範囲を出る
        assert_user_error(
            quick_input("定例".into(), "2099-12-31", "24:00", None, now, Locale::Ja),
            "日付",
        );
        // 英語の 1/9 は月日の順が決まらない
        let BotError::User(error) =
            quick_input("定例".into(), "1/9", "21:00", None, now, Locale::En).unwrap_err()
        else {
            panic!("入力エラー");
        };
        assert!(error.localized(Locale::En).contains("YYYY-MM-DD"));
    }

    #[test]
    fn quick_rejects_invalid_dates_times_durations_and_names() {
        let now = "2026-09-11T00:00:00".parse().unwrap();
        for date in [
            "昨日",
            "2026-02-29",
            "2026-2-03",
            "1969-12-31",
            "2100-01-01",
            "2026-13-01",
        ] {
            assert_user_error(
                quick_input("定例".into(), date, "21:00", None, now, Locale::Ja),
                "日付",
            );
        }
        for time in ["30:00", "21:60", "21:00:00", "夜", ""] {
            assert_user_error(
                quick_input("定例".into(), "今日", time, None, now, Locale::Ja),
                "時刻",
            );
        }
        for minutes in [i64::MIN, -1, 0, 10081, i64::MAX] {
            assert_user_error(
                quick_input(
                    "定例".into(),
                    "今日",
                    "21:00",
                    Some(minutes),
                    now,
                    Locale::Ja,
                ),
                "所要時間",
            );
        }
        for name in [" ".into(), "あ".repeat(33)] {
            assert_user_error(
                quick_input(name, "今日", "21:00", None, now, Locale::Ja),
                "名称",
            );
        }
        assert_user_error(
            quick_input("定例".into(), "2099-12-31", "23:30", None, now, Locale::Ja),
            "日付",
        );
    }

    fn input() -> EventInput {
        EventInput {
            name: "定例".to_owned(),
            description: Some("  説明  ".to_owned()),
            location: Some("  会議室 A  ".to_owned()),
            start: DateTimeInput::new(2026, 8, 23, 10, 0),
            end: DateTimeInput::new(2026, 8, 23, 11, 30),
            is_all_day: false,
            color: Color::Red,
            notifications: vec![NotifyBefore::Minutes30, NotifyBefore::Days1],
        }
    }

    fn assert_user_error(result: Result<ValidatedEvent, BotError>, contains: &str) {
        match result {
            Err(BotError::User(message)) => {
                assert!(message.ja.contains(contains), "{message}")
            }
            other => panic!("expected user error, got {other:?}"),
        }
    }

    #[test]
    fn validates_and_normalizes_input() {
        let v = input().validate().unwrap();
        assert_eq!(v.name, "定例");
        assert_eq!(v.description.as_deref(), Some("説明"));
        assert_eq!(v.location.as_deref(), Some("会議室 A"));
        assert_eq!(v.start, "2026-08-23T10:00:00".parse().unwrap());
        assert_eq!(v.end, "2026-08-23T11:30:00".parse().unwrap());
        assert_eq!(
            v.notifications,
            vec![
                Notification::new(30, NotificationUnit::Minutes),
                Notification::new(1, NotificationUnit::Days),
            ]
        );
    }

    #[test]
    fn all_day_uses_midnight_and_ignores_time() {
        let mut i = input();
        i.is_all_day = true;
        i.end = DateTimeInput::new(2026, 8, 25, 0, 0);
        let v = i.validate().unwrap();
        assert_eq!(v.start, "2026-08-23T00:00:00".parse().unwrap());
        assert_eq!(v.end, "2026-08-25T00:00:00".parse().unwrap());
    }

    #[test]
    fn all_day_single_day_has_same_start_and_end() {
        let mut i = input();
        i.is_all_day = true;
        // 時刻上は終了が開始より前でも、終日なら同じ日として通る
        i.end = DateTimeInput::new(2026, 8, 23, 9, 0);
        let v = i.validate().unwrap();
        assert_eq!(v.start, v.end);
    }

    #[test]
    fn rejects_blank_name_and_too_long_fields() {
        let mut i = input();
        i.name = "   ".to_owned();
        assert_user_error(i.validate(), "名称");

        let mut i = input();
        i.name = "あ".repeat(NAME_MAX_CHARS + 1);
        assert_user_error(i.validate(), "32 文字");

        let mut i = input();
        i.name = "あ".repeat(NAME_MAX_CHARS);
        assert!(i.validate().is_ok());

        let mut i = input();
        i.description = Some("あ".repeat(DESCRIPTION_MAX_CHARS + 1));
        assert_user_error(i.validate(), "1000 文字");
    }

    #[test]
    fn empty_description_becomes_none() {
        let mut i = input();
        i.description = Some("   ".to_owned());
        assert_eq!(i.validate().unwrap().description, None);
    }

    #[test]
    fn validates_location() {
        let mut i = input();
        i.location = Some("😀".repeat(LOCATION_MAX_CHARS));
        assert!(i.clone().validate().is_ok());
        i.location = Some("😀".repeat(LOCATION_MAX_CHARS + 1));
        assert_user_error(i.validate(), "200 文字");

        let mut i = input();
        i.location = Some("javascript:alert(1)".into());
        assert_user_error(i.validate(), "http");

        for location in ["Room: A", "Zoom: 定例会"] {
            let mut i = input();
            i.location = Some(location.into());
            assert!(i.validate().is_ok(), "{location}");
        }
    }

    #[test]
    fn rejects_invalid_dates_and_times() {
        let mut i = input();
        i.start = DateTimeInput::new(2026, 2, 30, 10, 0);
        assert_user_error(i.validate(), "日付が正しくありません: 2026/2/30");

        let mut i = input();
        i.start = DateTimeInput::new(2100, 1, 1, 10, 0);
        assert_user_error(i.validate(), "日付が正しくありません");

        let mut i = input();
        i.end = DateTimeInput::new(2026, 8, 23, 24, 0);
        assert_user_error(i.validate(), "時刻が正しくありません: 24:00");

        // うるう年は通る
        let mut i = input();
        i.start = DateTimeInput::new(2028, 2, 29, 0, 0);
        i.end = DateTimeInput::new(2028, 2, 29, 0, 0);
        assert!(i.validate().is_ok());
    }

    #[test]
    fn rejects_end_before_start_but_allows_same_time() {
        let mut i = input();
        i.end = DateTimeInput::new(2026, 8, 23, 9, 59);
        assert_user_error(i.validate(), "終了日時が開始日時より前");

        let mut i = input();
        i.end = i.start;
        assert!(i.validate().is_ok());
    }

    #[test]
    fn deduplicates_notifications() {
        let mut i = input();
        i.notifications = vec![
            NotifyBefore::Hours1,
            NotifyBefore::Minutes5,
            NotifyBefore::Hours1,
        ];
        assert_eq!(
            i.validate().unwrap().notifications,
            vec![
                Notification::new(1, NotificationUnit::Hours),
                Notification::new(5, NotificationUnit::Minutes),
            ]
        );
    }

    #[test]
    fn colors_are_hex_and_default_is_blue() {
        for color in Color::list() {
            let color = Color::from_name(&color.name).unwrap();
            let hex = color.hex();
            assert_eq!(hex.len(), 7, "{hex}");
            assert!(hex.starts_with('#'));
            assert!(hex[1..].chars().all(|c| c.is_ascii_hexdigit()), "{hex}");
        }
        assert_eq!(Color::default(), Color::Blue);
        assert_eq!(Color::Blue.rgb(), 0x2196F3);
    }

    #[test]
    fn notify_choice_names_match_their_notification() {
        // 選択肢の表示名 ("30分前") と保存される通知の表示 (`Notification: Display`) が一致する
        for choice in NotifyBefore::list() {
            let notify = NotifyBefore::from_name(&choice.name).unwrap();
            assert_eq!(notify.notification().to_string(), choice.name);
        }
    }
}
