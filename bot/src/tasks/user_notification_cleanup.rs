//! 自分宛てのお知らせ (Web の 🔔、#526) のうち、保持期間 (90 日) を過ぎたものと、
//! 1 人あたりの上限 (200 件) を超えた古いものを消す。
//! 上限は書き込み時には見ない (元の操作のトランザクションを重くしない) ので、
//! 次の掃除までは少し超えることがある。目安なので 1 時間おきの粗い間隔でよい

use std::time::Duration;

use crate::data::Data;

const INTERVAL: Duration = Duration::from_secs(60 * 60);

pub async fn run_loop(data: Data) {
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        interval.tick().await;
        match crate::user_notifications::prune(&data.pool).await {
            Ok(0) => {}
            Ok(deleted) => tracing::info!(deleted, "pruned old user notifications"),
            Err(e) => tracing::warn!(error = %e, "failed to prune old user notifications"),
        }
    }
}
