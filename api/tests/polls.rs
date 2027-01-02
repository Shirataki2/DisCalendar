//! 候補変更・締切・ギルド境界・確定の原子性を実DBで検証する。
use discalendar_api::{
    error::ApiError,
    models::{
        events::{self, EventInput},
        polls::{self, Confirmation, OptionInput, PollInput, Reminder},
    },
};
use sqlx::PgPool;

fn input() -> PollInput {
    PollInput {
        title: "日程調整".into(),
        description: Some("説明".into()),
        deadline: None,
        invitee_ids: None,
        expected_version: None,
        options: vec![
            OptionInput {
                id: None,
                start_at: "2099-10-01T20:00:00".parse().unwrap(),
                end_at: "2099-10-01T21:00:00".parse().unwrap(),
                is_all_day: false,
            },
            OptionInput {
                id: None,
                start_at: "2099-10-02T00:00:00".parse().unwrap(),
                end_at: "2099-10-02T00:00:00".parse().unwrap(),
                is_all_day: true,
            },
        ],
    }
}
#[sqlx::test(migrations = "./migrations")]
async fn votes_edit_deadline_and_atomic_confirmation(pool: PgPool) {
    let mut input = input();
    let detail = polls::save(&pool, "111", "333", None, &input)
        .await
        .unwrap();
    let id = detail.poll.id;
    let first = detail.options[0].id;
    let second = detail.options[1].id;
    assert!(matches!(
        polls::vote(&pool, "222", id, first, "333", "yes").await,
        Err(ApiError::NotFound(_))
    ));
    polls::vote(&pool, "111", id, first, "333", "yes")
        .await
        .unwrap();
    polls::vote(&pool, "111", id, first, "333", "maybe")
        .await
        .unwrap();
    polls::vote(&pool, "111", id, second, "444", "no")
        .await
        .unwrap();
    let detail = polls::detail(&pool, "111", id, "333").await.unwrap();
    assert_eq!(detail.votes.len(), 2);
    assert_eq!(detail.options[0].maybe, 1);
    input.expected_version = Some(1);
    input.options[0].id = Some(first);
    input.options[1].id = Some(second);
    input.options[1].start_at = "2099-10-03T00:00:00".parse().unwrap();
    input.options[1].end_at = input.options[1].start_at;
    polls::save(&pool, "111", "333", Some(id), &input)
        .await
        .unwrap();
    let detail = polls::detail(&pool, "111", id, "333").await.unwrap();
    assert_eq!(detail.votes.len(), 1);
    assert_eq!(detail.options[0].id, first);
    assert_ne!(detail.options[1].id, second);
    assert!(
        polls::vote(&pool, "111", id, second, "333", "yes")
            .await
            .is_err()
    );
    assert!(matches!(
        polls::save(&pool, "111", "333", Some(id), &input).await,
        Err(ApiError::Conflict(_))
    ));
    sqlx::query("UPDATE schedule_polls SET deadline='2000-01-01' WHERE id=$1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        polls::detail(&pool, "111", id, "333")
            .await
            .unwrap()
            .poll
            .status,
        "closed"
    );
    assert!(matches!(
        polls::vote(&pool, "111", id, first, "333", "yes").await,
        Err(ApiError::Conflict(_))
    ));
    let event:EventInput=serde_json::from_value(serde_json::json!({"name":"確定予定","description":"説明","color":"#123456","start_at":input.options[0].start_at,"end_at":input.options[0].end_at,"notifications":[{"num":30,"unit":"minutes"}]})).unwrap();
    let confirmation = Confirmation {
        poll_id: id,
        option_id: first,
        expected_version: 2,
    };
    let mut tx = pool.begin().await.unwrap();
    let row = events::create(&mut *tx, "111", &event, event.start_at, "333")
        .await
        .unwrap();
    polls::confirm(&mut tx, "111", &confirmation, &event, row.id, "333")
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(
        polls::detail(&pool, "111", id, "333")
            .await
            .unwrap()
            .poll
            .status,
        "closed"
    );
    let mut tx = pool.begin().await.unwrap();
    let row = events::create(&mut *tx, "111", &event, event.start_at, "333")
        .await
        .unwrap();
    polls::confirm(&mut tx, "111", &confirmation, &event, row.id, "333")
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let detail = polls::detail(&pool, "111", id, "333").await.unwrap();
    assert_eq!(detail.poll.confirmed_event_id, Some(row.id));
    let mut tx = pool.begin().await.unwrap();
    assert!(matches!(
        polls::confirm(&mut tx, "111", &confirmation, &event, row.id, "333").await,
        Err(ApiError::Conflict(_))
    ));
    tx.rollback().await.unwrap();
    let saved: serde_json::Value =
        sqlx::query_scalar("SELECT notifications FROM events WHERE id=$1")
            .bind(row.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(saved, serde_json::json!([{"num":30,"unit":"minutes"}]));
}
#[test]
fn validation_matches_event_limits_and_all_day_convention() {
    let mut input = input();
    assert!(input.validate().is_ok());
    input.options.push(input.options[0].clone());
    assert!(input.validate().is_err());
    input.options.pop();
    input.options[0].is_all_day = true;
    assert!(input.validate().is_err());
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|id| id.to_string()).collect()
}

/// 保存済みの候補をそのまま送り直す入力。`detail` を取ってから変えたい項目だけを書き換える
fn resend(detail: &polls::PollDetail) -> PollInput {
    PollInput {
        expected_version: Some(detail.poll.version),
        options: detail
            .options
            .iter()
            .map(|o| OptionInput {
                id: Some(o.id),
                start_at: o.start_at,
                end_at: o.end_at,
                is_all_day: o.is_all_day,
            })
            .collect(),
        ..input()
    }
}

fn answered(detail: &polls::PollDetail) -> Vec<(&str, i64)> {
    detail
        .invitees
        .iter()
        .map(|i| (i.user_id.as_str(), i.answered))
        .collect()
}

#[sqlx::test(migrations = "./migrations")]
async fn invitees_are_kept_cleared_and_counted_per_option(pool: PgPool) {
    // 作成で省略すると指定なし
    let other = polls::save(&pool, "111", "333", None, &input())
        .await
        .unwrap();
    assert!(other.invitees.is_empty());
    let mut new = input();
    new.invitee_ids = Some(ids(&["555", "444"]));
    let detail = polls::save(&pool, "111", "333", None, &new).await.unwrap();
    assert_eq!(answered(&detail), [("444", 0), ("555", 0)]);
    let id = detail.poll.id;

    // 在籍を確かめるのは新しく指定する人だけ。別のサーバーから見た指定は使わない
    new.invitee_ids = Some(ids(&["444", "666"]));
    for (guild, poll, expected) in [
        ("111", Some(id), &["666"][..]),
        ("111", None, &["444", "666"]),
        ("222", Some(id), &["444", "666"]),
    ] {
        assert_eq!(
            polls::added_invitees(&pool, guild, poll, &new)
                .await
                .unwrap(),
            expected
        );
    }
    new.invitee_ids = None;
    assert!(
        polls::added_invitees(&pool, "111", Some(id), &new)
            .await
            .unwrap()
            .is_empty()
    );

    // 444 は全部、555 は片方だけ答える。別の日程調整への回答と、指定していない人の回答は数えない
    let (first, second) = (detail.options[0].id, detail.options[1].id);
    for (poll, option, user) in [
        (id, first, "444"),
        (id, second, "444"),
        (id, first, "555"),
        (id, first, "777"),
        (other.poll.id, other.options[0].id, "555"),
    ] {
        polls::vote(&pool, "111", poll, option, user, "no")
            .await
            .unwrap();
    }
    let unanswered = async || {
        discalendar_api::poll_invitees::unanswered(&mut pool.acquire().await.unwrap(), id)
            .await
            .unwrap()
    };
    assert_eq!(unanswered().await, ["555"]);

    // 更新で省略すると指定も回答もそのまま
    let detail = polls::detail(&pool, "111", id, "333").await.unwrap();
    let detail = polls::save(&pool, "111", "333", Some(id), &resend(&detail))
        .await
        .unwrap();
    assert_eq!(answered(&detail), [("444", 2), ("555", 1)]);

    // 候補の日時を変えると、答え終えていた人も未回答に戻る
    let mut changed = resend(&detail);
    changed.options[1].start_at = "2099-10-03T00:00:00".parse().unwrap();
    changed.options[1].end_at = changed.options[1].start_at;
    let detail = polls::save(&pool, "111", "333", Some(id), &changed)
        .await
        .unwrap();
    assert_eq!(answered(&detail), [("444", 1), ("555", 1)]);
    assert_eq!(unanswered().await, ["444", "555"]);

    // 入れ替えても残した人の回答は残り、空の配列で全員を外せる
    let mut replaced = resend(&detail);
    replaced.invitee_ids = Some(ids(&["555", "666"]));
    let detail = polls::save(&pool, "111", "333", Some(id), &replaced)
        .await
        .unwrap();
    assert_eq!(answered(&detail), [("555", 1), ("666", 0)]);
    let mut cleared = resend(&detail);
    cleared.invitee_ids = Some(vec![]);
    let detail = polls::save(&pool, "111", "333", Some(id), &cleared)
        .await
        .unwrap();
    assert!(detail.invitees.is_empty());
    assert!(unanswered().await.is_empty());
}

#[test]
fn invitees_are_limited_to_ten_distinct_user_ids() {
    let validate = |values: Vec<String>| {
        let mut input = input();
        input.invitee_ids = Some(values);
        input.validate()
    };
    let many: Vec<String> = (1..=11).map(|n| n.to_string()).collect();
    assert!(validate(many[..10].to_vec()).is_ok());
    assert!(validate(many).is_err());
    for invalid in [
        &["1", "1"][..],
        &["0"],
        &["01"],
        &["+1"],
        &[""],
        &["1><@everyone"],
        &["18446744073709551616"],
    ] {
        assert!(
            matches!(validate(ids(invalid)), Err(ApiError::BadRequest(_))),
            "{invalid:?}"
        );
    }
}

#[sqlx::test(migrations = "./migrations")]
async fn reminders_go_to_unanswered_invitees_once_per_interval(pool: PgPool) {
    let mut new = input();
    new.invitee_ids = Some(ids(&["444", "555"]));
    let detail = polls::save(&pool, "111", "333", None, &new).await.unwrap();
    let id = detail.poll.id;
    for option in &detail.options {
        polls::vote(&pool, "111", id, option.id, "444", "yes")
            .await
            .unwrap();
    }
    let reserve = || polls::reserve_reminder(&pool, "111", id);
    let next = async || {
        polls::detail(&pool, "111", id, "333")
            .await
            .unwrap()
            .next_reminder_at
    };
    let set_last = async |minutes: i32| {
        sqlx::query("UPDATE schedule_poll_reminders SET reminded_at=now()-make_interval(mins=>$2) WHERE poll_id=$1")
            .bind(id)
            .bind(minutes)
            .execute(&pool)
            .await
            .unwrap();
    };
    assert!(matches!(
        polls::reserve_reminder(&pool, "222", id).await,
        Err(ApiError::NotFound(_))
    ));
    assert_eq!(next().await, None);

    // 同時に押しても、送るのは 1 回だけ
    let results = futures_util::future::join_all((0..4).map(|_| reserve())).await;
    let mut ready = vec![];
    for result in results {
        match result.unwrap() {
            Reminder::Ready {
                user_ids,
                reminded_at,
            } => ready.push((user_ids, reminded_at)),
            other => assert!(matches!(other, Reminder::TooSoon)),
        }
    }
    assert_eq!(ready.len(), 1);
    let (user_ids, first) = ready.remove(0);
    assert_eq!(user_ids, ["555"], "回答済みの人には呼びかけない");
    assert_eq!(next().await, Some(first + chrono::Duration::minutes(60)));

    // 60 分経つまでは呼びかけられない
    set_last(59).await;
    assert!(matches!(reserve().await.unwrap(), Reminder::TooSoon));
    set_last(60).await;
    assert_eq!(next().await, None);
    let Reminder::Ready { reminded_at, .. } = reserve().await.unwrap() else {
        panic!("60 分経てば呼びかけられる");
    };

    // 前の呼びかけの取り消しでは、今の予約を消さない
    polls::cancel_reminder(&pool, id, first).await.unwrap();
    assert!(matches!(reserve().await.unwrap(), Reminder::TooSoon));
    polls::cancel_reminder(&pool, id, reminded_at)
        .await
        .unwrap();
    assert_eq!(next().await, None);
    let Reminder::Ready { reminded_at, .. } = reserve().await.unwrap() else {
        panic!("取り消せばすぐにやり直せる");
    };
    polls::cancel_reminder(&pool, id, reminded_at)
        .await
        .unwrap();

    // 呼びかけない結果では、時刻を記録しない
    for option in &detail.options {
        polls::vote(&pool, "111", id, option.id, "555", "maybe")
            .await
            .unwrap();
    }
    assert!(matches!(reserve().await.unwrap(), Reminder::NoUnanswered));
    sqlx::query("DELETE FROM schedule_poll_votes WHERE user_id='555'")
        .execute(&pool)
        .await
        .unwrap();
    for closed in ["deadline='2000-01-01'", "deadline=NULL, status='closed'"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "UPDATE schedule_polls SET {closed} WHERE id=$1"
        )))
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        assert!(matches!(reserve().await.unwrap(), Reminder::Closed));
    }
    assert_eq!(next().await, None);
}
