//! 予定を作った直後に、通知先のチャンネルが未設定なら本人だけに知らせる案内 (#540)。
//!
//! 管理権限のある人にはチャンネルを選ぶメニューを付け、その場で `/init` と同じ確認をして保存する。
//! 予定はもう保存できているので、ここでの失敗はログに残すだけにする
//! (エラーを返すと、利用者が失敗したと思って同じ予定を作り直してしまう)。

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use poise::serenity_prelude::{
    self as serenity, ChannelType, ComponentInteractionDataKind, CreateActionRow, CreateSelectMenu,
    CreateSelectMenuKind, GuildId, UserId,
};
use sqlx::PgPool;

use crate::{
    checks,
    commands::init,
    data::Context,
    error::BotError,
    i18n::Locale,
    models::event_settings::{self, EventSettings},
};

/// 同じサーバーで同じ人に案内を出す間隔。通知先をあえて設定していないサーバーで、予定を作るたびに出さない
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// メニューを操作できる時間 (選び直しも含む)。「予定にする」は入力 5 分と確認 2 分の後に案内を出すので、
/// 元の interaction の有効期間 (15 分) に収まる長さにする
const MENU_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// 案内を出した記録。Bot を再起動すると忘れるが、案内が 1 回多く出るだけなので DB には残さない
static SHOWN: NoticeLog = NoticeLog::new();

struct NoticeLog(Mutex<BTreeMap<(GuildId, UserId), Instant>>);

impl NoticeLog {
    const fn new() -> Self {
        Self(Mutex::new(BTreeMap::new()))
    }

    /// 案内を出してよければ記録して `true` を返す。間隔を過ぎた記録はここで捨てる
    fn claim(&self, guild_id: GuildId, user_id: UserId, now: Instant) -> bool {
        let mut shown = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        shown.retain(|_, at| now.saturating_duration_since(*at) < INTERVAL);
        if shown.contains_key(&(guild_id, user_id)) {
            return false;
        }
        shown.insert((guild_id, user_id), now);
        true
    }

    /// 案内を送れなかったときに記録を取り消す
    fn release(&self, guild_id: GuildId, user_id: UserId) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&(guild_id, user_id));
    }
}

/// 通知先が未設定なら案内を出し、メニューの操作が終わるまで待つ。作成結果を返した後に呼ぶ
pub(super) async fn show_if_unset(ctx: Context<'_>) {
    if let Err(error) = try_show(ctx).await {
        tracing::warn!(%error, guild_id = ?ctx.guild_id(), "failed to show the notification channel notice");
    }
}

async fn try_show(ctx: Context<'_>) -> Result<(), BotError> {
    let Some(guild_id) = ctx.guild_id() else {
        return Ok(());
    };
    let user_id = ctx.author().id;
    if !should_show(&ctx.data().pool, &SHOWN, guild_id, user_id, Instant::now()).await? {
        return Ok(());
    }
    // 権限が分からないときは、メニューの無い案内にする
    let can_manage = checks::author_can_manage_server(ctx)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "could not determine the author's permissions for the notice");
            false
        });
    let locale = crate::i18n::user_locale(ctx);
    let components = if can_manage {
        vec![channel_menu(locale, menu_id(ctx, 0))]
    } else {
        vec![]
    };
    let reply = match ctx
        .send(
            poise::CreateReply::default()
                .content(notice_text(locale, can_manage))
                .components(components)
                .ephemeral(true),
        )
        .await
    {
        Ok(reply) => reply,
        Err(error) => {
            SHOWN.release(guild_id, user_id);
            return Err(error.into());
        }
    };
    if !can_manage {
        return Ok(());
    }

    let text = choose_channel(ctx, guild_id, &reply, locale)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, guild_id = guild_id.get(), "failed to set the notification channel from the notice");
            locale
                .text(
                    "通知先を設定できませんでした。時間をおいて `/init` を実行してください。",
                    "Could not set the notification channel. Please run `/init` later.",
                )
                .to_owned()
        });
    reply
        .edit(
            ctx,
            poise::CreateReply::default()
                .content(text)
                .components(vec![]),
        )
        .await?;
    Ok(())
}

/// 通知先が未設定で、最近この人に案内を出していないか。`true` を返したら案内を出した扱いにする
async fn should_show(
    pool: &PgPool,
    log: &NoticeLog,
    guild_id: GuildId,
    user_id: UserId,
    now: Instant,
) -> sqlx::Result<bool> {
    let unset = event_settings::get(pool, &guild_id.to_string())
        .await?
        .is_none();
    Ok(unset && log.claim(guild_id, user_id, now))
}

/// メニューで選ばれたチャンネルを保存し、最後に表示する文を返す。
/// Bot が投稿できないチャンネルなら、足りない権限を示して選び直してもらう
async fn choose_channel(
    ctx: Context<'_>,
    guild_id: GuildId,
    reply: &poise::ReplyHandle<'_>,
    locale: Locale,
) -> Result<String, BotError> {
    let message_id = reply.message().await?.id;
    let deadline = Instant::now() + MENU_TIMEOUT;
    for attempt in 1.. {
        let press = serenity::ComponentInteractionCollector::new(ctx.serenity_context())
            .author_id(ctx.author().id)
            .channel_id(ctx.channel_id())
            .message_id(message_id)
            .timeout(deadline.saturating_duration_since(Instant::now()))
            .await;
        let Some(press) = press else {
            break;
        };
        press.defer(ctx.http()).await?;
        let ComponentInteractionDataKind::ChannelSelect { values } = &press.data.kind else {
            continue;
        };
        let Some(&channel_id) = values.first() else {
            continue;
        };

        // 案内を出してから権限を外されていることがあるので、操作した時点のメンバー情報で確かめ直す
        let can_manage = match &press.member {
            Some(member) => {
                checks::can_manage_server(checks::member_permissions(ctx, member).await?)
            }
            None => false,
        };
        if !can_manage {
            return Ok(locale
                .text(
                    "通知先を設定する権限がありません。管理者に `/init` か Web のサーバー設定で設定してもらってください。",
                    "You no longer have permission to set the notification channel. Ask an administrator to run `/init` or use the server settings on the website.",
                )
                .to_owned());
        }
        match checks::ensure_can_post_notifications(ctx, channel_id).await {
            Ok(()) => {}
            Err(BotError::User(message)) => {
                // メニューの ID を変えて選択を空に戻し、権限を直した後に同じチャンネルも選べるようにする
                reply
                    .edit(
                        ctx,
                        poise::CreateReply::default()
                            .content(message.localized(locale))
                            .components(vec![channel_menu(locale, menu_id(ctx, attempt))]),
                    )
                    .await?;
                continue;
            }
            Err(error) => return Err(error),
        }

        let channel = channel_id.to_string();
        let existing =
            event_settings::set_if_unset(&ctx.data().pool, &guild_id.to_string(), &channel).await?;
        return Ok(match existing {
            // 案内を出した後に、ほかの人が設定していた。その設定を黙って書き換えない
            Some(existing) => already_set_message(locale, &existing),
            None => {
                tracing::info!(
                    guild_id = guild_id.get(),
                    channel_id = channel_id.get(),
                    user_id = ctx.author().id.get(),
                    "notification channel set from the event creation notice"
                );
                init::enabled_message(locale, channel_id)
            }
        });
    }
    Ok(timeout_message(&ctx.data().pool, guild_id, locale).await?)
}

/// メニューの時間切れで表示する文。待っている間に `/init` や Web で設定されていることがあるので読み直す
async fn timeout_message(pool: &PgPool, guild_id: GuildId, locale: Locale) -> sqlx::Result<String> {
    Ok(
        match event_settings::get(pool, &guild_id.to_string()).await? {
            Some(existing) => already_set_message(locale, &existing),
            None => locale
                .text(
                    "通知先は未設定のままです。設定するときは `/init` か Web のサーバー設定を使ってください。",
                    "The notification channel is still not set. Use `/init` or the server settings on the website to set it.",
                )
                .to_owned(),
        },
    )
}

fn already_set_message(locale: Locale, existing: &EventSettings) -> String {
    crate::tr!(
        locale,
        "通知先は、すでに <#{}> に設定されています。変更するときは `/init` を使ってください。",
        "The notification channel is already set to <#{}>. Use `/init` to change it.",
        existing.channel_id
    )
}

/// 端末へのプッシュ通知は通知先が無くても届くので、「通知がまったく届かない」とは書かない
fn notice_text(locale: Locale, can_manage: bool) -> &'static str {
    if can_manage {
        locale.text(
            "このサーバーは通知先のチャンネルが未設定のため、予定の通知がチャンネルに投稿されません。\n通知を投稿するチャンネルを下から選んでください（5 分以内）。あとから `/init` でも設定できます。",
            "This server has no notification channel, so event reminders will not be posted to a channel.\nChoose a channel for reminders below (within 5 minutes), or run `/init` later.",
        )
    } else {
        locale.text(
            "このサーバーは通知先のチャンネルが未設定のため、予定の通知がチャンネルに投稿されません。\n必要なら、管理者に `/init` か Web のサーバー設定で設定してもらってください。",
            "This server has no notification channel, so event reminders will not be posted to a channel.\nIf you need them, ask an administrator to run `/init` or use the server settings on the website.",
        )
    }
}

fn menu_id(ctx: Context<'_>, attempt: u32) -> String {
    format!("{}:notification-channel:{attempt}", ctx.id())
}

/// 選べるチャンネルの種類は `/init` の `channel` と同じ
fn channel_menu(locale: Locale, custom_id: String) -> CreateActionRow {
    CreateActionRow::SelectMenu(
        CreateSelectMenu::new(
            custom_id,
            CreateSelectMenuKind::Channel {
                channel_types: Some(vec![ChannelType::Text, ChannelType::News]),
                default_channels: None,
            },
        )
        .placeholder(locale.text("通知先のチャンネルを選ぶ", "Choose a notification channel")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const GUILD: GuildId = GuildId::new(1);
    const USER: UserId = UserId::new(2);

    #[test]
    fn notice_is_shown_once_per_interval_for_each_member_and_server() {
        let log = NoticeLog::new();
        let now = Instant::now();
        assert!(log.claim(GUILD, USER, now));
        assert!(!log.claim(GUILD, USER, now));
        assert!(!log.claim(GUILD, USER, now + INTERVAL - Duration::from_secs(1)));
        // 別の人・別のサーバーには出す
        assert!(log.claim(GUILD, UserId::new(3), now));
        assert!(log.claim(GuildId::new(4), USER, now));
        // 間隔を過ぎたらまた出し、古い記録は残さない
        assert!(log.claim(GUILD, USER, now + INTERVAL));
        assert_eq!(log.0.lock().unwrap().len(), 1);
        // 送れなかったときは、次の作成でもう一度出せる
        log.release(GUILD, USER);
        assert!(log.claim(GUILD, USER, now + INTERVAL));
    }

    #[sqlx::test(migrations = "../api/migrations")]
    async fn notice_is_shown_only_while_the_channel_is_unset(pool: PgPool) {
        let log = NoticeLog::new();
        let now = Instant::now();
        let show = async |user| {
            should_show(&pool, &log, GUILD, UserId::new(user), now)
                .await
                .unwrap()
        };
        assert!(show(2).await);
        assert!(!show(2).await);
        // 別のサーバーの設定には影響されない
        event_settings::set(&pool, "9", "100").await.unwrap();
        assert!(show(3).await);
        event_settings::set(&pool, &GUILD.to_string(), "100")
            .await
            .unwrap();
        assert!(!show(4).await);
        // 設定済みのときは、案内を出した扱いにしない
        assert!(log.claim(GUILD, UserId::new(4), now));
    }

    #[sqlx::test(migrations = "../api/migrations")]
    async fn timeout_message_reflects_a_channel_set_while_waiting(pool: PgPool) {
        let unset = timeout_message(&pool, GUILD, Locale::Ja).await.unwrap();
        assert!(unset.contains("未設定のまま"));
        event_settings::set(&pool, &GUILD.to_string(), "100")
            .await
            .unwrap();
        for locale in [Locale::Ja, Locale::En] {
            let set = timeout_message(&pool, GUILD, locale).await.unwrap();
            assert!(set.contains("<#100>"));
        }
    }

    #[test]
    fn texts_fit_the_permission_and_language() {
        for locale in [Locale::Ja, Locale::En] {
            let manager = notice_text(locale, true);
            let member = notice_text(locale, false);
            assert_ne!(manager, member);
            for text in [manager, member] {
                assert!(text.contains("`/init`"));
                assert_eq!(text.is_ascii(), locale == Locale::En);
            }
        }
        assert!(notice_text(Locale::Ja, true).contains("5 分以内"));
        assert!(notice_text(Locale::En, true).contains("within 5 minutes"));
        assert_eq!(MENU_TIMEOUT.as_secs(), 5 * 60);
    }

    #[test]
    fn menu_offers_the_same_channel_types_as_init() {
        let json =
            serde_json::to_value(channel_menu(Locale::En, "1:notification-channel:0".into()))
                .unwrap();
        let menu = &json["components"][0];
        assert_eq!(menu["type"], 8); // チャンネルの選択メニュー
        assert_eq!(menu["custom_id"], "1:notification-channel:0");
        assert_eq!(menu["placeholder"], "Choose a notification channel");
        let init = crate::commands::init::init();
        let option =
            serde_json::to_value(init.parameters[0].create_as_slash_command_option()).unwrap();
        assert_eq!(menu["channel_types"], option["channel_types"]);
    }
}
