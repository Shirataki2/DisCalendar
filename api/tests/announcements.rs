//! 利用者向けのお知らせ (#502) の DB テスト。
//! `#[sqlx::test]` がテストごとに一時 DB を作って `migrations/` を適用する (Postgres が必要)。

use chrono::{DateTime, Duration, Utc};
use discalendar_api::models::announcements::{
    self, AnnouncementInput, AnnouncementKind, ValidAnnouncement,
};
use sqlx::PgPool;

const ADMIN: &str = "123456789012345678";

fn valid(
    kind: AnnouncementKind,
    body: &str,
    starts_at: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
) -> ValidAnnouncement {
    AnnouncementInput {
        kind,
        body: body.to_owned(),
        body_en: None,
        link_url: None,
        starts_at,
        ends_at,
        dismissible: true,
        reshow: false,
    }
    .validate()
    .unwrap()
}

#[sqlx::test]
async fn list_active_returns_only_announcements_in_their_period(pool: PgPool) {
    let now = Utc::now();
    let hour = Duration::hours(1);
    for (kind, body, starts_at, ends_at) in [
        (
            AnnouncementKind::Info,
            "公開中",
            now - hour,
            Some(now + hour),
        ),
        (AnnouncementKind::Info, "終了日時なし", now - hour * 2, None),
        (AnnouncementKind::Maintenance, "予約中", now + hour, None),
        (
            AnnouncementKind::Incident,
            "終了済み",
            now - hour * 2,
            Some(now - hour),
        ),
        (AnnouncementKind::Incident, "障害", now - hour * 3, None),
    ] {
        announcements::create(&pool, &valid(kind, body, starts_at, ends_at), ADMIN)
            .await
            .unwrap();
    }

    let active = announcements::list_active(&pool).await.unwrap();
    let bodies: Vec<&str> = active.iter().map(|a| a.body.as_str()).collect();
    // 障害が先頭、同じ種類なら新しく始まった順
    assert_eq!(bodies, vec!["障害", "公開中", "終了日時なし"]);
    assert!(active.iter().all(|a| a.revision == 1));
}

#[sqlx::test]
async fn list_active_is_capped(pool: PgPool) {
    let now = Utc::now();
    for i in 0..(announcements::ACTIVE_LIMIT + 2) {
        let starts_at = now - Duration::minutes(i + 1);
        announcements::create(
            &pool,
            &valid(AnnouncementKind::Info, &format!("#{i}"), starts_at, None),
            ADMIN,
        )
        .await
        .unwrap();
    }
    let active = announcements::list_active(&pool).await.unwrap();
    assert_eq!(active.len() as i64, announcements::ACTIVE_LIMIT);
    assert_eq!(active[0].body, "#0");
}

#[sqlx::test]
async fn update_bumps_revision_only_when_reshow(pool: PgPool) {
    let now = Utc::now();
    let created = announcements::create(
        &pool,
        &valid(
            AnnouncementKind::Info,
            "初版",
            now - Duration::hours(1),
            None,
        ),
        ADMIN,
    )
    .await
    .unwrap();
    assert_eq!(created.revision, 1);
    assert_eq!(created.created_by, ADMIN);

    let mut input = valid(
        AnnouncementKind::Maintenance,
        "誤字を直した",
        created.starts_at,
        None,
    );
    let updated = announcements::update(&pool, created.id, &input)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(updated.revision, 1);
    assert_eq!(updated.kind, "maintenance");
    assert_eq!(updated.body, "誤字を直した");

    input.reshow = true;
    input.body = "内容を変えた".into();
    let reshown = announcements::update(&pool, created.id, &input)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reshown.revision, 2);

    assert!(
        announcements::update(&pool, created.id + 1000, &input)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test]
async fn end_now_hides_active_and_scheduled_announcements(pool: PgPool) {
    let now = Utc::now();
    let active = announcements::create(
        &pool,
        &valid(
            AnnouncementKind::Info,
            "公開中",
            now - Duration::hours(1),
            None,
        ),
        ADMIN,
    )
    .await
    .unwrap();
    let scheduled = announcements::create(
        &pool,
        &valid(
            AnnouncementKind::Maintenance,
            "予約中",
            now + Duration::days(1),
            Some(now + Duration::days(2)),
        ),
        ADMIN,
    )
    .await
    .unwrap();
    let ended_at = now - Duration::minutes(30);
    let ended = announcements::create(
        &pool,
        &valid(
            AnnouncementKind::Info,
            "終了済み",
            now - Duration::hours(2),
            Some(ended_at),
        ),
        ADMIN,
    )
    .await
    .unwrap();

    let after = announcements::end_now(&pool, active.id)
        .await
        .unwrap()
        .unwrap();
    assert!(after.ends_at.is_some());
    assert_eq!(after.starts_at, active.starts_at);

    // 予約中は開始も寄せて、表示期間を空にする (CHECK 制約に反しない)
    let after = announcements::end_now(&pool, scheduled.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(Some(after.starts_at), after.ends_at);

    // 終了済みはそのまま
    let after = announcements::end_now(&pool, ended.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after.ends_at, ended.ends_at);
    assert_eq!(after.updated_at, ended.updated_at);

    assert!(announcements::list_active(&pool).await.unwrap().is_empty());
    assert!(
        announcements::end_now(&pool, ended.id + 1000)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test]
async fn delete_returns_the_removed_row(pool: PgPool) {
    let created = announcements::create(
        &pool,
        &valid(AnnouncementKind::Incident, "障害", Utc::now(), None),
        ADMIN,
    )
    .await
    .unwrap();
    let deleted = announcements::delete(&pool, created.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(deleted.body, "障害");
    assert!(announcements::list(&pool).await.unwrap().is_empty());
    assert!(
        announcements::delete(&pool, created.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[sqlx::test]
async fn rejects_unknown_kind_and_inverted_period_in_db(pool: PgPool) {
    let err = sqlx::query(
        "INSERT INTO announcements (kind, body, starts_at, created_by) VALUES ('other', 'x', now(), 'a')",
    )
    .execute(&pool)
    .await;
    assert!(err.is_err());
    let err = sqlx::query(
        "INSERT INTO announcements (kind, body, starts_at, ends_at, created_by)
         VALUES ('info', 'x', now(), now() - interval '1 minute', 'a')",
    )
    .execute(&pool)
    .await;
    assert!(err.is_err());
}
