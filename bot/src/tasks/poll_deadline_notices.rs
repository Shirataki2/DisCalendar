//! 締切を過ぎた日程調整の作成者に、自分宛てのお知らせ (Web の 🔔、#545) を届ける。
//! 端末へのプッシュ通知は、書いたお知らせを api が拾って送る。
//!
//! 投票メッセージの同期 ([`super::polls`]) とは分ける。同期の対象は投稿先のあるサーバーだけで、
//! Discord の障害中は 1 件ずつ待つので、相乗りすると届かない・遅れるものが出る

use std::time::Duration;

use crate::{data::Data, models::now_jst};

const INTERVAL: Duration = Duration::from_secs(60);

pub async fn run_loop(data: Data) {
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        match crate::user_notifications::poll_deadlines_passed(&data.pool, now_jst()).await {
            Ok(0) => {}
            Ok(written) => tracing::info!(written, "notified poll creators of passed deadlines"),
            Err(e) => tracing::warn!(error = %e, "failed to notify poll creators"),
        }
    }
}
