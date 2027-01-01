//! 予定の通知タイミング。
//!
//! DB (`events.notifications JSONB`) には API の入出力と同じ `[{ "num": 30, "unit": "minutes" }]`
//! の形で入っている。旧 Web / 旧 Bot が使っていた `{"key":0,"num":30,"type":"分前"}` の
//! JSON 文字列配列からは #15 のマイグレーションで移行済み。

use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::all_day_notifications::{self, AllDayTimes, EventTiming};
use crate::error::ApiError;

/// `num` の値域 (web の `NOTIFICATION_NUM_MIN` / `NOTIFICATION_NUM_MAX` と同じ)。
/// 予定の作成・更新とサーバー既定値に適用する。ただし予定の更新では、旧実装が検証せずに保存した
/// 値域外の通知が変更前から残っていれば通す (`EventInput::validate_update`、#46)。
/// サーバー既定の事前通知 (#181) は新規作成フォームの初期値になるので、web のフォームが受け付ける
/// 範囲に収めておく (範囲外の初期値が入るとフォームを開いた時点で検証に落ちてしまう)
pub const NOTIFICATION_NUM_MIN: u32 = 1;
pub const NOTIFICATION_NUM_MAX: u32 = 100;

/// 予定開始の「num unit 前」に通知する
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Notification {
    /// 単位ごとの数値 (例: 30 分前なら 30)。保存できるのは [`NOTIFICATION_NUM_MIN`]〜[`NOTIFICATION_NUM_MAX`]。
    /// 旧版で保存された予定は範囲外の値を返すことがあり、更新で同じ通知を送り直すのは許す (#46)
    #[schema(example = 30, minimum = 1, maximum = 100)]
    pub num: u32,
    pub unit: NotificationUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationUnit {
    Minutes,
    Hours,
    Days,
    Weeks,
}

impl NotificationUnit {
    /// 1 単位あたりの分数 (bot/src/models/notifications.rs と同じ)
    fn minutes_per_unit(self) -> i64 {
        match self {
            Self::Minutes => 1,
            Self::Hours => 60,
            Self::Days => 24 * 60,
            Self::Weeks => 7 * 24 * 60,
        }
    }
}

impl Notification {
    /// 「予定の開始から何分前か」。Bot はこの分だけ手前で通知を送る
    /// (bot/src/models/notifications.rs の同名の関数と同じ値)
    pub fn total_minutes(self) -> i64 {
        i64::from(self.num) * self.unit.minutes_per_unit()
    }

    /// DB の JSONB → API 表現。解釈できない要素は無視する。
    ///
    /// 配列でない値や壊れた要素が入っていても予定そのものは読めるようにしている
    /// (DB の CHECK 制約は配列であることしか保証せず、管理コンソールの定型操作や
    /// 手作業での修正で api / bot 以外が書き込む余地があるため)
    pub fn decode_all(raw: &Value) -> Vec<Self> {
        let Some(items) = raw.as_array() else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| Self::deserialize(item).ok())
            .collect()
    }

    /// API 表現 → DB の JSONB
    pub fn encode_all(list: &[Self]) -> Value {
        serde_json::to_value(list).expect("Notification is always serializable")
    }

    /// 同じタイミング (`total_minutes()` が同じ) の通知を最初の 1 件だけ残す。並び順は変えない。
    ///
    /// 「60 分前」と「1 時間前」のような重複は Bot (`dedup_notifications`) が 1 回にまとめて送るので、
    /// 保存しておくと詳細の一覧だけが重複して、何回届くかを誤解させる (#256)。
    /// web のドラッグ移動のように既存の通知をそのまま送り直す経路があるため、エラーにはせず保存前にまとめる
    pub fn unique(list: &[Self]) -> Vec<Self> {
        let mut seen = std::collections::HashSet::new();
        list.iter()
            .copied()
            .filter(|n| seen.insert(n.total_minutes()))
            .collect()
    }

    /// 保存用の JSONB。重複をまとめてから ([`Notification::unique`]) [`Notification::encode_all`] する
    pub fn encode_unique(list: &[Self]) -> Value {
        Self::encode_all(&Self::unique(list))
    }

    /// 通知の一覧が保存できる形か (件数と `num` の値域)。
    /// サーバー既定の事前通知 (#181) の入力検証に使う。`what` はエラーメッセージに入れる項目名
    pub fn validate_list(list: &[Self], what: &str, max_len: usize) -> Result<(), ApiError> {
        if list.len() > max_len {
            return Err(ApiError::BadRequest(format!(
                "at most {max_len} {what} are allowed"
            )));
        }
        if list
            .iter()
            .any(|n| !(NOTIFICATION_NUM_MIN..=NOTIFICATION_NUM_MAX).contains(&n.num))
        {
            return Err(ApiError::BadRequest(format!(
                "{what}: num must be between {NOTIFICATION_NUM_MIN} and {NOTIFICATION_NUM_MAX}"
            )));
        }
        Ok(())
    }

    /// DB の値 → Bot が実際に発火させる「開始の何分前か」の一覧 (昇順・重複なし)。
    ///
    /// Bot (bot/src/tasks/notify.rs の `notify_for_event`) の扱いに合わせる:
    ///
    /// - 解釈できない要素は捨てる ([`Notification::decode_all`])
    /// - `notify_at_start` (ギルド設定 `guild_config.notify_at_start`、#181) が true なら、
    ///   保存済みの設定に関係なく**開始時刻 (0 分前) の通知を送る**。false なら足さない
    ///   (保存済みの「0 分前」はそのまま残る)
    /// - `total_minutes()` が同じもの (「60 分前」と「1 時間前」、保存済みの「0 分前」と
    ///   開始時刻通知など) は 1 回にまとめる (`dedup_notifications`)
    ///
    /// 通知の数を数える側 (`admin_stats` の今日の通知予定数、`admin_analytics` の内訳) が
    /// それぞれ同じ規則を書き写すとずれるので、ここに一本化する
    pub fn fire_minutes(raw: &Value, notify_at_start: bool) -> Vec<i64> {
        let mut minutes: Vec<i64> = Self::decode_all(raw)
            .into_iter()
            .map(Self::total_minutes)
            // Bot はギルド設定が許す限り、保存済みの設定に関係なく開始時刻の通知を送る
            .chain(notify_at_start.then_some(0))
            .collect();
        minutes.sort_unstable();
        minutes.dedup();
        minutes
    }

    /// その予定について Bot が実際に送る通知の発火時刻 ([`Notification::fire_minutes`] の順、発火が遅い順)。
    /// 終日予定は 0:00 に丸め、`times` (サーバーの「終日予定の通知時刻」、#548) を加える。
    /// 計算は Bot と共有の [`all_day_notifications::fire_at`]
    ///
    /// 旧実装が保存した値域外の `num` が残っている (#46 以降も更新で引き継がれる) ので、`total_minutes()` に直した時点や
    /// 開始からの減算で溢れることがある。Bot はそれを送れないので、ここでも除く。
    /// 設定を変えた日は「1 時間前」と開始の通知が同じ時刻になることがあり、Bot は 1 回にまとめるので、ここでもまとめる。
    /// `notify_at_start` が true なら**開始時刻の通知は必ず計算できるため、戻り値は必ず 1 件以上**になる
    pub fn fire_times(
        event: &EventTiming,
        raw: &Value,
        notify_at_start: bool,
        times: &AllDayTimes,
    ) -> Vec<NaiveDateTime> {
        let mut seen = std::collections::HashSet::new();
        Self::fire_minutes(raw, notify_at_start)
            .into_iter()
            .filter_map(|minutes| all_day_notifications::fire_at(event, minutes, times))
            .filter(|fire| seen.insert(*fire))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDateTime;
    use serde_json::json;

    use super::*;

    fn timing(start_at: NaiveDateTime, is_all_day: bool) -> EventTiming {
        EventTiming {
            start_at,
            is_all_day,
            created_at: "2026-08-01T00:00:00".parse().unwrap(),
        }
    }

    #[test]
    fn decodes_the_stored_json() {
        let raw = json!([
            { "num": 1, "unit": "days" },
            { "num": 30, "unit": "minutes" },
        ]);
        assert_eq!(
            Notification::decode_all(&raw),
            vec![
                Notification {
                    num: 1,
                    unit: NotificationUnit::Days
                },
                Notification {
                    num: 30,
                    unit: NotificationUnit::Minutes
                },
            ]
        );
    }

    #[test]
    fn skips_unparseable_entries() {
        let raw = json!([
            "garbage",
            { "num": -1, "unit": "minutes" },
            { "num": 2, "unit": "years" },
            { "num": 2, "unit": "hours" },
        ]);
        assert_eq!(
            Notification::decode_all(&raw),
            vec![Notification {
                num: 2,
                unit: NotificationUnit::Hours
            }]
        );
    }

    #[test]
    fn keeps_entries_that_carry_unknown_fields() {
        // 将来この JSON を拡張しても (#93 のメンション先など)、古い api が予定を読めなくならないこと
        let raw = json!([{ "num": 30, "unit": "minutes", "mention": "@everyone" }]);
        assert_eq!(
            Notification::decode_all(&raw),
            vec![Notification {
                num: 30,
                unit: NotificationUnit::Minutes
            }]
        );
    }

    #[test]
    fn treats_non_array_values_as_empty() {
        assert!(Notification::decode_all(&json!(null)).is_empty());
        assert!(Notification::decode_all(&json!({ "num": 30, "unit": "minutes" })).is_empty());
    }

    #[test]
    fn encodes_in_the_api_representation() {
        let list = [
            Notification {
                num: 1,
                unit: NotificationUnit::Weeks,
            },
            Notification {
                num: 15,
                unit: NotificationUnit::Minutes,
            },
        ];
        assert_eq!(
            Notification::encode_all(&list),
            json!([
                { "num": 1, "unit": "weeks" },
                { "num": 15, "unit": "minutes" },
            ])
        );
    }

    #[test]
    fn unique_keeps_the_first_of_each_firing_time() {
        let n = |num, unit| Notification { num, unit };
        let list = [
            n(60, NotificationUnit::Minutes),
            n(1, NotificationUnit::Days),
            n(1, NotificationUnit::Hours),
            n(0, NotificationUnit::Minutes),
            n(24, NotificationUnit::Hours),
            n(0, NotificationUnit::Minutes),
            n(1, NotificationUnit::Weeks),
        ];
        assert_eq!(
            Notification::unique(&list),
            vec![
                n(60, NotificationUnit::Minutes),
                n(1, NotificationUnit::Days),
                n(0, NotificationUnit::Minutes),
                n(1, NotificationUnit::Weeks),
            ]
        );
        // 重複が無ければそのまま
        assert_eq!(Notification::unique(&list[..2]), list[..2].to_vec());
        // 発火する分の一覧 (Bot の配信と同じ規則) は、まとめる前後で変わらない
        let raw = Notification::encode_all(&list);
        for notify_at_start in [true, false] {
            assert_eq!(
                Notification::fire_minutes(&Notification::encode_unique(&list), notify_at_start),
                Notification::fire_minutes(&raw, notify_at_start),
            );
        }
    }

    #[test]
    fn roundtrip() {
        let list = [
            Notification {
                num: 3,
                unit: NotificationUnit::Days,
            },
            Notification {
                num: 0,
                unit: NotificationUnit::Minutes,
            },
        ];
        assert_eq!(
            Notification::decode_all(&Notification::encode_all(&list)),
            list
        );
    }

    #[test]
    fn fire_minutes_follows_the_bot_rules() {
        let raw = json!([
            { "num": 60, "unit": "minutes" },
            // 「60 分前」と発火時刻が同じ (Bot は 1 回にまとめる)
            { "num": 1, "unit": "hours" },
            // 保存済みの 0 分前は、必ず送られる開始時刻通知と同じ
            { "num": 0, "unit": "minutes" },
            { "num": 1, "unit": "days" },
            "garbage",
        ]);
        assert_eq!(Notification::fire_minutes(&raw, true), vec![0, 60, 1440]);
        // 開始時刻に通知しないギルド (#181) では 0 分前を足さないが、保存済みの 0 分前は残る
        assert_eq!(Notification::fire_minutes(&raw, false), vec![0, 60, 1440]);
        let without_zero = json!([{ "num": 60, "unit": "minutes" }]);
        assert_eq!(Notification::fire_minutes(&without_zero, false), vec![60]);
    }

    #[test]
    fn fire_minutes_always_contains_the_start_notification() {
        assert_eq!(Notification::fire_minutes(&json!([]), true), vec![0]);
        assert_eq!(
            Notification::fire_minutes(&json!(["garbage"]), true),
            vec![0]
        );
    }

    #[test]
    fn fire_minutes_can_be_empty_when_start_notifications_are_off() {
        assert!(Notification::fire_minutes(&json!([]), false).is_empty());
        assert!(Notification::fire_minutes(&json!(["garbage"]), false).is_empty());
    }

    #[test]
    fn fire_times_drop_notifications_that_cannot_be_computed() {
        let start: NaiveDateTime = "2026-08-25T10:00:00".parse().unwrap();
        let raw = json!([
            { "num": 30, "unit": "minutes" },
            // 分に直した時点で chrono の Duration に収まらない (Bot も送れない)
            { "num": 4294967295u32, "unit": "weeks" },
        ]);
        // 30 分前と、必ず送られる開始時刻の通知だけが残る
        assert_eq!(
            Notification::fire_times(&timing(start, false), &raw, true, &AllDayTimes::default()),
            vec![start, "2026-08-25T09:30:00".parse().unwrap()]
        );
    }

    #[test]
    fn fire_times_round_all_day_events_to_midnight() {
        let start: NaiveDateTime = "2026-08-25T15:30:00".parse().unwrap();
        let raw = json!([{ "num": 30, "unit": "minutes" }]);
        assert_eq!(
            Notification::fire_times(&timing(start, true), &raw, true, &AllDayTimes::default()),
            vec![
                "2026-08-25T00:00:00".parse().unwrap(),
                "2026-08-24T23:30:00".parse().unwrap(),
            ]
        );
    }

    #[test]
    fn fire_times_use_the_all_day_time_and_merge_the_same_moment() {
        let start: NaiveDateTime = "2026-08-25T00:00:00".parse().unwrap();
        let raw = json!([{ "num": 1, "unit": "hours" }]);
        let change = |at: &str, time: &str| (at.parse().unwrap(), time.parse().unwrap());
        let nine = AllDayTimes::new(vec![change("2026-08-01T12:00:00", "09:00:00")]);
        assert_eq!(
            Notification::fire_times(&timing(start, true), &raw, true, &nine),
            vec![
                "2026-08-25T09:00:00".parse().unwrap(),
                "2026-08-25T08:00:00".parse().unwrap(),
            ]
        );
        // 前日の 23:30 に 9:00 → 8:00 と変えると、「1 時間前」(変更前の 9:00 から) と当日の通知 (8:00) が重なる
        let changed = AllDayTimes::new(vec![
            change("2026-08-01T12:00:00", "09:00:00"),
            change("2026-08-24T23:30:00", "08:00:00"),
        ]);
        assert_eq!(
            Notification::fire_times(&timing(start, true), &raw, true, &changed),
            vec!["2026-08-25T08:00:00".parse().unwrap()]
        );
    }

    #[test]
    fn converts_to_minutes_before_start() {
        let minutes = |num, unit| Notification { num, unit }.total_minutes();
        assert_eq!(minutes(30, NotificationUnit::Minutes), 30);
        assert_eq!(minutes(2, NotificationUnit::Hours), 120);
        assert_eq!(minutes(1, NotificationUnit::Days), 1440);
        assert_eq!(minutes(1, NotificationUnit::Weeks), 10080);
        assert_eq!(minutes(0, NotificationUnit::Minutes), 0);
    }

    #[test]
    fn validate_list_checks_count_and_num_range() {
        let n = |num| Notification {
            num,
            unit: NotificationUnit::Minutes,
        };
        assert!(Notification::validate_list(&[], "notifications", 10).is_ok());
        assert!(Notification::validate_list(&[n(1), n(100)], "notifications", 10).is_ok());
        assert!(Notification::validate_list(&[n(0)], "notifications", 10).is_err());
        assert!(Notification::validate_list(&[n(101)], "notifications", 10).is_err());
        assert!(Notification::validate_list(&[n(1); 11], "notifications", 10).is_err());
        assert!(Notification::validate_list(&[n(1); 10], "notifications", 10).is_ok());
    }

    #[test]
    fn json_representation_uses_snake_case_units() {
        let json = serde_json::to_string(&Notification {
            num: 2,
            unit: NotificationUnit::Hours,
        })
        .unwrap();
        assert_eq!(json, r#"{"num":2,"unit":"hours"}"#);
    }
}
