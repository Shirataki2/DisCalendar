//! 自分宛てのお知らせ (Web の 🔔、#526) の書き込みと掃除。api / bot 共通。設計は docs/user-notifications.md。
//!
//! 書き込みは元の操作と同じトランザクションの中で呼ぶ (操作が失敗・ロールバックしたら、お知らせも残らない)。
//! 宛先は Better Auth の `user.id` ではなく Discord ユーザー ID なので、Discord のボタンだけで回答し
//! Web に一度もログインしていない人にも書ける。
//! `params` には発生時点の内容だけを入れ、表示文は web が `kind` と `params` から組み立てる (日英対応)。
//! 中の日時は `events` と同じ JST naive の文字列 (`YYYY-MM-DDTHH:MM:SS`)。
//! 本人が読む・既読にする処理は api の `models::user_notifications` にある
use sqlx::{PgConnection, PgPool};

/// 保持期間。過ぎた行は bot の定期タスクが [`prune`] で消す
pub const RETENTION_DAYS: i32 = 90;
/// 1 人あたりに残す件数。超えた分は古いものから [`prune`] で消す
pub const MAX_PER_USER: i64 = 200;

/// 回答した日程調整の日時が決まったこと (`poll_confirmed`) を、回答した人に 1 人 1 件書く。
/// 確定した本人 (`actor`) には書かない。
///
/// 呼び出し元で日程調整の行をロックし (確定の途中に増えた回答を取りこぼさない)、確定してできた予定を作っておく
pub async fn poll_confirmed(
    conn: &mut PgConnection,
    guild_id: &str,
    poll_id: i32,
    event_id: i32,
    actor: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO user_notifications (discord_user_id, guild_id, kind, event_id, params)
         SELECT voter.user_id, p.guild_id, 'poll_confirmed', e.id,
                jsonb_build_object(
                    'poll_title', p.title,
                    'event_name', e.name,
                    'start_at', to_char(e.start_at, 'YYYY-MM-DD\"T\"HH24:MI:SS'),
                    'end_at', to_char(e.end_at, 'YYYY-MM-DD\"T\"HH24:MI:SS'),
                    'is_all_day', e.is_all_day)
         FROM schedule_polls p
         JOIN events e ON e.id = $3 AND e.guild_id = p.guild_id
         CROSS JOIN (
             SELECT DISTINCT v.user_id
             FROM schedule_poll_votes v
             JOIN schedule_poll_options o ON o.id = v.option_id
             WHERE o.poll_id = $2
         ) voter
         WHERE p.guild_id = $1 AND p.id = $2 AND voter.user_id <> $4",
    )
    .bind(guild_id)
    .bind(poll_id)
    .bind(event_id)
    .bind(actor)
    .execute(conn)
    .await?;
    Ok(())
}

/// 締切を過ぎた日程調整の作成者へのお知らせ (`poll_deadline_passed`、#545) をまとめて書き、書いた件数を返す。
/// bot の定期タスクが呼ぶ。`now` は `deadline` と同じ JST naive
///
/// - 送信済みの記録 (`schedule_poll_deadline_notices`) とお知らせを 1 つの文で書くので、再起動や同時実行でも 1 回だけになる
/// - 対象は締切の時刻が来て締め切られたものだけ。それより前に手動で締め切った・確定したものには書かない
///   (どちらも操作した人が状況を知っている)。締切を延ばしたものは、新しい締切で判断する
/// - 過ぎてから 7 日を超えたものには書かない (Bot が抜けていたサーバーに戻ったときに、古い分を送らない)
/// - 編集中の日程調整は飛ばし、次の回に新しい内容で判断する
pub async fn poll_deadlines_passed(pool: &PgPool, now: chrono::NaiveDateTime) -> sqlx::Result<u64> {
    let written = sqlx::query(
        "WITH due AS (
             SELECT p.id, p.guild_id, p.created_by, p.title FROM schedule_polls p
             WHERE p.status = 'open' AND p.deadline <= $1 AND p.deadline > $1 - interval '7 days'
               AND EXISTS (SELECT 1 FROM guilds g WHERE g.guild_id = p.guild_id)
               AND NOT EXISTS (
                   SELECT 1 FROM schedule_poll_deadline_notices n WHERE n.poll_id = p.id)
             ORDER BY p.deadline, p.id
             FOR UPDATE OF p SKIP LOCKED
         ), noticed AS (
             INSERT INTO schedule_poll_deadline_notices (poll_id) SELECT id FROM due
             ON CONFLICT DO NOTHING RETURNING poll_id
         )
         INSERT INTO user_notifications (discord_user_id, guild_id, kind, poll_id, params)
         SELECT due.created_by, due.guild_id, 'poll_deadline_passed', due.id,
                jsonb_build_object('poll_title', due.title)
         FROM due JOIN noticed ON noticed.poll_id = due.id",
    )
    .bind(now)
    .execute(pool)
    .await?;
    Ok(written.rows_affected())
}

/// 保持期間 ([`RETENTION_DAYS`]) を過ぎたものと、1 人あたりの上限 ([`MAX_PER_USER`]) を超えた古いものを消し、
/// 消した行数を返す
pub async fn prune(pool: &PgPool) -> sqlx::Result<u64> {
    let expired = sqlx::query(
        "DELETE FROM user_notifications WHERE created_at < now() - make_interval(days => $1)",
    )
    .bind(RETENTION_DAYS)
    .execute(pool)
    .await?;
    // 順位を付けるのは上限を超えた人の分だけにする
    let excess = sqlx::query(
        "DELETE FROM user_notifications n
         USING (
             SELECT id, row_number() OVER (PARTITION BY discord_user_id ORDER BY id DESC) AS rank
             FROM user_notifications
             WHERE discord_user_id IN (
                 SELECT discord_user_id FROM user_notifications
                 GROUP BY discord_user_id HAVING count(*) > $1
             )
         ) r
         WHERE n.id = r.id AND r.rank > $1",
    )
    .bind(MAX_PER_USER)
    .execute(pool)
    .await?;
    Ok(expired.rows_affected() + excess.rows_affected())
}
