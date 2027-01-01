use poise::serenity_prelude::{self as serenity, ChannelId, ChannelType, Permissions};

use crate::{
    checks,
    data::Context,
    error::BotError,
    models::{event_settings, guild_config},
};

/// 現在の通知設定とBotの投稿権限を確認します（本人にだけ表示）
#[poise::command(
    slash_command,
    guild_only,
    ephemeral,
    check = "crate::checks::require_manage_permissions"
)]
pub async fn settings(ctx: Context<'_>) -> Result<(), BotError> {
    let Some(guild_id) = ctx.guild_id() else {
        return Err(crate::user_error!(
            "このコマンドはサーバー内でのみ実行できます",
            "This command can only be used in a server."
        ));
    };
    ctx.defer_ephemeral().await?;
    let id = guild_id.to_string();
    let (destination, config) = tokio::join!(
        event_settings::get(&ctx.data().pool, &id),
        guild_config::get(&ctx.data().pool, &id)
    );
    let diagnosis = match &destination {
        Ok(None) => Diagnosis::Unset,
        Ok(Some(saved)) => diagnose_saved(ctx, &saved.channel_id).await,
        Err(_) => Diagnosis::Failed,
    };
    // 日程調整専用の投稿先 (#478)。無ければ通知先と同じなので、上の診断で足りる
    let poll_diagnosis = match config
        .as_ref()
        .ok()
        .and_then(|c| c.poll_channel_id.as_ref())
    {
        Some(id) => diagnose_saved(ctx, id).await,
        None => Diagnosis::Unset,
    };
    if let Err(error) = &destination {
        tracing::warn!(%error, "failed to read notification destination");
    }
    if let Err(error) = &config {
        tracing::warn!(%error, "failed to read notification configuration");
    }
    ctx.send(
        poise::CreateReply::default()
            .content(render_localized(
                crate::i18n::user_locale(ctx),
                destination.as_ref().ok().and_then(|v| v.as_ref()),
                config.as_ref().ok(),
                diagnosis,
                poll_diagnosis,
            ))
            .allowed_mentions(serenity::CreateAllowedMentions::new())
            .ephemeral(true),
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Diagnosis {
    Unset,
    Invalid,
    Deleted,
    Inaccessible,
    Failed,
    Checked(checks::ChannelPermissions),
}

fn channel_error(code: Option<isize>) -> Diagnosis {
    match code {
        Some(10003) => Diagnosis::Deleted,
        Some(checks::MISSING_ACCESS | 50013) => Diagnosis::Inaccessible,
        _ => Diagnosis::Failed,
    }
}

/// 保存済みの ID (制約のない TEXT) を診断する。ID として読めなければ `Invalid`
async fn diagnose_saved(ctx: Context<'_>, channel_id: &str) -> Diagnosis {
    match channel_id.parse::<u64>() {
        Ok(id) if id != 0 => diagnose(ctx, ChannelId::new(id)).await,
        _ => Diagnosis::Invalid,
    }
}

async fn diagnose(ctx: Context<'_>, channel_id: ChannelId) -> Diagnosis {
    // 削除・権限変更直後も診断できるよう、キャッシュを使わず現在の情報を取得する。
    let channel = match ctx.http().get_channel(channel_id).await {
        Ok(serenity::Channel::Guild(channel)) if Some(channel.guild_id) == ctx.guild_id() => {
            channel
        }
        Ok(_) => return Diagnosis::Invalid,
        Err(error) => {
            tracing::warn!(%error, "failed to fetch notification channel for diagnosis");
            return channel_error(checks::discord_error_code(&error));
        }
    };
    let is_thread = matches!(
        channel.kind,
        ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::NewsThread
    );
    let guild_id = channel.guild_id;
    let bot_id = ctx.cache().current_user().id;
    let result: Result<_, serenity::Error> = async {
        let target = if is_thread {
            let Some(parent_id) = channel.parent_id else {
                return Ok(None);
            };
            let serenity::Channel::Guild(parent) = ctx.http().get_channel(parent_id).await? else {
                return Ok(None);
            };
            if parent.guild_id != guild_id {
                return Ok(None);
            }
            parent
        } else {
            channel
        };
        let guild = ctx.http().get_guild(guild_id).await?;
        let member = ctx.http().get_member(guild_id, bot_id).await?;
        Ok(Some(checks::ChannelPermissions {
            permissions: guild.user_permissions_in(&target, &member),
            is_thread,
        }))
    }
    .await;
    match result {
        Ok(Some(permissions)) => Diagnosis::Checked(permissions),
        Ok(None) => Diagnosis::Failed,
        Err(error) => {
            // 親チャンネルやメンバーの取得失敗を、通知先の削除と取り違えない。
            tracing::warn!(%error, "failed to fetch notification permissions for diagnosis");
            Diagnosis::Failed
        }
    }
}

fn describe_channel(locale: crate::i18n::Locale, channel_id: &str) -> String {
    match channel_id.parse::<u64>() {
        Ok(id) if id != 0 => format!("<#{id}>（ID: {id}）"),
        _ => crate::messages::message(locale, "保存されたチャンネル ID が不正です").into(),
    }
}

fn describe_missing(locale: crate::i18n::Locale, missing: Permissions) -> String {
    crate::tr!(
        locale,
        "不足する権限: {}。Bot のロールまたはチャンネルの権限設定を変更してください。",
        "Missing permissions: {}. Update the bot role or channel permissions.",
        checks::describe_permissions_localized(missing, locale)
    )
}

/// 日程調整の投稿先 (#478)。別に設定しているときだけ、投稿できるかも 1 行添える
fn render_poll_channel(
    locale: crate::i18n::Locale,
    config: Option<&guild_config::GuildConfig>,
    diagnosis: Diagnosis,
) -> String {
    let destination = match config.map(|config| config.poll_channel_id.as_deref()) {
        None => locale.text("取得失敗", "unavailable").to_owned(),
        Some(None) => locale
            .text("通知先と同じ", "Same as the notification channel")
            .to_owned(),
        Some(Some(id)) => {
            let status: String = match diagnosis {
                Diagnosis::Checked(bot) => {
                    let missing = checks::notification_permissions(bot.is_thread) - bot.permissions;
                    if missing.is_empty() {
                        crate::messages::message(locale, "投稿に必要な権限は揃っています。").into()
                    } else {
                        describe_missing(locale, missing)
                    }
                }
                Diagnosis::Failed => crate::messages::message(locale, "取得失敗のため投稿権限を確認できません。時間をおいて `/settings` を再実行してください。").into(),
                Diagnosis::Unset | Diagnosis::Invalid | Diagnosis::Deleted | Diagnosis::Inaccessible => locale
                    .text(
                        "投稿先を確認できません。チャンネルの存在と Bot の権限を確認し、必要なら Web のサーバー設定で選び直してください。",
                        "Could not verify this channel. Check that it exists and the bot can access it, or choose another one in the server settings on the website.",
                    )
                    .into(),
            };
            format!("{}\n{status}", describe_channel(locale, id))
        }
    };
    crate::tr!(
        locale,
        "日程調整の投稿先: {destination}",
        "Scheduling poll channel: {destination}"
    )
}

fn render_localized(
    locale: crate::i18n::Locale,
    destination: Option<&event_settings::EventSettings>,
    config: Option<&guild_config::GuildConfig>,
    diagnosis: Diagnosis,
    poll_diagnosis: Diagnosis,
) -> String {
    let channel = match destination {
        Some(saved) => describe_channel(locale, &saved.channel_id),
        None if diagnosis == Diagnosis::Unset => crate::messages::message(locale, "未設定").into(),
        None => {
            crate::messages::message(locale, "取得失敗（未設定かどうかも確認できません）").into()
        }
    };
    let settings = match config {
        Some(config) => crate::tr!(locale, "開始時刻の通知: {}\n終日予定の通知時刻: {} (JST)\n既定の事前通知: {}", "Start notifications: {}\nReminder time for all-day events: {} (JST)\nDefault reminders: {}",
            if config.notify_at_start { crate::messages::message(locale, "有効") } else { crate::messages::message(locale, "無効") },
            config.all_day_notification_time.format("%H:%M"),
            if config.default_notifications.is_empty() {
                crate::messages::message(locale, "なし").into()
            } else {
                config.default_notifications.iter().map(|n| n.localized(locale)).collect::<Vec<_>>().join(locale.text("、", ", "))
            }
        ),
        None => crate::messages::message(locale, "開始時刻の通知: 取得失敗\n終日予定の通知時刻: 取得失敗\n既定の事前通知: 取得失敗\n時間をおいて `/settings` を再実行してください。").into(),
    };
    let status = match diagnosis {
        Diagnosis::Unset => crate::messages::message(locale, "通知先が未設定です。`/init` または Web のサーバー設定で通知先を設定してください。").into(),
        Diagnosis::Invalid => crate::messages::message(locale, "保存された通知先をこのサーバーのチャンネルとして確認できません。`/init` または Web のサーバー設定で再設定してください。").into(),
        Diagnosis::Deleted => crate::messages::message(locale, "Discord が「不明なチャンネル」を返しました。通知先は削除された可能性があります。`/init` または Web のサーバー設定で通知先を再設定してください。").into(),
        Diagnosis::Inaccessible => crate::messages::message(locale, "Bot から通知先を参照できません。チャンネルの存在と Bot のロール・チャンネルの権限設定を確認し、必要なら `/init` で通知先を再設定してください。投稿権限は確認できていません。").into(),
        Diagnosis::Failed => crate::messages::message(locale, "取得失敗のため投稿権限を確認できません。時間をおいて `/settings` を再実行してください。").into(),
        Diagnosis::Checked(bot) => {
            let required = checks::notification_permissions(bot.is_thread);
            let missing = required - bot.permissions;
            let details = [Permissions::VIEW_CHANNEL, if bot.is_thread { Permissions::SEND_MESSAGES_IN_THREADS } else { Permissions::SEND_MESSAGES }, Permissions::EMBED_LINKS]
                .into_iter().map(|permission| format!("{}: {}", checks::describe_permissions_localized(permission, locale), if bot.permissions.contains(permission) { crate::messages::message(locale, "あり") } else { crate::messages::message(locale, "なし") })).collect::<Vec<_>>().join("\n");
            let result = if missing.is_empty() {
                crate::messages::message(locale, "投稿に必要な権限は揃っています。").into()
            } else {
                describe_missing(locale, missing)
            };
            format!("{details}\n{result}")
        }
    };
    let poll = render_poll_channel(locale, config, poll_diagnosis);
    crate::tr!(
        locale,
        "通知設定の確認\n通知先: {channel}\n{settings}\n\n{status}\n\n{poll}\n\n既定の事前通知は Web で予定を新規作成するときの初期値です。既存の予定や Bot の `/create`・`/quick` には自動適用されません。\nこの診断は設定・権限を変更せず、テスト投稿もしません。権限の確認結果は通知配信全体の正常性を保証しません。予定ごとの通知設定や Bot の稼働状況、スレッドの参加・アーカイブ状態なども確認してください。",
        "Notification settings\nChannel: {channel}\n{settings}\n\n{status}\n\n{poll}\n\nDefault reminders are initial values for new events created on the website. They do not apply automatically to existing events or `/create` and `/quick`.\nThis check does not change settings or permissions or send a test message. Permissions do not guarantee successful notification delivery. Also check event reminders, whether the bot is running, and thread membership and archive status."
    )
}

#[cfg(test)]
fn render(
    destination: Option<&event_settings::EventSettings>,
    config: Option<&guild_config::GuildConfig>,
    diagnosis: Diagnosis,
) -> String {
    render_localized(
        crate::i18n::Locale::Ja,
        destination,
        config,
        diagnosis,
        Diagnosis::Unset,
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_diagnosis_preserves_private_permission_guidance() {
        let text = render_localized(
            crate::i18n::Locale::En,
            Some(&saved()),
            Some(&Default::default()),
            Diagnosis::Checked(checks::ChannelPermissions {
                permissions: Permissions::VIEW_CHANNEL,
                is_thread: false,
            }),
            Diagnosis::Unset,
        );
        assert!(text.contains("Notification settings"));
        assert!(text.contains("Reminder time for all-day events: 00:00 (JST)"));
        assert!(text.contains("Scheduling poll channel: Same as the notification channel"));
        assert!(text.contains("Send Messages"));
        assert!(text.contains("1 day before"));
        assert!(text.contains("do not guarantee"));
        assert!(!text.contains("通知"));
    }

    fn saved() -> event_settings::EventSettings {
        event_settings::EventSettings {
            guild_id: "123".into(),
            channel_id: "123456789012345678".into(),
        }
    }

    #[test]
    fn unset_shows_defaults_and_setup_action() {
        let text = render(
            None,
            Some(&guild_config::GuildConfig::default()),
            Diagnosis::Unset,
        );
        assert!(text.contains("通知先: 未設定"));
        assert!(text.contains("開始時刻の通知: 有効"));
        assert!(text.contains("終日予定の通知時刻: 00:00 (JST)"));
        assert!(text.contains("1日前、1時間前"));
        assert!(text.contains("`/init`"));
    }

    #[test]
    fn missing_permissions_and_saved_values_are_shown() {
        let config = guild_config::GuildConfig {
            notify_at_start: false,
            all_day_notification_time: "09:00:00".parse().unwrap(),
            default_notifications: vec![],
            ..Default::default()
        };
        let text = render(
            Some(&saved()),
            Some(&config),
            Diagnosis::Checked(checks::ChannelPermissions {
                permissions: Permissions::VIEW_CHANNEL,
                is_thread: false,
            }),
        );
        assert!(text.contains("123456789012345678"));
        assert!(text.contains("開始時刻の通知: 無効"));
        assert!(text.contains("終日予定の通知時刻: 09:00 (JST)"));
        assert!(text.contains("既定の事前通知: なし"));
        assert!(text.contains("不足する権限: 「メッセージを送信」「埋め込みリンク」"));
        assert!(text.contains("権限設定を変更"));
        assert!(!text.contains("権限は揃っています"));
    }

    #[test]
    fn permissions_do_not_guarantee_delivery_and_threads_use_thread_permission() {
        for is_thread in [false, true] {
            let text = render(
                Some(&saved()),
                Some(&Default::default()),
                Diagnosis::Checked(checks::ChannelPermissions {
                    permissions: checks::notification_permissions(is_thread),
                    is_thread,
                }),
            );
            assert!(text.contains("投稿に必要な権限は揃っています"));
            assert!(text.contains("通知配信全体の正常性を保証しません"));
            assert!(text.contains("テスト投稿もしません"));
            if is_thread {
                assert!(text.contains("「スレッドでメッセージを送信」: あり"));
            }
        }
    }

    #[test]
    fn failures_are_distinguished_and_never_report_success() {
        for (diagnosis, expected) in [
            (Diagnosis::Deleted, "削除された可能性"),
            (Diagnosis::Inaccessible, "参照できません"),
            (Diagnosis::Failed, "取得失敗"),
            (Diagnosis::Invalid, "確認できません"),
        ] {
            let text = render(Some(&saved()), None, diagnosis);
            assert!(text.contains(expected));
            assert!(text.contains("開始時刻の通知: 取得失敗"));
            assert!(!text.contains("権限は揃っています"));
        }
        assert!(render(None, None, Diagnosis::Failed).contains("未設定かどうかも確認できません"));
        assert_eq!(channel_error(Some(10003)), Diagnosis::Deleted);
        assert_eq!(channel_error(Some(50001)), Diagnosis::Inaccessible);
        assert_eq!(channel_error(Some(50013)), Diagnosis::Inaccessible);
        assert_eq!(channel_error(Some(0)), Diagnosis::Failed);
        assert_eq!(channel_error(None), Diagnosis::Failed);
    }

    #[test]
    fn separate_poll_channel_is_shown_with_its_own_permissions() {
        let ja = crate::i18n::Locale::Ja;
        let config = guild_config::GuildConfig {
            poll_channel_id: Some("234567890123456789".into()),
            ..Default::default()
        };
        let checked = |permissions| {
            Diagnosis::Checked(checks::ChannelPermissions {
                permissions,
                is_thread: false,
            })
        };
        let text = render_poll_channel(
            ja,
            Some(&config),
            checked(checks::notification_permissions(false)),
        );
        assert!(text.contains("日程調整の投稿先: <#234567890123456789>"));
        assert!(text.contains("権限は揃っています"));
        let text = render_poll_channel(ja, Some(&config), checked(Permissions::VIEW_CHANNEL));
        assert!(text.contains("不足する権限: 「メッセージを送信」「埋め込みリンク」"));
        for diagnosis in [
            Diagnosis::Deleted,
            Diagnosis::Inaccessible,
            Diagnosis::Invalid,
        ] {
            let text = render_poll_channel(ja, Some(&config), diagnosis);
            assert!(text.contains("選び直してください"));
        }
        // 別に設定していなければ通知先と同じ。取得に失敗したときは断定しない
        let same = render_poll_channel(ja, Some(&Default::default()), Diagnosis::Unset);
        assert_eq!(same, "日程調整の投稿先: 通知先と同じ");
        let failed = render_poll_channel(ja, None, Diagnosis::Unset);
        assert_eq!(failed, "日程調整の投稿先: 取得失敗");
    }

    #[test]
    fn command_is_private_guild_only_and_has_permission_check() {
        let command = settings();
        assert!(command.guild_only);
        assert!(command.ephemeral);
        assert_eq!(command.checks.len(), 1);
    }
}
