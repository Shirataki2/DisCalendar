//! 予定の通知タイミング。
//!
//! DB (`events.notifications JSONB`) には api の入出力と同じ `[{ "num": 30, "unit": "minutes" }]`
//! の形で入っている (#15 で旧 Web / 旧 Bot 由来の JSON 文字列配列から移行した)。
//! api (`api/src/models/notifications.rs`) と同じ読み書きをここでも行い、
//! `/create` で保存した予定を web が読め、web で作った予定を `/list` が読めるようにする。

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 予定開始の「num unit 前」に通知する
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Notification {
    pub num: u32,
    pub unit: NotificationUnit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationUnit {
    Minutes,
    Hours,
    Days,
    Weeks,
}

impl NotificationUnit {
    /// 通知の埋め込みや `/list` の表示に使う日本語の単位
    pub fn label(self) -> &'static str {
        match self {
            Self::Minutes => "分前",
            Self::Hours => "時間前",
            Self::Days => "日前",
            Self::Weeks => "週間前",
        }
    }

    /// 1 単位あたりの分数 (通知タスクが「num unit 前」を分に換算するのに使う)
    fn minutes_per_unit(self) -> i64 {
        match self {
            Self::Minutes => 1,
            Self::Hours => 60,
            Self::Days => 60 * 24,
            Self::Weeks => 60 * 24 * 7,
        }
    }
}

impl Notification {
    pub fn localized(self, locale: crate::i18n::Locale) -> String {
        if locale == crate::i18n::Locale::Ja {
            return self.to_string();
        }
        let unit = match self.unit {
            NotificationUnit::Minutes => "minute",
            NotificationUnit::Hours => "hour",
            NotificationUnit::Days => "day",
            NotificationUnit::Weeks => "week",
        };
        format!(
            "{} {unit}{} before",
            locale.count(self.num),
            if self.num == 1 { "" } else { "s" }
        )
    }

    pub const fn new(num: u32, unit: NotificationUnit) -> Self {
        Self { num, unit }
    }

    /// 予定開始の何分前に通知するか
    pub fn total_minutes(self) -> i64 {
        i64::from(self.num) * self.unit.minutes_per_unit()
    }

    /// DB の JSONB → 構造化した一覧。解釈できない要素は無視する
    /// (api の `Notification::decode_all` と同じ扱い)
    pub fn decode_all(raw: &Value) -> Vec<Self> {
        let Some(items) = raw.as_array() else {
            return Vec::new();
        };
        items
            .iter()
            .filter_map(|item| Self::deserialize(item).ok())
            .collect()
    }

    /// 構造化した一覧 → DB の JSONB
    pub fn encode_all(list: &[Self]) -> Value {
        serde_json::to_value(list).expect("Notification is always serializable")
    }

    /// 同じタイミング (`total_minutes()` が同じ) の通知を最初の 1 件だけ残す。並び順は変えない。
    /// 配信 (`tasks::notify::dedup_notifications`) と同じ規則で、保存・表示を実際に届く通知に揃える
    /// (api の `Notification::unique` と同じ、#256)
    pub fn unique(list: &[Self]) -> Vec<Self> {
        let mut seen = std::collections::HashSet::new();
        list.iter()
            .copied()
            .filter(|n| seen.insert(n.total_minutes()))
            .collect()
    }

    /// 予定の詳細に出す一覧。重複をまとめ、届く順 (開始から遠い順) に並べる (web の
    /// `notificationsInFiringOrder` と同じ、#256)
    pub fn in_firing_order(list: &[Self]) -> Vec<Self> {
        let mut unique = Self::unique(list);
        unique.sort_by_key(|n| std::cmp::Reverse(n.total_minutes()));
        unique
    }
}

/// "30分前" のような表示用文字列
impl fmt::Display for Notification {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.num, self.unit.label())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn decodes_the_stored_json() {
        let raw = json!([
            { "num": 1, "unit": "days" },
            { "num": 30, "unit": "minutes" },
        ]);
        assert_eq!(
            Notification::decode_all(&raw),
            vec![
                Notification::new(1, NotificationUnit::Days),
                Notification::new(30, NotificationUnit::Minutes),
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
            vec![Notification::new(2, NotificationUnit::Hours)]
        );
    }

    #[test]
    fn treats_non_array_values_as_empty() {
        assert!(Notification::decode_all(&json!(null)).is_empty());
        assert!(Notification::decode_all(&json!({ "num": 30, "unit": "minutes" })).is_empty());
    }

    #[test]
    fn encodes_in_the_format_the_api_reads() {
        let list = [
            Notification::new(1, NotificationUnit::Weeks),
            Notification::new(15, NotificationUnit::Minutes),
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
    fn roundtrip() {
        let list = [
            Notification::new(3, NotificationUnit::Days),
            Notification::new(0, NotificationUnit::Minutes),
        ];
        assert_eq!(
            Notification::decode_all(&Notification::encode_all(&list)),
            list
        );
    }

    #[test]
    fn displays_like_the_web() {
        assert_eq!(
            Notification::new(30, NotificationUnit::Minutes).to_string(),
            "30分前"
        );
        assert_eq!(
            Notification::new(2, NotificationUnit::Weeks).to_string(),
            "2週間前"
        );
    }

    #[test]
    fn converts_to_minutes_before_start() {
        assert_eq!(
            Notification::new(30, NotificationUnit::Minutes).total_minutes(),
            30
        );
        assert_eq!(
            Notification::new(2, NotificationUnit::Hours).total_minutes(),
            120
        );
        assert_eq!(
            Notification::new(1, NotificationUnit::Days).total_minutes(),
            1440
        );
        assert_eq!(
            Notification::new(1, NotificationUnit::Weeks).total_minutes(),
            10080
        );
    }

    #[test]
    fn unique_and_firing_order_merge_equal_timings() {
        use NotificationUnit::*;
        let list = [
            Notification::new(1, Days),
            Notification::new(1, Hours),
            Notification::new(2, Hours),
            Notification::new(2, Hours),
            Notification::new(6, Hours),
            Notification::new(60, Minutes),
            Notification::new(24, Hours),
        ];
        assert_eq!(
            Notification::unique(&list),
            vec![
                Notification::new(1, Days),
                Notification::new(1, Hours),
                Notification::new(2, Hours),
                Notification::new(6, Hours),
            ]
        );
        // Issue #256 の表示「1日前・1時間前・2時間前・2時間前・6時間前」は届く順にまとまる
        assert_eq!(
            Notification::in_firing_order(&list),
            vec![
                Notification::new(1, Days),
                Notification::new(6, Hours),
                Notification::new(2, Hours),
                Notification::new(1, Hours),
            ]
        );
    }
}
