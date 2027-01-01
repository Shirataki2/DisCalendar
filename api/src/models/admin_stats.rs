//! 管理コンソールの概要 (`GET /admin/stats`、#37) の集計。
//!
//! 運用で最初に見る数字 (ギルド数 / 予定数 / ユーザー数 / 今日の通知予定数) と、
//! 直近のギルドの出入りをまとめて返す。
//!
//! `guilds` テーブルには作成・更新日時が無く、Bot は退出時に行を消す (bot/src/event.rs) ので、
//! 「いつ参加・退出したか」は DB からは分からない。ここで出せるのは
//! - 参加: `guilds.id` (SERIAL) の降順 = 登録された順の新しい方から
//! - 退出: `guilds` に行が無いのに予定や設定が残っているギルド (退出の痕跡)
//!
//! までで、日時は予定の `created_at` から推測するしかない。

use chrono::NaiveDateTime;
use serde::Serialize;
use sqlx::{PgExecutor, PgPool};
use utoipa::ToSchema;

use super::notifications::Notification;
use crate::all_day_notifications::{self, AllDayTimes, EventTiming};

/// 概要に載せる「直近」の件数
pub const RECENT_LIMIT: i64 = 10;

/// 今日の通知予定数を数えるときに見る予定の範囲 (今日から何日先までの予定を対象にするか)。
///
/// 通知は「開始の num unit 前」に飛ぶので、今日発火する通知を持つ予定は今日以降のいくらでも先に
/// あり得る。全件走査を避けるため、web のフォームが許す最大の事前通知
/// (`web/src/lib/event-form.ts` の `NOTIFICATION_NUM_MAX` = 100 × 週 = 700 日前) までを対象にする。
/// api 側は `num` の値域を検証していないので、これを超える設定 (API 直叩きや旧データ) だけは数に入らない
pub const NOTIFICATION_LOOKAHEAD_DAYS: i64 = 700;

/// 概要の件数
#[derive(Debug, Serialize, ToSchema)]
pub struct AdminCounts {
    /// `guilds` テーブルの行数 (Bot が参加中として登録しているギルド)
    #[schema(example = 42)]
    pub guilds: i64,
    /// 予定・設定も含めて DB に痕跡があるギルドの数 (退出済みを含む)
    #[schema(example = 50)]
    pub known_guilds: i64,
    /// `known_guilds - guilds` (退出済みでデータだけ残っているギルド)
    #[schema(example = 8)]
    pub left_guilds: i64,
    pub events: i64,
    /// まだ終わっていない予定。終日予定の `end_at` は「終了日 (含む) の 0:00」で保存されるので
    /// (web/src/lib/calendar-events.ts の `toApiRange`)、その日のうちは終わっていない扱いにする
    pub upcoming_events: i64,
    /// Better Auth の `user` の行数
    pub users: i64,
    /// 期限内の `session` の行数 (期限切れの行は定期タスクが 1 時間おきに消す、#44)
    pub active_sessions: i64,
}

/// 直近に `guilds` に登録されたギルド
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct RecentGuild {
    #[schema(example = "782502586817314816")]
    pub guild_id: String,
    pub name: String,
    pub avatar_url: Option<String>,
}

/// `guilds` に行が無いのにデータが残っているギルド (Bot が退出した痕跡)
#[derive(Debug, Serialize, ToSchema, sqlx::FromRow)]
pub struct LeftGuild {
    #[schema(example = "782502586817314816")]
    pub guild_id: String,
    pub event_count: i64,
    /// 残っている予定のうち最後に作られたもの (JST)。予定が無ければ null
    #[schema(example = "2026-08-22T10:00:00")]
    pub last_event_created_at: Option<NaiveDateTime>,
}

/// 件数をまとめて 1 回のクエリで取る。`now` は「まだ終わっていない予定」の基準 (JST)
pub async fn counts<'e>(
    executor: impl PgExecutor<'e>,
    now: NaiveDateTime,
) -> sqlx::Result<AdminCounts> {
    let row = sqlx::query!(
        r#"
        SELECT
            (SELECT count(*) FROM guilds) AS "guilds!",
            (SELECT count(*) FROM (
                SELECT guild_id FROM guilds
                UNION SELECT guild_id FROM guild_config
                UNION SELECT guild_id FROM guild_external_calendars
                UNION SELECT guild_id FROM event_settings
                UNION SELECT guild_id FROM events
            ) k) AS "known_guilds!",
            (SELECT count(*) FROM events WHERE deleted_at IS NULL) AS "events!",
            (SELECT count(*) FROM events WHERE deleted_at IS NULL AND
                CASE WHEN is_all_day
                     -- 終日予定は終了日の 0:00 が入っているので、その日いっぱいは残す
                     THEN date_trunc('day', end_at) + interval '1 day' > $1
                     ELSE end_at >= $1
                END
            ) AS "upcoming_events!",
            (SELECT count(*) FROM "user") AS "users!",
            (SELECT count(*) FROM "session" WHERE "expiresAt" > now()) AS "active_sessions!"
        "#,
        now
    )
    .fetch_one(executor)
    .await?;

    Ok(AdminCounts {
        guilds: row.guilds,
        known_guilds: row.known_guilds,
        left_guilds: (row.known_guilds - row.guilds).max(0),
        events: row.events,
        upcoming_events: row.upcoming_events,
        users: row.users,
        active_sessions: row.active_sessions,
    })
}

/// 直近に登録されたギルド (`guilds.id` の降順)
pub async fn recent_guilds<'e>(executor: impl PgExecutor<'e>) -> sqlx::Result<Vec<RecentGuild>> {
    sqlx::query_as!(
        RecentGuild,
        r#"
        SELECT guild_id, name, avatar_url
        FROM guilds
        ORDER BY id DESC
        LIMIT $1
        "#,
        RECENT_LIMIT
    )
    .fetch_all(executor)
    .await
}

/// 退出済み (guilds に行が無い) でデータが残っているギルド。残っている予定の新しい順
pub async fn left_guilds<'e>(executor: impl PgExecutor<'e>) -> sqlx::Result<Vec<LeftGuild>> {
    sqlx::query_as!(
        LeftGuild,
        r#"
        WITH counts AS (
            SELECT guild_id, count(*) AS n, max(created_at) AS last_created
            FROM events WHERE deleted_at IS NULL GROUP BY guild_id
        ),
        known AS (
            SELECT guild_id FROM guild_config
            UNION SELECT guild_id FROM guild_external_calendars
            UNION SELECT guild_id FROM event_settings
            UNION SELECT guild_id FROM counts
        )
        SELECT k.guild_id AS "guild_id!",
               COALESCE(c.n, 0) AS "event_count!",
               c.last_created AS "last_event_created_at"
        FROM known k
        LEFT JOIN guilds g ON g.guild_id = k.guild_id
        LEFT JOIN counts c ON c.guild_id = k.guild_id
        WHERE g.guild_id IS NULL
        ORDER BY c.last_created DESC NULLS LAST, k.guild_id
        LIMIT $1
        "#,
        RECENT_LIMIT
    )
    .fetch_all(executor)
    .await
}

/// `[day_start, day_end)` (JST) に Bot が送る通知の数。
///
/// 判定は Bot (bot/src/tasks/notify.rs の `notify_for_event`) に合わせる:
///
/// - 発火時刻は `開始 - num unit`。終日予定の開始は 0:00 に丸め、サーバーの「終日予定の通知時刻」(#548) を加える
/// - 保存済みの設定に加えて**開始時刻 (0 分前) の通知**を送り (ギルド設定 `notify_at_start` が
///   false なら送らない、#181)、同じ分数のものは 1 回にまとめる
/// - 通知先チャンネル (`event_settings` の先頭の行) が無いギルドや、`channel_id` が
///   Snowflake として不正なギルド (旧データの `"0"` など) には送らないので数に入れない
/// - Bot が退出したギルド (`guilds` に行が無い) は、通知先の設定と予定が残っていても
///   送信が Missing Access になって届かないので数に入れない
///
/// 対象の予定は `start_at` が今日以降 [`NOTIFICATION_LOOKAHEAD_DAYS`] 日先までのものに限る
/// (終日予定の丸めで発火が最大 1 日手前にずれる分だけ広く取る。通知時刻を加えても発火は予定の初日の
/// うちに収まるので、昨日までに始まった予定を見る必要は無い)。
///
/// 参加中かどうかの判定は `guilds` テーブル (Bot 自身の記録) だけで行い、Discord API には問い合わせない。
/// 概要は運用時に最初に開く画面なので、全ギルドを辿る重い呼び出しと Discord 障害への依存を持ち込まないため。
/// そのため「再参加したが `guilds` への反映を取りこぼした」ギルドの通知は数に入らないが、
/// そのずれ自体は `GET /admin/guilds/sync-check` (差分検出) で明示的に確認できる
pub async fn notifications_between(
    pool: &PgPool,
    day_start: NaiveDateTime,
    day_end: NaiveDateTime,
) -> sqlx::Result<i64> {
    let horizon = day_end + chrono::Duration::days(NOTIFICATION_LOOKAHEAD_DAYS + 1);
    let rows = sqlx::query!(
        r#"
        WITH channels AS (
            -- 旧スキーマには guild_id の一意制約が無いので、Bot (event_settings::get) と同じく先頭の 1 行を使う
            SELECT DISTINCT ON (guild_id) guild_id, channel_id
            FROM event_settings ORDER BY guild_id, id
        )
        SELECT e.guild_id, e.start_at, e.is_all_day, e.created_at, e.notifications, c.channel_id,
               -- 開始時刻に通知するか (#181)。設定の行が無いギルドは既定の true
               COALESCE(gc.notify_at_start, TRUE) AS "notify_at_start!"
        FROM events e
        JOIN channels c ON c.guild_id = e.guild_id
        -- Bot が退出したギルド (guilds に行が無い) には送れない
        JOIN guilds g ON g.guild_id = e.guild_id
        LEFT JOIN guild_config gc ON gc.guild_id = e.guild_id
        WHERE e.deleted_at IS NULL AND e.start_at >= $1 AND e.start_at < $2
        "#,
        day_start,
        horizon
    )
    .fetch_all(pool)
    .await?;
    let all_day_times = all_day_notifications::load_all(pool).await?;
    let midnight = AllDayTimes::default();

    Ok(rows
        .into_iter()
        .filter(|row| is_sendable_channel(&row.channel_id))
        .map(|row| {
            count_fired_between(
                &EventTiming {
                    start_at: row.start_at,
                    is_all_day: row.is_all_day,
                    created_at: row.created_at,
                },
                &row.notifications,
                row.notify_at_start,
                all_day_times.get(&row.guild_id).unwrap_or(&midnight),
                day_start,
                day_end,
            ) as i64
        })
        .sum())
}

/// Bot が実際に送信先にできるチャンネル ID か。
/// `event_settings.channel_id` は制約のない TEXT なので、旧データや手動修正で `"0"` や
/// 数値でない値が入りうる。Bot (bot/src/tasks/notify.rs) と同じく `NonZeroU64` で判定する。
/// 分析情報 (`admin_analytics`) の「通知先設定済みギルド」も同じ判定を使う
pub fn is_sendable_channel(channel_id: &str) -> bool {
    channel_id.parse::<std::num::NonZeroU64>().is_ok()
}

/// 1 件の予定について、Bot が `[day_start, day_end)` に送る通知の数
fn count_fired_between(
    event: &EventTiming,
    raw_notifications: &serde_json::Value,
    notify_at_start: bool,
    all_day_times: &AllDayTimes,
    day_start: NaiveDateTime,
    day_end: NaiveDateTime,
) -> usize {
    // 終日予定の丸めと通知時刻・開始時刻の通知の追加・同じ分数のものの統合・計算できない通知の除外は
    // すべて Notification::fire_times に一本化してある (Bot と数え方を揃えるため)
    Notification::fire_times(event, raw_notifications, notify_at_start, all_day_times)
        .into_iter()
        .filter(|&fire| fire >= day_start && fire < day_end)
        .count()
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDateTime;
    use serde_json::{Value, json};

    use super::{AllDayTimes, EventTiming, count_fired_between, is_sendable_channel};

    fn dt(s: &str) -> NaiveDateTime {
        s.parse().unwrap()
    }

    fn timing(start: &str, is_all_day: bool) -> EventTiming {
        EventTiming {
            start_at: dt(start),
            is_all_day,
            created_at: dt("2026-08-01T00:00:00"),
        }
    }

    /// 8/23 の 1 日ぶんを判定窓にする
    fn count(start: &str, is_all_day: bool, notifications: &Value) -> usize {
        count_with(start, is_all_day, notifications, true)
    }

    fn count_with(
        start: &str,
        is_all_day: bool,
        notifications: &Value,
        notify_at_start: bool,
    ) -> usize {
        count_fired_between(
            &timing(start, is_all_day),
            notifications,
            notify_at_start,
            &AllDayTimes::default(),
            dt("2026-08-23T00:00:00"),
            dt("2026-08-24T00:00:00"),
        )
    }

    #[test]
    fn counts_notifications_firing_within_the_day() {
        let notifications = json!([
            // 開始 (8/24 10:00) の 30 分前 = 8/24 09:30 → 今日ではない
            { "num": 30, "unit": "minutes" },
            // 1 日前 = 8/23 10:00 → 今日
            { "num": 1, "unit": "days" },
            // 1 週間前 = 8/17 10:00 → 今日ではない
            { "num": 1, "unit": "weeks" },
            // 24 時間前 = 8/23 10:00 → 今日だが「1 日前」と同じ時刻なので Bot は 1 回しか送らない
            { "num": 24, "unit": "hours" },
        ]);
        assert_eq!(count("2026-08-24T10:00:00", false, &notifications), 1);
    }

    #[test]
    fn ignores_unparseable_and_overflowing_notifications() {
        let notifications = json!([
            "garbage",
            // 桁が大きすぎて日時の演算がオーバーフローする (Bot も送れない)
            { "num": 4294967295u32, "unit": "weeks" },
        ]);
        // 残るのは Bot が必ず送る開始時刻の通知だけ
        assert_eq!(count("2026-08-23T10:00:00", false, &notifications), 1);
        assert_eq!(count("2026-08-24T10:00:00", false, &notifications), 0);
    }

    #[test]
    fn always_counts_the_start_notification_the_bot_adds() {
        // 設定が無くても Bot は開始時刻に通知する
        assert_eq!(count("2026-08-23T10:00:00", false, &json!([])), 1);
        // 保存済みの 0 分前と重複しても 1 回 (Bot も dedup する)
        let zero = json!([{ "num": 0, "unit": "minutes" }]);
        assert_eq!(count("2026-08-23T10:00:00", false, &zero), 1);
    }

    #[test]
    fn skips_the_start_notification_when_the_guild_turned_it_off() {
        // 開始時刻に通知しないギルド (#181) では、設定が無ければ何も送らない
        assert_eq!(
            count_with("2026-08-23T10:00:00", false, &json!([]), false),
            0
        );
        // 事前通知はそのまま数える
        let hour = json!([{ "num": 1, "unit": "hours" }]);
        assert_eq!(count_with("2026-08-23T10:00:00", false, &hour, false), 1);
        assert_eq!(count_with("2026-08-23T10:00:00", false, &hour, true), 2);
    }

    #[test]
    fn rejects_channel_ids_the_bot_cannot_send_to() {
        assert!(is_sendable_channel("782502586817314820"));
        // 旧データや手動修正で入りうる値 (Bot も NonZeroU64 で弾いて送らない)
        assert!(!is_sendable_channel("0"));
        assert!(!is_sendable_channel(""));
        assert!(!is_sendable_channel("general"));
        assert!(!is_sendable_channel("-1"));
    }

    #[test]
    fn all_day_events_fire_from_midnight() {
        let notifications = json!([{ "num": 30, "unit": "minutes" }]);
        // 終日予定の開始は 0:00 に丸められるので、8/24 の予定の 30 分前は 8/23 23:30 = 今日
        assert_eq!(count("2026-08-24T15:30:00", true, &notifications), 1);
        // 終日でなければ 8/24 09:30 なので今日ではない (開始通知も 8/24)
        assert_eq!(count("2026-08-24T15:30:00", false, &notifications), 0);
    }

    #[test]
    fn all_day_events_are_counted_on_the_day_the_chosen_time_falls_on() {
        let nine = AllDayTimes::new(vec![(
            dt("2026-08-01T12:00:00"),
            "09:00:00".parse().unwrap(),
        )]);
        let count = |start| {
            count_fired_between(
                &timing(start, true),
                &json!([{ "num": 1, "unit": "days" }, { "num": 1, "unit": "hours" }]),
                true,
                &nine,
                dt("2026-08-23T00:00:00"),
                dt("2026-08-24T00:00:00"),
            )
        };
        // 今日の予定は 8:00 と 9:00、明日の予定は「1 日前」の 9:00 だけが今日届く
        // (0:00 を基準にすると、明日の予定の「1 時間前」も今日の 23:00 に数えてしまう)
        assert_eq!(count("2026-08-23T00:00:00"), 2);
        assert_eq!(count("2026-08-24T00:00:00"), 1);
    }
}
