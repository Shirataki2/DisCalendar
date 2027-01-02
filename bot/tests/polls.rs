//! BotとWebで同じ回答と締切を扱い、編集versionを投票で変えない。
use discalendar_bot::{
    poll_votes::{VoteOutcome, vote},
    user_notifications::poll_deadlines_passed,
};
use sqlx::PgPool;
#[sqlx::test(migrations = "../api/migrations")]
async fn votes_are_shared_serialized_and_mark_the_message_dirty(pool: PgPool) {
    let poll:i32=sqlx::query_scalar("INSERT INTO schedule_polls(guild_id,title,created_by,created_at) VALUES ('1','調整','3',now()) RETURNING id").fetch_one(&pool).await.unwrap();
    let option:i32=sqlx::query_scalar("INSERT INTO schedule_poll_options(poll_id,start_at,end_at,is_all_day,position) VALUES ($1,'2099-01-01','2099-01-01',true,0) RETURNING id").bind(poll).fetch_one(&pool).await.unwrap();
    assert_eq!(
        vote(&pool, "2", poll, option, "3", "yes").await.unwrap(),
        VoteOutcome::NotFound
    );
    let (a, b) = tokio::join!(
        vote(&pool, "1", poll, option, "3", "yes"),
        vote(&pool, "1", poll, option, "3", "maybe")
    );
    assert_eq!(a.unwrap(), VoteOutcome::Saved);
    assert_eq!(b.unwrap(), VoteOutcome::Saved);
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM schedule_poll_votes WHERE option_id=$1")
            .bind(option)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(count, 1);
    let state: (i32, i64) =
        sqlx::query_as("SELECT version,discord_revision FROM schedule_polls WHERE id=$1")
            .bind(poll)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, (1, 3));
    sqlx::query("UPDATE schedule_polls SET status='confirmed' WHERE id=$1")
        .bind(poll)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        vote(&pool, "1", poll, option, "3", "no").await.unwrap(),
        VoteOutcome::Closed
    );
    sqlx::query("DELETE FROM schedule_polls WHERE id=$1")
        .bind(poll)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        vote(&pool, "1", poll, option, "3", "yes").await.unwrap(),
        VoteOutcome::NotFound
    );
}

async fn deadline_poll(pool: &PgPool, guild: &str, title: &str, deadline: &str) -> i32 {
    sqlx::query_scalar(
        "INSERT INTO schedule_polls(guild_id,title,created_by,deadline,created_at)
         VALUES ($1,$2,'3',$3::timestamp,now()) RETURNING id",
    )
    .bind(guild)
    .bind(title)
    .bind(deadline)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn notified(pool: &PgPool) -> Vec<(String, String, Option<i32>, String)> {
    sqlx::query_as(
        "SELECT discord_user_id, kind, poll_id, params->>'poll_title' FROM user_notifications ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// 締切を過ぎた日程調整の作成者に 1 回だけ知らせる (#545)
#[sqlx::test(migrations = "../api/migrations")]
async fn creators_are_notified_once_after_the_deadline(pool: PgPool) {
    let now = "2099-10-10T12:00:00".parse().unwrap();
    sqlx::query("INSERT INTO guilds(guild_id,name) VALUES ('1','test')")
        .execute(&pool)
        .await
        .unwrap();
    let due = deadline_poll(&pool, "1", "締切ちょうど", "2099-10-10 12:00").await;
    deadline_poll(&pool, "1", "締切前", "2099-10-10 12:01").await;
    // 長く止まっていた・Bot が戻ってきたサーバーの古い分と、Bot のいないサーバーの分
    deadline_poll(&pool, "1", "7 日より前", "2099-10-03 12:00").await;
    deadline_poll(&pool, "2", "Bot がいない", "2099-10-10 11:00").await;
    // 締切の前に、手動で締め切った・確定した
    for status in ["closed", "confirmed"] {
        let id = deadline_poll(&pool, "1", status, "2099-10-10 11:00").await;
        sqlx::query("UPDATE schedule_polls SET status=$2 WHERE id=$1")
            .bind(id)
            .bind(status)
            .execute(&pool)
            .await
            .unwrap();
    }
    let none = deadline_poll(&pool, "1", "締切なし", "2099-10-10 11:00").await;
    sqlx::query("UPDATE schedule_polls SET deadline=NULL WHERE id=$1")
        .bind(none)
        .execute(&pool)
        .await
        .unwrap();

    // 複数のプロセスが同時に動いても 1 件だけ
    let (a, b) = tokio::join!(
        poll_deadlines_passed(&pool, now),
        poll_deadlines_passed(&pool, now)
    );
    assert_eq!(a.unwrap() + b.unwrap(), 1);
    let expected = [(
        "3".to_owned(),
        "poll_deadline_passed".to_owned(),
        Some(due),
        "締切ちょうど".to_owned(),
    )];
    assert_eq!(notified(&pool).await, expected);

    // 投票メッセージの同期・編集用の version には影響しない
    let state: (i32, i64) =
        sqlx::query_as("SELECT version,discord_revision FROM schedule_polls WHERE id=$1")
            .bind(due)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(state, (1, 1));

    // 掃除でお知らせが消えた後も送り直さない
    sqlx::query("DELETE FROM user_notifications")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(poll_deadlines_passed(&pool, now).await.unwrap(), 0);
}

/// 締切を延ばしている途中なら待ち、延ばした後の締切で判断する (#545)
#[sqlx::test(migrations = "../api/migrations")]
async fn extended_deadlines_are_notified_at_the_new_time(pool: PgPool) {
    let now = "2099-10-10T12:00:00".parse().unwrap();
    sqlx::query("INSERT INTO guilds(guild_id,name) VALUES ('1','test')")
        .execute(&pool)
        .await
        .unwrap();
    let poll = deadline_poll(&pool, "1", "調整", "2099-10-10 12:00").await;
    let mut edit = pool.begin().await.unwrap();
    sqlx::query("UPDATE schedule_polls SET deadline='2099-10-11 12:00' WHERE id=$1")
        .bind(poll)
        .execute(&mut *edit)
        .await
        .unwrap();
    assert_eq!(poll_deadlines_passed(&pool, now).await.unwrap(), 0);
    edit.commit().await.unwrap();
    assert_eq!(poll_deadlines_passed(&pool, now).await.unwrap(), 0);
    let later = "2099-10-11T12:00:30".parse().unwrap();
    assert_eq!(poll_deadlines_passed(&pool, later).await.unwrap(), 1);
    assert_eq!(poll_deadlines_passed(&pool, later).await.unwrap(), 0);

    // 日程調整を削除しても、お知らせは残る
    sqlx::query("DELETE FROM schedule_polls WHERE id=$1")
        .bind(poll)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(notified(&pool).await[0].2, None);
}
