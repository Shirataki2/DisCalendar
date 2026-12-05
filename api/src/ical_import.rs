//! ICS ファイルの解析と、DisCalendar の予定入力への変換。
//!
//! ファイル取り込みと外部カレンダー購読で変換規則を共有できるよう、HTTP や DB には依存させない。

use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, Duration, FixedOffset, NaiveDate, NaiveDateTime};
use mailrs_ical::{CalDateTime, EventStatus, ParsedInvite, RawComponent, VTimezone};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    models::{
        events::{DESCRIPTION_MAX_CHARS, EventInput, NAME_MAX_CHARS},
        now_jst,
    },
    recurrence::{self, Ending, Rule},
    recurring::ChangeScope,
};

pub const ICS_MAX_BYTES: usize = 1024 * 1024;
pub const IMPORT_MAX_EVENTS: usize = 200;
pub const IMPORT_MAX_OCCURRENCES: usize = 10_000;

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct ImportEventInput {
    #[schema(example = "大会日程")]
    pub name: String,
    pub description: Option<String>,
    #[schema(example = "#2196F3")]
    pub color: String,
    pub is_all_day: bool,
    #[schema(example = "2026-10-01T10:00:00")]
    pub start_at: NaiveDateTime,
    #[schema(example = "2026-10-01T11:00:00")]
    pub end_at: NaiveDateTime,
    #[serde(default, rename = "recurrence_rule")]
    #[schema(value_type = Option<Object>)]
    pub recurrence: Option<Rule>,
}

impl ImportEventInput {
    pub fn to_event_input(&self) -> EventInput {
        EventInput {
            recurrence: self.recurrence.clone(),
            scope: ChangeScope::This,
            expected_series_version: None,
            name: self.name.clone(),
            description: self.description.clone(),
            location: None,
            notifications: Vec::new(),
            notification_mentions: Some(Vec::new()),
            color: self.color.clone(),
            is_all_day: self.is_all_day,
            start_at: self.start_at,
            end_at: self.end_at,
            discord_scheduled_event: Some(false),
            discord_scheduled_event_channel_id: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ParsedImportEvent {
    /// ファイル内の VEVENT の位置 (1 始まり)
    pub source_index: usize,
    pub event: ImportEventInput,
    /// `name` / `description` のうち上限に合わせて切り詰めた項目
    pub truncated_fields: Vec<String>,
    /// 初回保存時に実体化される予定数の見込み
    pub estimated_occurrences: usize,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SkippedImport {
    pub reason: String,
    pub count: usize,
}

#[derive(Debug)]
pub struct ParsedCalendar {
    pub events: Vec<ParsedImportEvent>,
    pub total_count: usize,
    pub skipped: Vec<SkippedImport>,
    /// 外部購読では夏時間を保つため、JST 変換前の繰り返し条件も保持する。
    pub sources: BTreeMap<usize, SourceRecurrence>,
    pub vtimezones: Vec<VTimezone>,
}

#[derive(Debug)]
pub struct SourceRecurrence {
    pub start: CalDateTime,
    pub duration: Option<Duration>,
    pub duration_days: i64,
    pub rule: Option<String>,
}

fn skip(counts: &mut BTreeMap<&'static str, usize>, reason: &'static str) {
    *counts.entry(reason).or_default() += 1;
}

/// 構文が壊れたファイルだけをエラーにし、個々の扱えない VEVENT は理由別にスキップする。
pub fn parse(contents: &str) -> Result<ParsedCalendar, String> {
    parse_calendar(contents, false)
}

/// 購読は保存用の JST ルールに変えず、元の壁時計で繰り返しを検証する。
pub fn parse_subscription(contents: &str) -> Result<ParsedCalendar, String> {
    parse_calendar(contents, true)
}

fn parse_calendar(contents: &str, subscription: bool) -> Result<ParsedCalendar, String> {
    if contents.len() > ICS_MAX_BYTES {
        return Err("ICS ファイルは 1 MiB 以下にしてください".into());
    }
    let root = mailrs_ical::parse::parse_calendar(contents)
        .map_err(|error| format!("ICS ファイルを解析できません: {error:?}"))?;
    let RawComponent {
        name,
        properties,
        children,
    } = root;
    let (event_components, timezone_components): (Vec<_>, Vec<_>) = children
        .into_iter()
        .filter(|child| {
            child.name.eq_ignore_ascii_case("VEVENT")
                || child.name.eq_ignore_ascii_case("VTIMEZONE")
        })
        .partition(|child| child.name.eq_ignore_ascii_case("VEVENT"));
    let total_count = event_components.len();

    let mut lifted = Vec::with_capacity(total_count);
    let mut exceptional_uids = HashSet::new();
    let mut counts = BTreeMap::new();
    let mut calendar = RawComponent {
        name,
        properties,
        children: Vec::with_capacity(1),
    };
    let mut first_valid_event = None;
    for (index, event) in event_components.into_iter().enumerate() {
        calendar.children.clear();
        calendar.children.push(event);
        match mailrs_ical::semantics::lift(&calendar) {
            Ok(invite) => {
                first_valid_event.get_or_insert_with(|| calendar.children[0].clone());
                if invite.recurrence_id.is_some()
                    || !invite.exdate.is_empty()
                    || !invite.rdate.is_empty()
                {
                    exceptional_uids.insert(invite.uid.clone());
                }
                let days = calendar.children[0]
                    .properties
                    .iter()
                    .find(|property| property.name.eq_ignore_ascii_case("DURATION"))
                    .and_then(|property| {
                        let date = property
                            .value
                            .trim_start_matches('+')
                            .strip_prefix('P')?
                            .split('T')
                            .next()?;
                        if let Some(weeks) = date.strip_suffix('W') {
                            weeks.parse::<i64>().ok()?.checked_mul(7)
                        } else {
                            date.strip_suffix('D')?.parse::<i64>().ok()
                        }
                    })
                    .unwrap_or(0);
                lifted.push((index + 1, invite, days));
            }
            Err(_) => skip(&mut counts, "invalid_event"),
        }
    }
    let vtimezones = match first_valid_event {
        Some(event) if !timezone_components.is_empty() => {
            calendar.children = std::iter::once(event).chain(timezone_components).collect();
            match mailrs_ical::semantics::lift(&calendar) {
                Ok(invite) => invite.vtimezones,
                Err(_) => {
                    for _ in 0..lifted.len() {
                        skip(&mut counts, "invalid_event");
                    }
                    lifted.clear();
                    Vec::new()
                }
            }
        }
        _ => Vec::new(),
    };

    let mut events = Vec::new();
    let mut sources = BTreeMap::new();
    for (source_index, invite, duration_days) in lifted {
        let reason = if exceptional_uids.contains(&invite.uid) {
            Some("recurrence_exceptions")
        } else if invite.status == Some(EventStatus::Cancelled) {
            Some("cancelled")
        } else {
            None
        };
        if let Some(reason) = reason {
            skip(&mut counts, reason);
            continue;
        }
        let source = SourceRecurrence {
            start: invite.dtstart.clone(),
            duration: invite.duration,
            duration_days,
            rule: invite.rrule.clone(),
        };
        match convert(source_index, invite, &vtimezones, subscription) {
            Ok(event) => {
                sources.insert(source_index, source);
                events.push(event);
            }
            Err(reason) => skip(&mut counts, reason),
        }
    }

    Ok(ParsedCalendar {
        events,
        total_count,
        skipped: counts
            .into_iter()
            .map(|(reason, count)| SkippedImport {
                reason: reason.to_owned(),
                count,
            })
            .collect(),
        sources,
        vtimezones,
    })
}

fn convert(
    source_index: usize,
    invite: ParsedInvite,
    vtimezones: &[VTimezone],
    subscription: bool,
) -> Result<ParsedImportEvent, &'static str> {
    let (start_at, end_at, is_all_day) = convert_dates(&invite, vtimezones)?;
    let source_start = source_local(&invite.dtstart)?;
    let recurrence_start = if subscription { source_start } else { start_at };
    let recurrence = invite
        .rrule
        .as_deref()
        .map(|raw| parse_rule_inner(raw, recurrence_start, subscription, source_start))
        .transpose()
        .map_err(|_| "unsupported_recurrence")?;

    // うるう日前後を時差でまたぐ条件は、JSTの固定月日では同じ開催日を再現できない。
    if matches!(recurrence, Some(Rule::Yearly { .. }))
        && source_start.date() != start_at.date()
        && ((source_start.month() == 2 && source_start.day() == 29)
            || (source_start.month() == 2
                && source_start.day() == 28
                && start_at.date() > source_start.date())
            || (source_start.month() == 3
                && source_start.day() == 1
                && start_at.date() < source_start.date()))
        && !subscription
    {
        return Err("unsupported_recurrence");
    }

    let mut truncated_fields = Vec::new();
    let name = truncate(
        &invite.summary,
        NAME_MAX_CHARS,
        &mut truncated_fields,
        "name",
    );
    if name.trim().is_empty() {
        return Err("missing_title");
    }
    let description = invite.description.as_deref().map(|value| {
        truncate(
            value,
            DESCRIPTION_MAX_CHARS,
            &mut truncated_fields,
            "description",
        )
    });
    let event = ImportEventInput {
        name,
        description,
        color: "#2196F3".into(),
        is_all_day,
        start_at,
        end_at,
        recurrence,
    };
    let estimated_occurrences = if subscription {
        // 購読は保存しないため、実体化する件数の見積もりは不要。
        0
    } else {
        estimate_occurrences(&event).map_err(|_| "unsupported_recurrence")?
    };
    Ok(ParsedImportEvent {
        source_index,
        event,
        truncated_fields,
        estimated_occurrences,
    })
}

fn truncate(value: &str, max: usize, fields: &mut Vec<String>, field: &str) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    fields.push(field.to_owned());
    value.chars().take(max).collect()
}

fn convert_dates(
    invite: &ParsedInvite,
    vtimezones: &[VTimezone],
) -> Result<(NaiveDateTime, NaiveDateTime, bool), &'static str> {
    match invite.dtstart {
        CalDateTime::Date(start) => {
            let end = match invite.dtend.as_ref() {
                Some(CalDateTime::Date(exclusive)) => exclusive.pred_opt().ok_or("invalid_date")?,
                Some(_) => return Err("invalid_date"),
                None => invite
                    .duration
                    .map(|duration| {
                        start
                            .checked_add_signed(duration - Duration::days(1))
                            .ok_or("invalid_date")
                    })
                    .transpose()?
                    .unwrap_or(start),
            };
            if end < start {
                return Err("invalid_date");
            }
            Ok((midnight(start)?, midnight(end)?, true))
        }
        _ => {
            let start = to_jst(&invite.dtstart, vtimezones)?;
            let end = match invite.dtend.as_ref() {
                Some(CalDateTime::Date(_)) => return Err("invalid_date"),
                Some(value) => to_jst(value, vtimezones)?,
                None => invite
                    .duration
                    .and_then(|duration| start.checked_add_signed(duration))
                    .unwrap_or(start),
            };
            if end < start {
                return Err("invalid_date");
            }
            Ok((start, end, false))
        }
    }
}

fn midnight(date: NaiveDate) -> Result<NaiveDateTime, &'static str> {
    date.and_hms_opt(0, 0, 0).ok_or("invalid_date")
}

pub(crate) fn source_local(value: &CalDateTime) -> Result<NaiveDateTime, &'static str> {
    match value {
        CalDateTime::Floating(local) | CalDateTime::Zoned { local, .. } => Ok(*local),
        CalDateTime::Utc(utc) => Ok(utc.naive_utc()),
        CalDateTime::Date(date) => midnight(*date),
    }
}

pub(crate) fn to_jst(
    value: &CalDateTime,
    vtimezones: &[VTimezone],
) -> Result<NaiveDateTime, &'static str> {
    match value {
        CalDateTime::Floating(value) => Ok(*value),
        CalDateTime::Date(date) => midnight(*date),
        _ => {
            let utc = mailrs_ical::vtimezone::caldatetime_to_utc(value, vtimezones)
                .ok_or("unknown_timezone")?;
            Ok(utc
                .with_timezone(&FixedOffset::east_opt(9 * 3600).expect("JST offset is valid"))
                .naive_local())
        }
    }
}

fn parse_rule_inner(
    raw: &str,
    start: NaiveDateTime,
    defer_until: bool,
    source_start: NaiveDateTime,
) -> Result<Rule, String> {
    let mut parts = BTreeMap::new();
    for part in raw.split(';') {
        let (key, value) = part
            .split_once('=')
            .ok_or_else(|| "繰り返し条件を解釈できません".to_owned())?;
        let key = key.to_ascii_uppercase();
        if parts.insert(key, value.to_ascii_uppercase()).is_some() {
            return Err("繰り返し条件を解釈できません".into());
        }
    }
    let allowed = [
        "FREQ",
        "INTERVAL",
        "BYDAY",
        "BYMONTHDAY",
        "BYMONTH",
        "COUNT",
        "UNTIL",
        "WKST",
    ];
    if parts.keys().any(|key| !allowed.contains(&key.as_str())) {
        return Err("対応していない繰り返し条件です".into());
    }
    if parts.contains_key("BYMONTH") && parts.get("FREQ").map(String::as_str) != Some("YEARLY") {
        return Err("対応していない繰り返し条件です".into());
    }
    let interval = parts
        .get("INTERVAL")
        .map(|value| value.parse::<u8>())
        .transpose()
        .map_err(|_| "繰り返し間隔が不正です")?
        .unwrap_or(1);
    let mut rule = match parts.get("FREQ").map(String::as_str) {
        Some("YEARLY")
            if interval == 1
                && !parts.contains_key("BYDAY")
                && (!parts.contains_key("BYMONTHDAY") || parts.contains_key("BYMONTH"))
                && parts.get("BYMONTH").is_none_or(|value| {
                    value.parse::<u32>().ok() == Some(source_start.month())
                })
                && parts
                    .get("BYMONTHDAY")
                    .is_none_or(|value| value.parse::<u32>().ok() == Some(source_start.day())) =>
        {
            Rule::Yearly { end: Ending::Never }
        }
        Some("DAILY")
            if interval == 1
                && !parts.contains_key("BYDAY")
                && !parts.contains_key("BYMONTHDAY") =>
        {
            Rule::Daily { end: Ending::Never }
        }
        Some("WEEKLY") if matches!(interval, 1 | 2) && !parts.contains_key("BYMONTHDAY") => {
            if interval == 2 && parts.get("WKST").is_some_and(|value| value != "MO") {
                return Err("隔週の週開始曜日は月曜だけに対応しています".into());
            }
            let weekdays = match parts.get("BYDAY") {
                Some(value) => value
                    .split(',')
                    .map(parse_weekday)
                    .collect::<Result<Vec<_>, _>>()?,
                None => vec![start.weekday().num_days_from_monday() as u8],
            };
            if interval == 1 {
                Rule::Weekly {
                    weekdays,
                    end: Ending::Never,
                }
            } else {
                Rule::Biweekly {
                    weekdays,
                    end: Ending::Never,
                }
            }
        }
        Some("MONTHLY") if interval == 1 => match (parts.get("BYMONTHDAY"), parts.get("BYDAY")) {
            (None, None) => Rule::MonthlyDate {
                days: vec![start.day() as u8],
                end: Ending::Never,
            },
            (Some(days), None) => Rule::MonthlyDate {
                days: days
                    .split(',')
                    .map(str::parse)
                    .collect::<Result<_, _>>()
                    .map_err(|_| "毎月の日付が不正です")?,
                end: Ending::Never,
            },
            (None, Some(days)) => {
                let (nths, weekdays) = parse_monthly_byday(days)?;
                Rule::MonthlyWeekday {
                    nths,
                    weekdays,
                    end: Ending::Never,
                }
            }
            _ => return Err("対応していない毎月の繰り返し条件です".into()),
        },
        _ => return Err("対応していない繰り返し条件です".into()),
    };
    if defer_until && let Some(until) = parts.get("UNTIL") {
        if parts.contains_key("COUNT") {
            return Err("COUNT と UNTIL は同時に指定できません".into());
        }
        parse_until(until)?;
    } else {
        apply_ending(&mut rule, parts.get("COUNT"), parts.get("UNTIL"), start)?;
    }
    rule.rrule(start)?;
    Ok(rule)
}

pub(crate) fn parse_until(value: &str) -> Result<(NaiveDateTime, bool), String> {
    let utc = value.ends_with('Z');
    let date = if utc {
        NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%SZ").ok()
    } else if value.len() == 8 {
        NaiveDate::parse_from_str(value, "%Y%m%d")
            .ok()
            .and_then(|date| date.and_hms_opt(23, 59, 59))
    } else {
        NaiveDateTime::parse_from_str(value, "%Y%m%dT%H%M%S").ok()
    };
    Ok((date.ok_or("繰り返し終了日が不正です")?, utc))
}

fn search_span(rule: &Rule) -> Duration {
    // 2100年などはうるう年でなく、2月29日の開催間隔が最大8年になる。
    Duration::days(if matches!(rule, Rule::Yearly { .. }) {
        8 * 366
    } else {
        370
    })
}

fn apply_ending(
    rule: &mut Rule,
    count: Option<&String>,
    until: Option<&String>,
    start: NaiveDateTime,
) -> Result<(), String> {
    match (count, until) {
        (Some(_), Some(_)) => Err("COUNT と UNTIL は同時に指定できません".into()),
        (Some(count), None) => {
            *rule.ending_mut().expect("recurring rule has an ending") = Ending::Count {
                count: count.parse().map_err(|_| "繰り返し回数が不正です")?,
            };
            Ok(())
        }
        (None, Some(until)) => {
            let (boundary, utc) = parse_until(until)?;
            let boundary = if utc {
                boundary
                    .checked_add_signed(Duration::hours(9))
                    .ok_or("繰り返し終了日が不正です")?
            } else {
                boundary
            };
            let from = boundary
                .checked_sub_signed(search_span(rule))
                .unwrap_or(NaiveDateTime::MIN)
                .max(start);
            let to = boundary
                .checked_add_signed(Duration::seconds(1))
                .ok_or("繰り返し終了日が不正です")?;
            let last = recurrence::between(&rule.rrule(start)?, start, from, to)?
                .last()
                .copied()
                .ok_or("繰り返し終了日が開始日時より前です")?;
            *rule.ending_mut().expect("recurring rule has an ending") =
                Ending::Until { date: last.date() };
            Ok(())
        }
        (None, None) => Ok(()),
    }
}

/// `1SU,2SU,3SU` のような第n曜日の並び。週の順番と曜日の全組合せになっている場合だけ対応する。
fn parse_monthly_byday(value: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut pairs = std::collections::BTreeSet::new();
    for day in value.split(',') {
        if day.len() < 3 {
            return Err("対応していない毎月の繰り返し条件です".into());
        }
        let (nth, weekday) = day.split_at(day.len() - 2);
        let nth: u8 = nth.parse().map_err(|_| "毎月の第n曜日が不正です")?;
        pairs.insert((nth, parse_weekday(weekday)?));
    }
    let nths: std::collections::BTreeSet<_> = pairs.iter().map(|(n, _)| *n).collect();
    let weekdays: std::collections::BTreeSet<_> = pairs.iter().map(|(_, d)| *d).collect();
    if pairs.len() != nths.len() * weekdays.len() {
        return Err(
            "週の順番と曜日の組合せになっていない毎月の繰り返し条件には対応していません".into(),
        );
    }
    Ok((nths.into_iter().collect(), weekdays.into_iter().collect()))
}

fn parse_weekday(value: &str) -> Result<u8, String> {
    match value {
        "MO" => Ok(0),
        "TU" => Ok(1),
        "WE" => Ok(2),
        "TH" => Ok(3),
        "FR" => Ok(4),
        "SA" => Ok(5),
        "SU" => Ok(6),
        _ => Err("曜日が不正です".into()),
    }
}

pub fn estimate_occurrences(event: &ImportEventInput) -> Result<usize, String> {
    let Some(rule) = event.recurrence.as_ref().filter(|rule| rule.enabled()) else {
        return Ok(1);
    };
    let text = rule.rrule(event.start_at)?;
    let now = now_jst();
    let overlap = event.end_at - event.start_at
        + if event.is_all_day {
            Duration::days(1)
        } else {
            Duration::zero()
        };
    let from = now.checked_sub_signed(overlap).ok_or("期間が不正です")?;
    let to = now
        .checked_add_signed(Duration::days(recurrence::LOOKAHEAD_DAYS + 1))
        .ok_or("期間が不正です")?;
    let starts = recurrence::between(&text, event.start_at, from.max(event.start_at), to)?;
    Ok(starts.len() + usize::from(!starts.contains(&event.start_at)))
}

pub fn overlaps(
    event: &ImportEventInput,
    start: NaiveDate,
    end: NaiveDate,
) -> Result<bool, String> {
    let range_start = start.and_hms_opt(0, 0, 0).expect("midnight is valid");
    let range_end = end
        .succ_opt()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .unwrap_or(NaiveDateTime::MAX);
    let event_end = if event.is_all_day {
        event
            .end_at
            .checked_add_signed(Duration::days(1))
            .unwrap_or(NaiveDateTime::MAX)
    } else {
        event.end_at
    };
    if event.start_at < range_end && event_end >= range_start {
        return Ok(true);
    }
    let Some(rule) = event.recurrence.as_ref().filter(|rule| rule.enabled()) else {
        return Ok(false);
    };
    let duration = event_end - event.start_at;
    let from = range_start
        .checked_sub_signed(duration)
        .unwrap_or(NaiveDateTime::MIN)
        .max(event.start_at);
    let to = range_end.min(
        range_start
            .checked_add_signed(search_span(rule))
            .unwrap_or(NaiveDateTime::MAX),
    );
    if to <= from {
        return Ok(false);
    }
    Ok(!recurrence::between(&rule.rrule(event.start_at)?, event.start_at, from, to)?.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str =
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:PUBLISH\r\nPRODID:-//test//EN\r\n";
    const FOOTER: &str = "END:VCALENDAR\r\n";

    #[test]
    fn parses_utc_floating_all_day_folding_and_escapes() {
        let ics = format!(
            "{HEADER}BEGIN:VEVENT\r\nUID:utc\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261001T010000Z\r\nDTEND:20261001T020000Z\r\nSUMMARY:Google event\r\nDESCRIPTION:line 1\\nline 2\\, ok\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:floating\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261002T100000\r\nSUMMARY:Apple long title that is fol\r\n ded\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:all-day\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;VALUE=DATE:20261003\r\nDTEND;VALUE=DATE:20261005\r\nSUMMARY:All day\r\nEND:VEVENT\r\n{FOOTER}"
        );
        let parsed = parse(&ics).unwrap();
        assert_eq!(parsed.events.len(), 3);
        assert_eq!(
            parsed.events[0].event.start_at.to_string(),
            "2026-10-01 10:00:00"
        );
        assert_eq!(
            parsed.events[0].event.description.as_deref(),
            Some("line 1\nline 2, ok")
        );
        assert_eq!(
            parsed.events[1].event.start_at.to_string(),
            "2026-10-02 10:00:00"
        );
        assert_eq!(
            parsed.events[2].event.end_at.date().to_string(),
            "2026-10-04"
        );
    }

    #[test]
    fn parses_outlook_timezone_and_supported_recurrence() {
        let ics = format!(
            "{HEADER}BEGIN:VEVENT\r\nUID:outlook\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=Tokyo Standard Time:20261005T190000\r\nDTEND;TZID=Tokyo Standard Time:20261005T200000\r\nRRULE:FREQ=WEEKLY;BYDAY=MO,WE;COUNT=4\r\nSUMMARY:Outlook event\r\nEND:VEVENT\r\n{FOOTER}"
        );
        let parsed = parse(&ics).unwrap();
        let event = &parsed.events[0].event;
        assert_eq!(event.start_at.to_string(), "2026-10-05 19:00:00");
        assert!(matches!(event.recurrence, Some(Rule::Weekly { .. })));
    }

    #[test]
    fn keeps_the_last_occurrence_at_or_before_until() {
        let ics = format!(
            "{HEADER}BEGIN:VEVENT\r\nUID:until\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=Asia/Tokyo:20261001T190000\r\nRRULE:FREQ=DAILY;UNTIL=20261005T000000Z\r\nSUMMARY:Until event\r\nEND:VEVENT\r\n{FOOTER}"
        );
        let parsed = parse(&ics).unwrap();
        assert!(matches!(
            parsed.events[0].event.recurrence,
            Some(Rule::Daily {
                end: Ending::Until { date }
            }) if date == "2026-10-04".parse::<NaiveDate>().unwrap()
        ));

        let before_start = ics.replace("20261005T000000Z", "20260930T000000Z");
        let parsed = parse(&before_start).unwrap();
        assert!(parsed.events.is_empty());
        assert_eq!(parsed.skipped[0].reason, "unsupported_recurrence");
    }

    #[test]
    fn parses_iana_and_embedded_timezones() {
        let ics = format!(
            "{HEADER}BEGIN:VTIMEZONE\r\nTZID:X-CUSTOM\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:iana\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=Asia/Tokyo:20261005T100000\r\nSUMMARY:IANA\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:custom\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;TZID=X-CUSTOM:20261005T100000\r\nSUMMARY:Custom\r\nEND:VEVENT\r\n{FOOTER}"
        );
        let parsed = parse(&ics).unwrap();
        assert_eq!(
            parsed.events[0].event.start_at.to_string(),
            "2026-10-05 10:00:00"
        );
        assert_eq!(
            parsed.events[1].event.start_at.to_string(),
            "2026-10-05 18:00:00"
        );
    }

    #[test]
    fn recurring_event_matches_a_later_date_range() {
        let event = ImportEventInput {
            name: "weekly".into(),
            description: None,
            color: "#2196F3".into(),
            is_all_day: false,
            start_at: "2026-10-05T10:00:00".parse().unwrap(),
            end_at: "2026-10-05T11:00:00".parse().unwrap(),
            recurrence: Some(Rule::Weekly {
                weekdays: vec![0],
                end: Ending::Never,
            }),
        };
        assert!(
            overlaps(
                &event,
                "2026-10-12".parse().unwrap(),
                "2026-10-12".parse().unwrap()
            )
            .unwrap()
        );
        assert!(
            !overlaps(
                &event,
                "2026-10-13".parse().unwrap(),
                "2026-10-13".parse().unwrap()
            )
            .unwrap()
        );
    }

    #[test]
    fn yearly_leap_day_until_and_open_ended_filters_cover_eight_year_gaps() {
        for (year, until, last) in [
            (2028, "20350228", "2032-02-29"),
            (2096, "21030228", "2096-02-29"),
        ] {
            let ics = format!(
                "{HEADER}BEGIN:VEVENT\r\nUID:leap\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;VALUE=DATE:{year}0229\r\nRRULE:FREQ=YEARLY;UNTIL={until}\r\nSUMMARY:Leap day\r\nEND:VEVENT\r\n{FOOTER}"
            );
            let parsed = parse(&ics).unwrap();
            let event = &parsed.events[0].event;
            assert_eq!(
                event.recurrence.as_ref().unwrap().ending(),
                Some(&Ending::Until {
                    date: last.parse().unwrap()
                })
            );
            let mut open = event.clone();
            open.recurrence = Some(Rule::Yearly { end: Ending::Never });
            let from = format!("{}-03-02", year).parse().unwrap();
            assert!(overlaps(&open, from, NaiveDate::MAX).unwrap());
            assert_eq!(overlaps(event, from, NaiveDate::MAX).unwrap(), year != 2096);
            assert!(
                !overlaps(&open, from, format!("{}-02-28", year + 4).parse().unwrap()).unwrap()
            );
        }
    }

    #[test]
    fn yearly_month_and_day_are_checked_before_jst_conversion() {
        for start in ["20261001T180000Z", "TZID=America/New_York:20261001T180000"] {
            let dtstart = if start.starts_with("TZID") {
                format!("DTSTART;{start}")
            } else {
                format!("DTSTART:{start}")
            };
            let ics = format!(
                "{HEADER}BEGIN:VEVENT\r\nUID:utc-yearly\r\nDTSTAMP:20260101T000000Z\r\n{dtstart}\r\nRRULE:FREQ=YEARLY;BYMONTH=10;BYMONTHDAY=1;COUNT=2\r\nSUMMARY:Anniversary\r\nEND:VEVENT\r\n{FOOTER}"
            );
            let parsed = parse(&ics).unwrap();
            let event = &parsed.events[0].event;
            assert_eq!(
                event.start_at.date(),
                "2026-10-02".parse::<NaiveDate>().unwrap()
            );
            assert_eq!(
                recurrence::preview(event.recurrence.as_ref().unwrap(), event.start_at).unwrap()[1]
                    .date(),
                "2027-10-02".parse::<NaiveDate>().unwrap()
            );
            assert_eq!(parse_subscription(&ics).unwrap().events.len(), 1);
            let invalid = ics.replace("BYMONTHDAY=1", "BYMONTHDAY=2");
            assert!(parse(&invalid).unwrap().events.is_empty());
        }
    }

    #[test]
    fn yearly_timezone_shifts_that_change_leap_day_semantics_are_skipped() {
        for dtstart in [
            "DTSTART:20280229T180000Z",
            "DTSTART:20280228T180000Z",
            "DTSTART:20260228T180000Z",
            "DTSTART;TZID=Pacific/Auckland:20260301T010000",
        ] {
            let ics = format!(
                "{HEADER}BEGIN:VEVENT\r\nUID:shifted\r\nDTSTAMP:20260101T000000Z\r\n{dtstart}\r\nRRULE:FREQ=YEARLY\r\nSUMMARY:Leap boundary\r\nEND:VEVENT\r\n{FOOTER}"
            );
            let parsed = parse(&ics).unwrap();
            assert!(parsed.events.is_empty(), "{dtstart}");
            assert_eq!(parsed.skipped[0].reason, "unsupported_recurrence");
            assert_eq!(parse_subscription(&ics).unwrap().events.len(), 1);
        }
    }

    #[test]
    fn imports_fixed_yearly_rules_and_rejects_other_yearly_conditions() {
        for raw in [
            "FREQ=YEARLY",
            "FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29;COUNT=3",
            "FREQ=YEARLY;UNTIL=20360229",
        ] {
            let ics = format!(
                "{HEADER}BEGIN:VEVENT\r\nUID:yearly\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;VALUE=DATE:20280229\r\nRRULE:{raw}\r\nSUMMARY:Birthday\r\nEND:VEVENT\r\n{FOOTER}"
            );
            let parsed = parse(&ics).unwrap();
            assert!(parsed.skipped.is_empty(), "{raw}");
            let event = &parsed.events[0].event;
            assert!(matches!(event.recurrence, Some(Rule::Yearly { .. })));
            assert!(event.is_all_day);
            assert_eq!(
                recurrence::preview(event.recurrence.as_ref().unwrap(), event.start_at).unwrap()[1],
                "2032-02-29T00:00:00".parse().unwrap()
            );
            assert_eq!(parse_subscription(&ics).unwrap().events.len(), 1);
        }
        let start = "2028-02-29T00:00:00".parse().unwrap();
        // YEARLYのBYMONTHDAY単独指定は毎月へ展開され、月日固定の毎年ではない。
        assert!(
            recurrence::between(
                "FREQ=YEARLY;BYMONTHDAY=29",
                start,
                start,
                start + Duration::days(366)
            )
            .unwrap()
            .len()
                > 1
        );
        for raw in [
            "FREQ=YEARLY;BYMONTH=2,3",
            "FREQ=YEARLY;BYMONTHDAY=28,29",
            "FREQ=YEARLY;BYMONTHDAY=29",
            "FREQ=YEARLY;BYMONTH=3",
            "FREQ=YEARLY;BYMONTHDAY=28",
            "FREQ=YEARLY;BYDAY=2MO",
            "FREQ=YEARLY;INTERVAL=2",
            "FREQ=MONTHLY;BYMONTH=2",
        ] {
            assert!(parse_rule_inner(raw, start, false, start).is_err(), "{raw}");
            let ics = format!(
                "{HEADER}BEGIN:VEVENT\r\nUID:unsupported\r\nDTSTAMP:20260101T000000Z\r\nDTSTART;VALUE=DATE:20280229\r\nRRULE:{raw}\r\nSUMMARY:Unsupported\r\nEND:VEVENT\r\n{FOOTER}"
            );
            let parsed = parse(&ics).unwrap();
            assert!(parsed.events.is_empty());
            assert_eq!(parsed.skipped[0].reason, "unsupported_recurrence");
        }
    }

    #[test]
    fn monthly_multiple_values_are_imported() {
        // 2026-11-01は日曜(第1日曜)。
        let start: NaiveDateTime = "2026-11-01T10:00:00".parse().unwrap();
        assert_eq!(
            parse_rule_inner("FREQ=MONTHLY;BYMONTHDAY=15,1,25", start, false, start).unwrap(),
            Rule::MonthlyDate {
                days: vec![15, 1, 25],
                end: Ending::Never
            }
        );
        assert_eq!(
            parse_rule_inner(
                "FREQ=MONTHLY;BYDAY=3SU,1SU,2SU;COUNT=6",
                start,
                false,
                start
            )
            .unwrap(),
            Rule::MonthlyWeekday {
                nths: vec![1, 2, 3],
                weekdays: vec![6],
                end: Ending::Count { count: 6 }
            }
        );
        assert_eq!(
            parse_rule_inner("FREQ=MONTHLY;BYDAY=1SU,1SA,3SA,3SU", start, false, start).unwrap(),
            Rule::MonthlyWeekday {
                nths: vec![1, 3],
                weekdays: vec![5, 6],
                end: Ending::Never
            }
        );
        for raw in [
            // 組合せになっていない・開始日を含まない・最終週指定は対応しない。
            "FREQ=MONTHLY;BYDAY=1SU,3SA",
            "FREQ=MONTHLY;BYMONTHDAY=5,15",
            "FREQ=MONTHLY;BYDAY=-1SU",
            "FREQ=MONTHLY;BYDAY=SU",
        ] {
            assert!(parse_rule_inner(raw, start, false, start).is_err(), "{raw}");
        }
    }

    #[test]
    fn skips_exception_series_and_unsupported_rules() {
        let ics = format!(
            "{HEADER}BEGIN:VEVENT\r\nUID:series\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261001T100000Z\r\nRRULE:FREQ=YEARLY;INTERVAL=2\r\nSUMMARY:Unsupported\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:exception\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261001T100000Z\r\nRRULE:FREQ=DAILY;COUNT=3\r\nEXDATE:20261002T100000Z\r\nSUMMARY:Exception\r\nEND:VEVENT\r\n{FOOTER}"
        );
        let parsed = parse(&ics).unwrap();
        assert!(parsed.events.is_empty());
        assert_eq!(
            parsed.skipped.iter().map(|item| item.count).sum::<usize>(),
            2
        );
    }

    #[test]
    fn enforces_file_size_and_truncates_by_characters() {
        assert!(parse(&"x".repeat(ICS_MAX_BYTES + 1)).is_err());
        let title = "予".repeat(NAME_MAX_CHARS + 1);
        let description = "説".repeat(DESCRIPTION_MAX_CHARS + 1);
        let ics = format!(
            "{HEADER}BEGIN:VEVENT\r\nUID:long\r\nDTSTAMP:20260101T000000Z\r\nDTSTART:20261001T100000\r\nSUMMARY:{title}\r\nDESCRIPTION:{description}\r\nEND:VEVENT\r\n{FOOTER}"
        );
        let parsed = parse(&ics).unwrap();
        let item = &parsed.events[0];
        assert_eq!(item.event.name.chars().count(), NAME_MAX_CHARS);
        assert_eq!(
            item.event.description.as_ref().unwrap().chars().count(),
            DESCRIPTION_MAX_CHARS
        );
        assert_eq!(item.truncated_fields, ["name", "description"]);
    }
}
