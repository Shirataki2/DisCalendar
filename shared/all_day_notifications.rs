//! 終日予定の通知時刻 (#548) と、通知の発火時刻の計算。
//!
//! Bot の通知 (`bot/src/tasks/notify.rs`)・端末への配信直前の確認 (`api/src/push.rs`)・管理コンソールの
//! 集計 (`api/src/models/notifications.rs`) が同じ時刻を出す必要があるので、計算をここに一本化する。
//!
//! ## 規則
//!
//! 終日予定の通知は、予定の初日の 0:00 から「num unit 前」を引いた時刻 (= 基準) に、サーバーが選んだ
//! 時刻 (既定は 0:00) を足した時刻に送る。9:00 なら、開始の通知は当日の 9:00、「1 日前」は前日の 9:00、
//! 「1 時間前」は当日の 8:00 になる。
//!
//! 足す時刻には、**基準が来た時点の設定** (基準より後に作った予定なら、作った時点の設定) を使う。
//! その時点を過ぎた通知の時刻は、そのあと設定を何度変えても動かない。その時点がまだ来ていない通知は、
//! どの時刻を選んでもそれより後に届くので、まだ送っていない。
//! だから、設定を変えた日にも同じ通知が二重に届いたり、抜けたりしない。
//!
//! 利用者から見ると、すでにある予定では「変更した日の分 (当日の通知や「1 日前」) は変更前の時刻のまま、翌日の分から
//! 新しい時刻」、変更の後に作った予定では「すぐに新しい時刻」になる。「1 時間前」のように 1 日に満たない通知は
//! 基準が日の途中に来るので、変更した日のうちに新しい時刻になることも、翌日まで変更前の時刻が残ることもある。

use std::collections::HashMap;

use chrono::{Duration, NaiveDateTime, NaiveTime};
use sqlx::PgExecutor;

/// 発火時刻を決めるのに使う、予定の項目 (`events` の同名の列)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventTiming {
    pub start_at: NaiveDateTime,
    pub is_all_day: bool,
    /// 予定を作った日時。当日の終日予定を作ったときに、作る前の設定で「もう過ぎた」と扱わないために使う
    pub created_at: NaiveDateTime,
}

/// 変更の履歴を残す日数。基準は発火時刻より 24 時間まで手前になり、発火から配信までにも時間が空くので、
/// 直近の基準に対する設定を引けるだけの余裕を持たせる
pub const HISTORY_DAYS: i64 = 3;

/// あるサーバーの「終日予定の通知時刻」の変更履歴 (古い順)。1 度も変えていなければ空で、0:00 を表す
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllDayTimes(Vec<(NaiveDateTime, NaiveTime)>);

impl AllDayTimes {
    /// 変更日時 (JST) と、そのとき選んだ時刻。並び順は問わない
    pub fn new(mut changes: Vec<(NaiveDateTime, NaiveTime)>) -> Self {
        changes.sort_unstable();
        Self(changes)
    }

    /// 今の設定 (最後に選んだ時刻)
    pub fn current(&self) -> NaiveTime {
        self.0.last().map_or(NaiveTime::MIN, |&(_, time)| time)
    }

    /// `moment` の時点で有効だった時刻
    fn at(&self, moment: NaiveDateTime) -> NaiveTime {
        self.0
            .iter()
            .rev()
            .find(|(changed_at, _)| *changed_at <= moment)
            .map_or(NaiveTime::MIN, |&(_, time)| time)
    }
}

/// 予定の `minutes_before` 分前の通知を送る時刻。終日予定なら `times` の時刻を基準に加える。
///
/// 旧版が検証せずに保存した巨大な `num` が残っていることがあり、日時の演算が溢れうる。溢れたら
/// (どのみち計算できない通知として) `None` を返す。ここで panic すると、Bot の通知タスクごと止まって
/// 全サーバーの通知が届かなくなるため
pub fn fire_at(
    event: &EventTiming,
    minutes_before: i64,
    times: &AllDayTimes,
) -> Option<NaiveDateTime> {
    let offset = Duration::try_minutes(minutes_before)?;
    if !event.is_all_day {
        return event.start_at.checked_sub_signed(offset);
    }
    // 終日予定の開始は 0:00 に丸める (web / api / bot 共通の規約。旧データには時刻が残っていることがある)
    let base = event
        .start_at
        .date()
        .and_time(NaiveTime::MIN)
        .checked_sub_signed(offset)?;
    base.checked_add_signed(times.at(base.max(event.created_at)) - NaiveTime::MIN)
}

/// 1 つのサーバーの設定を読む
pub async fn load<'e>(executor: impl PgExecutor<'e>, guild_id: &str) -> sqlx::Result<AllDayTimes> {
    sqlx::query_as(
        "SELECT changed_at, notification_time FROM guild_all_day_notification_times WHERE guild_id = $1",
    )
    .bind(guild_id)
    .fetch_all(executor)
    .await
    .map(AllDayTimes::new)
}

/// 設定を変えたことのある全サーバー分をまとめて読む。返り値に無いサーバーは 0:00
pub async fn load_all<'e>(
    executor: impl PgExecutor<'e>,
) -> sqlx::Result<HashMap<String, AllDayTimes>> {
    let rows: Vec<(String, NaiveDateTime, NaiveTime)> = sqlx::query_as(
        "SELECT guild_id, changed_at, notification_time FROM guild_all_day_notification_times ORDER BY guild_id, changed_at",
    )
    .fetch_all(executor)
    .await?;
    let mut all: HashMap<String, AllDayTimes> = HashMap::new();
    for (guild_id, changed_at, time) in rows {
        all.entry(guild_id).or_default().0.push((changed_at, time));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> NaiveDateTime {
        s.parse().unwrap()
    }

    fn times(changes: &[(&str, &str)]) -> AllDayTimes {
        AllDayTimes::new(
            changes
                .iter()
                .map(|(at, time)| (dt(at), time.parse().unwrap()))
                .collect(),
        )
    }

    const DAY: i64 = 24 * 60;

    /// ずっと前に作った予定の発火時刻
    fn fire_at(
        start_at: NaiveDateTime,
        is_all_day: bool,
        minutes_before: i64,
        times: &AllDayTimes,
    ) -> Option<NaiveDateTime> {
        let event = EventTiming {
            start_at,
            is_all_day,
            created_at: dt("2026-12-01T12:00:00"),
        };
        super::fire_at(&event, minutes_before, times)
    }

    #[test]
    fn timed_events_ignore_the_setting() {
        let start = dt("2027-01-10T10:00:00");
        let nine = times(&[("2026-12-01T12:00:00", "09:00:00")]);
        assert_eq!(fire_at(start, false, 0, &nine), Some(start));
        assert_eq!(
            fire_at(start, false, 30, &nine),
            Some(dt("2027-01-10T09:30:00"))
        );
    }

    #[test]
    fn all_day_events_fire_at_midnight_until_a_time_is_chosen() {
        // 旧データに時刻が残っていても、初日の 0:00 を基準にする
        for start in ["2027-01-10T00:00:00", "2027-01-10T15:30:00"] {
            let fire = |minutes| fire_at(dt(start), true, minutes, &AllDayTimes::default());
            assert_eq!(fire(0), Some(dt("2027-01-10T00:00:00")));
            assert_eq!(fire(60), Some(dt("2027-01-09T23:00:00")));
            assert_eq!(fire(DAY), Some(dt("2027-01-09T00:00:00")));
        }
    }

    #[test]
    fn all_day_events_count_back_from_the_chosen_time() {
        let nine = times(&[("2026-12-01T12:00:00", "09:00:00")]);
        let fire = |minutes| fire_at(dt("2027-01-10T00:00:00"), true, minutes, &nine);
        assert_eq!(fire(0), Some(dt("2027-01-10T09:00:00")));
        assert_eq!(fire(60), Some(dt("2027-01-10T08:00:00")));
        assert_eq!(fire(DAY), Some(dt("2027-01-09T09:00:00")));
        assert_eq!(fire(7 * DAY), Some(dt("2027-01-03T09:00:00")));
    }

    #[test]
    fn a_change_applies_from_the_notifications_of_the_next_day() {
        // 1/10 の 8:00 に 0:00 → 9:00
        let changed = times(&[("2027-01-10T08:00:00", "09:00:00")]);
        let fire = |day: &str, minutes| fire_at(dt(day), true, minutes, &changed);
        // 今日の予定の通知と、明日の予定の「1 日前」は 1/10 0:00 に送信済み。9:00 にもう 1 度は送らない
        assert_eq!(
            fire("2027-01-10T00:00:00", 0),
            Some(dt("2027-01-10T00:00:00"))
        );
        assert_eq!(
            fire("2027-01-11T00:00:00", DAY),
            Some(dt("2027-01-10T00:00:00"))
        );
        // 明日の予定の、まだ送っていない通知は新しい時刻になる
        assert_eq!(
            fire("2027-01-11T00:00:00", 60),
            Some(dt("2027-01-11T08:00:00"))
        );
        assert_eq!(
            fire("2027-01-11T00:00:00", 0),
            Some(dt("2027-01-11T09:00:00"))
        );
    }

    #[test]
    fn moving_the_time_earlier_does_not_drop_the_pending_notification() {
        // 1/10 の 8:00 に 9:00 → 0:00。今日の分は 0:00 に送っていないので、変更前の 9:00 に送る
        let changed = times(&[
            ("2026-12-01T12:00:00", "09:00:00"),
            ("2027-01-10T08:00:00", "00:00:00"),
        ]);
        assert_eq!(
            fire_at(dt("2027-01-10T00:00:00"), true, 0, &changed),
            Some(dt("2027-01-10T09:00:00"))
        );
        assert_eq!(
            fire_at(dt("2027-01-11T00:00:00"), true, 0, &changed),
            Some(dt("2027-01-11T00:00:00"))
        );
    }

    /// 時刻を変えてから作った今日の予定は、変える前の 0:00 ではなく新しい時刻に届く (設定を試すときの操作)
    #[test]
    fn events_created_after_a_change_use_the_new_time_at_once() {
        // 1/10 の 8:30 に 0:00 → 9:00
        let changed = times(&[("2027-01-10T08:30:00", "09:00:00")]);
        let fire = |created_at: &str, start: &str, minutes| {
            let event = EventTiming {
                start_at: dt(start),
                is_all_day: true,
                created_at: dt(created_at),
            };
            super::fire_at(&event, minutes, &changed)
        };
        for (start, minutes) in [("2027-01-10T00:00:00", 0), ("2027-01-11T00:00:00", DAY)] {
            assert_eq!(
                fire("2027-01-10T08:40:00", start, minutes),
                Some(dt("2027-01-10T09:00:00"))
            );
            // 変える前からあった予定は、0:00 の分を送り終えている
            assert_eq!(
                fire("2027-01-10T08:20:00", start, minutes),
                Some(dt("2027-01-10T00:00:00"))
            );
        }
    }

    /// 設定を何度変えても、どの通知もちょうど 1 回だけ届く。
    /// 1 分ごとに「その時点で分かっている履歴」で判定し、送った回数を数える
    #[test]
    fn every_notification_fires_exactly_once_however_often_the_time_changes() {
        let changes = [
            ("2027-01-09T22:30:00", "12:00:00"),
            ("2027-01-10T08:00:00", "09:00:00"),
            ("2027-01-10T08:01:00", "10:00:00"),
            ("2027-01-10T10:00:00", "00:00:00"),
            ("2027-01-10T23:10:30", "23:59:00"),
            ("2027-01-11T12:00:00", "06:30:00"),
        ];
        for start in ["2027-01-10", "2027-01-11", "2027-01-12"] {
            let start = dt(&format!("{start}T00:00:00"));
            for minutes in [0, 5, 30, 60, 90, 15 * 60, DAY, 2 * DAY] {
                let mut sent = vec![];
                let mut last = dt("2027-01-06T00:00:30");
                while last < dt("2027-01-14T00:00:00") {
                    let now = last + Duration::minutes(1);
                    let known: Vec<_> = changes
                        .iter()
                        .copied()
                        .filter(|(at, _)| dt(at) <= now)
                        .collect();
                    let fire = fire_at(start, true, minutes, &times(&known)).unwrap();
                    if fire >= last && fire < now {
                        sent.push(fire);
                    }
                    last = now;
                }
                assert_eq!(sent.len(), 1, "{start} の {minutes} 分前: {sent:?}");
            }
        }
    }

    #[test]
    fn overflowing_values_are_skipped_instead_of_panicking() {
        let start = dt("2027-01-10T00:00:00");
        for is_all_day in [false, true] {
            for minutes in [i64::MAX, i64::MIN, i64::from(u32::MAX) * 7 * DAY] {
                assert_eq!(
                    fire_at(start, is_all_day, minutes, &AllDayTimes::default()),
                    None
                );
            }
        }
    }

    #[test]
    fn current_is_the_latest_change() {
        assert_eq!(AllDayTimes::default().current(), NaiveTime::MIN);
        // 渡す順序には依らない
        let changed = times(&[
            ("2027-01-10T08:00:00", "21:00:00"),
            ("2026-12-01T12:00:00", "09:00:00"),
        ]);
        assert_eq!(changed.current(), "21:00:00".parse().unwrap());
    }
}
