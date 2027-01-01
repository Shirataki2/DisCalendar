use poise::serenity_prelude::ChannelId;

use crate::{checks, data::Context, error::BotError, models::event_settings};

/// このBotの通知の送信先チャンネルを設定します
///
/// 予定の開始時刻 (と事前通知) にこのチャンネルへ投稿する。
/// 「管理者」「サーバー管理」「メッセージの管理」「ロールの管理」のいずれかの権限が必要
#[poise::command(
    slash_command,
    guild_only,
    check = "crate::checks::require_manage_permissions"
)]
pub async fn init(
    ctx: Context<'_>,
    #[description = "通知先のチャンネル (指定しない場合はこのコマンドを実行したチャンネル)"]
    #[channel_types("Text", "News")]
    channel: Option<ChannelId>,
) -> Result<(), BotError> {
    let locale = crate::i18n::user_locale(ctx);
    let Some(guild_id) = ctx.guild_id() else {
        return Err(crate::user_error!(
            "このコマンドはサーバー内でのみ実行できます",
            "This command can only be used in a server."
        ));
    };
    let channel_id = channel.unwrap_or_else(|| ctx.channel_id());

    // DB を書く前に「処理中」を返し、3 秒の初回応答期限を過ぎて interaction が失敗扱いになるのを防ぐ
    // (権限チェックは check 関数で応答前に済んでいて、権限なしの返信は本人にだけ見える)
    ctx.defer().await?;

    // Bot が投稿できないチャンネル (権限上書きで閲覧・送信が禁止されているなど) を保存しても通知は届かない
    checks::ensure_can_post_notifications(ctx, channel_id).await?;

    let previous = event_settings::set(
        &ctx.data().pool,
        &guild_id.to_string(),
        &channel_id.to_string(),
    )
    .await?;
    tracing::info!(
        guild_id = guild_id.get(),
        channel_id = channel_id.get(),
        user_id = ctx.author().id.get(),
        "notification channel set"
    );

    let message = match previous {
        Some(previous) => crate::tr!(
            locale,
            "イベント通知先を変更しました\n通知先: <#{}> → <#{}>",
            "Notification channel updated\nChannel: <#{}> → <#{}>",
            previous.channel_id,
            channel_id
        ),
        None => enabled_message(locale, channel_id),
    };
    ctx.say(message).await?;
    Ok(())
}

/// 通知先を初めて設定したときの返信
pub(super) fn enabled_message(locale: crate::i18n::Locale, channel_id: ChannelId) -> String {
    crate::tr!(
        locale,
        "イベント通知を有効にしました\n通知先: <#{channel_id}>",
        "Event notifications enabled\nChannel: <#{channel_id}>"
    )
}
