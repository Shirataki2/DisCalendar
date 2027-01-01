//! 文章や引数に書かれた日時の読み取り (#293, #544)。`/quick` と「予定にする」で同じ処理を使う。
//!
//! 違う日時が入るくらいなら読み取らない方針。候補が複数ある・日付と曜日が食い違う・過ぎているときは、
//! 推測せずに理由を返す (「予定にする」は空欄、`/quick` はエラーにする)。相対的な日付は実行時の JST が基準。
//!
//! 書き方と期待する結果は `shared/testdata/date_phrases.json` に置く (Web の実装 (#326) でも使う)。

use std::{
    fmt,
    ops::{Range, RangeInclusive},
    sync::LazyLock,
};

use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime};
use regex::{Captures, Match, Regex};

use crate::{
    error::{BotError, UserMessage},
    i18n::Locale,
};

/// 予定に使える年 (旧 Bot の `check_date` と同じ範囲)
pub const YEARS: RangeInclusive<i32> = 1970..=2099;
/// 所要時間 (分)。7 日まで
pub const DURATION_MINUTES: RangeInclusive<i64> = 1..=10080;
const DAY_MINUTES: i64 = 24 * 60;

/// 開始日の 0:00 から数えた時刻。24:00〜29:59 は翌日を指す (`25:00` = 翌日の 1:00)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    hour: u32,
    minute: u32,
}

impl Clock {
    fn new(hour: u32, minute: u32) -> Option<Self> {
        (hour < 30 && minute < 60).then_some(Self { hour, minute })
    }

    /// 「翌1:00」を 25:00 と読む。「翌9:00」のように 29:59 を過ぎるものは表せない
    fn next_day(self) -> Option<Self> {
        match self.hour {
            24.. => Some(self),
            hour => Self::new(hour + 24, self.minute),
        }
    }

    fn minutes(self) -> i64 {
        i64::from(self.hour * 60 + self.minute)
    }

    /// `date` の行に書かれたこの時刻が指す日時
    pub fn on(self, date: NaiveDate) -> Option<NaiveDateTime> {
        date.and_time(NaiveTime::MIN)
            .checked_add_signed(Duration::minutes(self.minutes()))
    }
}

/// `25:00` は書かれたまま出す。入力欄が日付と分かれていても、翌日を指すことが失われない
impl fmt::Display for Clock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:02}:{:02}", self.hour, self.minute)
    }
}

/// 開始時刻と、`21:00〜23:00` のように範囲で書かれていたときの長さ (分)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartTime {
    pub clock: Clock,
    pub minutes: Option<i64>,
}

/// 日付を決められなかった理由
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateProblem {
    Unreadable,
    /// 違う日付が 2 つ以上ある
    Ambiguous,
    /// `2/30` や範囲外の年
    NotExist,
    /// 付いている曜日が、読み取った日付と違う
    Weekday(NaiveDate),
    /// 「今週の土曜」などが過ぎている
    Past,
    /// 英語では `1/9` が 1 月 9 日か 9 月 1 日か決まらない
    MonthDayOrder,
}

/// 時刻を決められなかった理由
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeProblem {
    Unreadable,
    Ambiguous,
    /// `21:60`・`30:00` や、長さが 0 の範囲
    NotExist,
    /// `9:00〜5:00` のように、翌日なのか 12 時間制なのか決まらない範囲
    Backward,
}

impl From<DateProblem> for BotError {
    fn from(problem: DateProblem) -> Self {
        match problem {
            DateProblem::Unreadable => crate::user_error!(
                "日付を読み取れませんでした。今日・土曜・来週の土曜・1/9・1月9日・YYYY-MM-DD のように、日付だけを入力してください",
                "Could not read the date. Enter only a date: today, tomorrow, a weekday such as Saturday, or YYYY-MM-DD."
            ),
            DateProblem::Ambiguous => crate::user_error!(
                "日付の候補が複数あります。1 日だけ入力してください",
                "More than one date was found. Enter a single date."
            ),
            DateProblem::NotExist => crate::user_error!(
                "日付は 1970〜2099 年の実在する日付で入力してください",
                "Enter a date that exists, from 1970 to 2099."
            ),
            DateProblem::Weekday(date) => {
                let date = date.and_time(NaiveTime::MIN);
                Self::User(UserMessage {
                    ja: format!(
                        "日付と曜日が合っていません（{} と読み取りました）。日付か曜日を直してください",
                        Locale::Ja.date_with_weekday(date)
                    ),
                    en: Some(format!(
                        "The date and weekday do not match (the date was read as {}). Correct one of them.",
                        Locale::En.date_with_weekday(date)
                    )),
                })
            }
            DateProblem::Past => crate::user_error!(
                "その日付はもう過ぎています。「来週の土曜」や YYYY-MM-DD で入力してください",
                "That date has already passed. Enter the date as YYYY-MM-DD."
            ),
            DateProblem::MonthDayOrder => crate::user_error!(
                "月と日の順が決まりません。YYYY-MM-DD で入力してください",
                "The order of the month and day is unclear. Enter the date as YYYY-MM-DD."
            ),
        }
    }
}

impl From<TimeProblem> for BotError {
    fn from(problem: TimeProblem) -> Self {
        match problem {
            TimeProblem::Unreadable => crate::user_error!(
                "開始時刻を読み取れませんでした。21:00・21時半・25:00（翌日の 1:00）・21:00〜23:00 のように、24 時間表記の時刻だけを入力してください",
                "Could not read the start time. Enter only a 24-hour time, such as 21:00, 25:00 (1:00 the next day), or 21:00-23:00."
            ),
            TimeProblem::Ambiguous => crate::user_error!(
                "開始時刻の候補が複数あります。1 つだけ入力してください",
                "More than one start time was found. Enter a single time."
            ),
            TimeProblem::NotExist => crate::user_error!(
                "時刻は 00:00〜29:59 で入力してください（24:00 以降は翌日）。範囲の開始と終了は別の時刻にしてください",
                "Enter a time from 00:00 to 29:59 (24:00 and later mean the next day). A range needs different start and end times."
            ),
            TimeProblem::Backward => crate::user_error!(
                "終了時刻が開始時刻より前です。24 時間表記で、翌日の 1:00 は 25:00 のように入力してください",
                "The end time is before the start time. Use 24-hour times, and enter 1:00 the next day as 25:00."
            ),
        }
    }
}

/// 文章から読み取った予定の日時。決められなかった項目は `None`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found {
    pub date: Option<NaiveDate>,
    pub time: Option<Clock>,
    pub minutes: Option<i64>,
}

/// 文章の中から日付・開始時刻・所要時間を探す
pub fn find(text: &str, now: NaiveDateTime, locale: Locale) -> Found {
    let scan = Scan::new(text, now.date(), locale);
    let time = scan.clock().ok();
    let durations: Vec<Option<i64>> = scan.durations().collect();
    let mut ranges = scan.times().filter_map(|time| time.ok()?.minutes);
    let minutes = match durations.as_slice() {
        // どの時刻から始まるか決まらなければ、範囲の長さも決まらない
        [] if time.is_some() => single(ranges).ok().flatten(),
        // 範囲と所要時間が食い違うときは、どちらにも決めない
        [Some(minutes)] if ranges.all(|range| range == *minutes) => Some(*minutes),
        _ => None,
    };
    Found {
        date: scan.date().ok(),
        time,
        minutes,
    }
}

/// 全体が 1 つの日付になっている文字列を読む
pub fn parse_date(
    text: &str,
    now: NaiveDateTime,
    locale: Locale,
) -> Result<NaiveDate, DateProblem> {
    let scan = Scan::new(text, now.date(), locale);
    let date = match single(scan.dates().map(|(_, date)| date.value)) {
        Ok(date) => date.unwrap_or(Err(DateProblem::Unreadable))?,
        Err(Differ) => return Err(DateProblem::Ambiguous),
    };
    // 「土曜以外」のように、ほかにも何か書かれていたら意味が変わりうる
    if scan
        .rest(|token| matches!(token, Token::Date(_)))
        .is_empty()
    {
        Ok(date)
    } else {
        Err(DateProblem::Unreadable)
    }
}

/// 全体が 1 つの時刻、または時刻の範囲になっている文字列を読む
pub fn parse_time(text: &str) -> Result<StartTime, TimeProblem> {
    // 時刻の読み方は今日の日付にも言語にもよらない
    let scan = Scan::new(text, NaiveDate::default(), Locale::Ja);
    let time = match single(scan.times()) {
        Ok(time) => time.unwrap_or(Err(TimeProblem::Unreadable))?,
        Err(Differ) => return Err(TimeProblem::Ambiguous),
    };
    let rest = scan.rest(|token| matches!(token, Token::Time(_)));
    match (rest.as_str(), time.minutes) {
        ("", _) | ("~" | "から", None) | ("まで", Some(_)) => Ok(time),
        _ => Err(TimeProblem::Unreadable),
    }
}

/// 候補に違う値がある
struct Differ;

/// 候補を 1 つに決める。同じ値が繰り返し書かれていても 1 つと数える
fn single<T: PartialEq>(mut items: impl Iterator<Item = T>) -> Result<Option<T>, Differ> {
    let Some(first) = items.next() else {
        return Ok(None);
    };
    if items.all(|item| item == first) {
        Ok(Some(first))
    } else {
        Err(Differ)
    }
}

enum Token {
    Date(DateToken),
    Time(Result<StartTime, TimeProblem>),
    /// 所要時間 (分)。範囲外や小数は `None`
    Duration(Option<i64>),
}

#[derive(Clone, Copy)]
struct DateToken {
    value: Result<NaiveDate, DateProblem>,
    kind: DateKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DateKind {
    /// 今日・明日・曜日・YYYY-MM-DD。#544 より前から読めていた書き方
    Basic,
    /// 曜日も年も付いていない `1/9`。人数の `3/8` と見分けがつかない
    Bare,
    Other,
}

/// 文章に含まれる日時の候補
struct Scan {
    text: String,
    tokens: Vec<(Range<usize>, Token)>,
}

/// 「来週の土曜」の週。月曜始まりで数える (`/list` の「今週」と同じ)。
/// 「翌週」は何の翌週か分からないので `None`
const WEEKS: [(&str, Option<i64>); 10] = [
    ("再来週", Some(2)),
    ("さ来週", Some(2)),
    ("来来週", Some(2)),
    ("来々週", Some(2)),
    ("来週", Some(1)),
    ("次週", Some(1)),
    ("今週", Some(0)),
    ("先々週", Some(-2)),
    ("先週", Some(-1)),
    ("翌週", None),
];
const YEAR_WORDS: [(&str, i32); 5] = [
    ("再来年", 2),
    ("来年", 1),
    ("今年", 0),
    ("昨年", -1),
    ("去年", -1),
];
const DAYS: [(&str, i64); 13] = [
    ("明々後日", 3),
    ("明明後日", 3),
    ("明後日", 2),
    ("明日", 1),
    ("あした", 1),
    ("今日", 0),
    ("本日", 0),
    ("今夜", 0),
    ("今晩", 0),
    ("the day after tomorrow", 2),
    ("day after tomorrow", 2),
    ("tomorrow", 1),
    ("today", 0),
];

fn lookup<T: Copy>(table: &[(&str, T)], word: &str) -> T {
    table
        .iter()
        .find(|(name, _)| *name == word)
        .map(|(_, value)| *value)
        .expect("正規表現は表の語だけに一致する")
}

/// 表の語のどれかに一致する正規表現
fn words<T>(table: &[(&str, T)]) -> String {
    let words: Vec<String> = table
        .iter()
        .map(|(word, _)| {
            if word.is_ascii() {
                format!(r"\b{word}\b")
            } else {
                (*word).to_owned()
            }
        })
        .collect();
    words.join("|")
}

const WEEKDAY: &str = r"[月火水木金土日]曜日?|\b(?:mon|tues|wednes|thurs|fri|satur|sun)day\b";
/// 括弧の中にだけ書ける、略した曜日。「(日本時間)」「(月例会)」は曜日ではないので、閉じ括弧まで確かめる
const SHORT_WEEKDAY: &str =
    r"[月火水木金土日](?:曜日?)?|\b(?:mon|tues?|wed|thu(?:rs?)?|fri|sat|sun)\b\.?";
/// 「21:00〜23:00」「1/9〜11」のつなぎ。`〜` は normalize で `~` に揃えてある
const TO: &str = r"(?:[~\-－‐‑–—―−ー→]|から|\bto\b|\btill\b|\buntil\b)";

static CANDIDATES: LazyLock<Regex> = LazyLock::new(|| {
    let (weeks, years, days) = (words(&WEEKS), words(&YEAR_WORDS), words(&DAYS));
    let holiday = r"(?: *[・･,、/]? *祝日?)?";
    let pattern = [
        // 日付。前後に付いた曜日は日付の一部として読み、別の候補に数えない
        &format!(
            r"(?:(?:(?P<before>{WEEKDAY}) *[,、の]? *\(? *)?(?:(?P<year_word>{years}) *の? *)?"
        ),
        r"(?:(?P<iso>[0-9]{4}-[0-9]{2}-[0-9]{2})|(?P<slash>[0-9]+(?:/[0-9]+)+)",
        r"|(?:(?P<year>[0-9]+)年 *)?(?P<month>[0-9]+)月 *(?P<day>[0-9]+)日)",
        &format!(r"|(?P<word>{days}))"),
        &format!(r"(?: *\( *(?P<after_short>{SHORT_WEEKDAY}){holiday} *\)"),
        &format!(r"| *[の(]? *(?P<after>{WEEKDAY}))?"),
        // 月を省いた日付は読まないが、付いている曜日を「直近の土曜」と読み違えないように拾う
        &format!(r"|(?P<day_only>[0-9]{{1,2}}日? *\( *(?:{SHORT_WEEKDAY}){holiday} *\)"),
        &format!(r"|[0-9]{{1,2}}日 *の? *(?:{WEEKDAY})|(?:{WEEKDAY}) *\( *[0-9]{{1,2}}日 *\))"),
        // 週を付けた曜日。「今週か来週の土曜」「来週の金・土曜」は決められない
        &format!(r"|(?P<or_week>(?:{weeks})末? *(?:か|と|or|[・、,/]) *)?(?P<week>{weeks})末?"),
        r" *[のはも、,]? *(?:(?P<or_day>(?:[月火水木金土日](?:曜日?)? *[かと・、,/~] *)+)?",
        &format!(r"(?P<week_day>{WEEKDAY})|\( *(?P<week_day_short>{SHORT_WEEKDAY}) *\))"),
        &format!(r"|(?P<weekday>{WEEKDAY})"),
        // 所要時間を時刻より先に判定し、「2時間」を「2時」として拾わない
        r"|(?P<duration>-?[0-9]+(?:\.[0-9]+)?時間(?:[0-9]+分|半)?|-?[0-9]+(?:\.[0-9]+)?分)",
        r"|(?P<english_duration>-?[0-9]+(?:\.[0-9]+)?\s*(?:hours?|minutes?)\b)",
        r"|(?P<time>[0-9]+:[0-9]+|[0-9]+時(?:[0-9]+分|半)?)",
    ]
    .concat();
    Regex::new(&pattern).expect("日時の候補の正規表現")
});

impl Scan {
    fn new(text: &str, today: NaiveDate, locale: Locale) -> Self {
        let mut scan = Self {
            text: normalize(text),
            tokens: Vec::new(),
        };
        let mut position = 0;
        while let Some(found) = CANDIDATES.captures_at(&scan.text, position) {
            let span = found.get(0).expect("全体の一致").range();
            position = span.end;
            let token = if found.name("time").is_some() {
                let (start, time) = read_time(&scan.text, &span, scan.tokens.last());
                // 範囲の始まりとして読んだ時刻は、範囲にまとめる
                scan.tokens.pop_if(|(last, _)| start <= last.start);
                (start..span.end, Token::Time(time))
            } else if let Some(text) = found.name("duration") {
                (span, Token::Duration(read_duration(text.as_str())))
            } else if let Some(text) = found.name("english_duration") {
                (span, Token::Duration(read_english_duration(text.as_str())))
            } else if let Some(date) = read_date(&found, &scan.text, today, locale) {
                (span, Token::Date(date))
            } else {
                // 人数など、日付ではない数字だった。前に付いた曜日と、最後の数字から後ろ (「20/21時」の 21時) は改めて読む
                let slash = found.name("slash").expect("読まないのは / の形だけ");
                position = slash.start() + slash.as_str().rfind('/').expect("/ の形") + 1;
                let Some(day) = found.name("before") else {
                    continue;
                };
                let value = in_years(nearest(weekday(day.as_str()), today));
                let kind = DateKind::Basic;
                (day.range(), Token::Date(DateToken { value, kind }))
            };
            scan.tokens.push(token);
        }
        scan
    }

    fn dates(&self) -> impl Iterator<Item = (&Range<usize>, DateToken)> + Clone {
        self.tokens.iter().filter_map(|(span, token)| match token {
            Token::Date(date) => Some((span, *date)),
            _ => None,
        })
    }

    fn times(&self) -> impl Iterator<Item = Result<StartTime, TimeProblem>> {
        self.tokens.iter().filter_map(|(_, token)| match token {
            Token::Time(time) => Some(*time),
            _ => None,
        })
    }

    fn durations(&self) -> impl Iterator<Item = Option<i64>> {
        self.tokens.iter().filter_map(|(_, token)| match token {
            Token::Duration(minutes) => Some(*minutes),
            _ => None,
        })
    }

    fn date(&self) -> Result<NaiveDate, DateProblem> {
        let dates: Vec<_> = self.dates().collect();
        let has_basic = dates.iter().any(|(_, date)| date.kind == DateKind::Basic);
        // 「明日21時 3/8」の 3/8 は人数かもしれない。今まで読めていた書き方の結果を変えないように、候補に数えない。
        // 「土曜か1/10」「明日(1/9)」のように、隣の日付とつないで書かれていれば日付とみなす
        let counted = dates.iter().enumerate().filter(|&(i, (_, date))| {
            let is_linked = |left: usize| {
                let [(left, _), (right, _)] = dates[left..left + 2] else {
                    return false;
                };
                self.is_link(left.end..right.start, date)
            };
            !has_basic
                || date.kind != DateKind::Bare
                || (i > 0 && is_linked(i - 1))
                || (i + 1 < dates.len() && is_linked(i))
        });
        match single(counted.map(|(_, (_, date))| date.value)) {
            Ok(date) => date.unwrap_or(Err(DateProblem::Unreadable)),
            Err(Differ) => Err(DateProblem::Ambiguous),
        }
    }

    /// 曜日の無い `1/9` (`bare`) と隣の日付の間 (`gap`) が、つなぎの言葉か括弧だけか
    fn is_link(&self, gap: Range<usize>, bare: &DateToken) -> bool {
        static LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(&format!(r"^ *(?:{TO}|[・･&]|か|と|\bor\b|\band\b) *$"))
                .expect("日付のつなぎの正規表現")
        });
        let gap = &self.text[gap];
        // 英語の「tomorrow (1/9)」は、月日の順が決まらなくても明日と分かる
        let in_brackets = gap.trim() == "(" && bare.value != Err(DateProblem::MonthDayOrder);
        in_brackets || LINK.is_match(gap)
    }

    fn clock(&self) -> Result<Clock, TimeProblem> {
        match single(self.times().map(|time| time.map(|time| time.clock))) {
            Ok(clock) => clock.unwrap_or(Err(TimeProblem::Unreadable)),
            Err(Differ) => Err(TimeProblem::Ambiguous),
        }
    }

    /// 読み取った部分 (`is_read`) と括弧・空白を除いて、残った文字
    fn rest(&self, is_read: impl Fn(&Token) -> bool) -> String {
        let mut rest = String::new();
        let mut position = 0;
        for (span, _) in self.tokens.iter().filter(|(_, token)| is_read(token)) {
            rest.push_str(&self.text[position..span.start]);
            position = span.end;
        }
        rest.push_str(&self.text[position..]);
        rest.retain(|c| !c.is_whitespace() && !matches!(c, '(' | ')'));
        rest
    }
}

/// 全角の数字・記号や括弧の種類、英字の大文字と小文字を揃える。リンクの中の数字は日時ではないので除く。
/// 負号にも使うダッシュ類は、範囲のつなぎ (`TO`) のほうで受け付ける
fn normalize(text: &str) -> String {
    static URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("(?i)https?://[!-~]+").expect("URL の正規表現"));
    URL.replace_all(text, " ")
        .chars()
        .map(|c| match c {
            '０'..='９' => char::from_digit(c as u32 - '０' as u32, 10).expect("0〜9"),
            '：' => ':',
            '／' => '/',
            '〜' | '～' => '~',
            '（' | '［' | '[' | '【' | '〔' => '(',
            '）' | '］' | ']' | '】' | '〕' => ')',
            '\u{3000}' | '\t' => ' ',
            // (?i) は「ſ」なども英字とみなすので使わず、ここで小文字に揃える
            _ => c.to_ascii_lowercase(),
        })
        .collect()
}

/// 日付の候補を読む。日付ではない数字 (`残り2/4名`・`24/7` など) は `None`
fn read_date(
    found: &Captures<'_>,
    text: &str,
    today: NaiveDate,
    locale: Locale,
) -> Option<DateToken> {
    use DateKind::{Bare, Basic, Other};
    let token = |value, kind| Some(DateToken { value, kind });
    let name = |name| found.name(name).map(|value| value.as_str());
    if let Some(day) = name("weekday") {
        return token(in_years(nearest(weekday(day), today)), Basic);
    }
    if name("day_only").is_some() {
        return token(Err(DateProblem::Unreadable), Other);
    }
    if let Some(week) = name("week") {
        if name("or_week").or(name("or_day")).is_some() {
            return token(Err(DateProblem::Ambiguous), Other);
        }
        let Some(weeks) = lookup(&WEEKS, week) else {
            return token(Err(DateProblem::Unreadable), Other);
        };
        let day = name("week_day").or(name("week_day_short"));
        let days = weeks * 7 + weekday(day.expect("週に付いた曜日"));
        let monday = today - Duration::days(today.weekday().num_days_from_monday().into());
        return token(upcoming(monday + Duration::days(days), today), Other);
    }

    let weekdays = [
        name("before"),
        name("after").or_else(|| name("after_short")),
    ];
    let fits = |date: NaiveDate| {
        let day = i64::from(date.weekday().num_days_from_monday());
        weekdays.iter().flatten().all(|name| weekday(name) == day)
    };
    let check = |date: NaiveDate| match fits(date) {
        true => Ok(date),
        false => Err(DateProblem::Weekday(date)),
    };
    if let Some(word) = name("word") {
        let days = lookup(&DAYS, word);
        let kind = match word {
            "今日" | "明日" | "today" | "tomorrow" => Basic,
            _ => Other,
        };
        return token(in_years(today + Duration::days(days)).and_then(check), kind);
    }
    if let Some(iso) = name("iso") {
        let date = NaiveDate::parse_from_str(iso, "%Y-%m-%d").map_err(|_| DateProblem::NotExist);
        return token(date.and_then(in_years).and_then(check), Basic);
    }

    let (year, month, day) = match found.name("slash") {
        Some(slash) => match read_slash(slash, text, weekdays[1].is_some())? {
            Ok(parts) => parts,
            Err(problem) => return token(Err(problem), Other),
        },
        None => (name("year"), name("month")?, name("day")?),
    };
    let year_word = name("year_word").map(|word| lookup(&YEAR_WORDS, word));
    let has_weekday = weekdays.iter().any(Option::is_some);
    let kind = match found.name("slash") {
        Some(_) if year.is_none() && year_word.is_none() && !has_weekday => Bare,
        _ => Other,
    };
    // 日本語の曜日が付いた `1/9(土)` は、日本語の順 (月/日) で書かれている
    let in_japanese = weekdays.iter().flatten().any(|day| !day.is_ascii());
    if name("slash").is_some() && year.is_none() && locale == Locale::En && !in_japanese {
        return token(Err(DateProblem::MonthDayOrder), kind);
    }
    let date = read_month_day(year, month, day, year_word, today).and_then(|date| {
        let in_last_year = date.with_year(date.year() - 1);
        match check(date) {
            // 1/9(土) を 1/10 に読んだとき。翌年の曜日とは合わないが、書き間違いではない
            Err(_) if year.is_none() && year_word.is_none() && in_last_year.is_some_and(fits) => {
                Err(DateProblem::Past)
            }
            checked => checked,
        }
    });
    let end = found.get(0).expect("全体の一致").end();
    match continues(&text[end..]) {
        true => token(Err(DateProblem::Ambiguous), Other),
        false => token(date, kind),
    }
}

/// 年 (省略可)・月・日
type DateParts<'t> = (Option<&'t str>, &'t str, &'t str);

/// `1/9`・`2027/1/9` を年月日に分ける。日付の形でなければ `None`
fn read_slash<'t>(
    slash: Match<'t>,
    text: &str,
    has_weekday: bool,
) -> Option<Result<DateParts<'t>, DateProblem>> {
    /// 「現在2/4」「募集3/8」のような人数や、「v1.2/3」「ch1/2」・パスの途中
    static NOT_DATE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?:[a-z/.]|募集|(?:現在|残り?|あと|参加者?|メンバー|人数|定員|空き|枠|[@＠👥]) *:? *)$",
        )
        .expect("日付ではない数字の前の正規表現")
    });
    /// 「2/4名」「1/5人募集」のような人数。「1/9人狼」「1/9名古屋」は日付
    static NOT_DATE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^ *[名人枠席](?:$|[^\p{Han}]|[募集参限埋確以])").expect("人数の正規表現")
    });
    if !has_weekday
        && (NOT_DATE_BEFORE.is_match(&text[..slash.start()])
            || NOT_DATE_AFTER.is_match(&text[slash.end()..]))
    {
        return None;
    }
    let parts: Vec<&str> = slash.as_str().split('/').collect();
    let in_range = |part: &str, max: u32| {
        part.len() <= 2
            && part
                .parse()
                .is_ok_and(|part: u32| (1..=max).contains(&part))
    };
    match parts.as_slice() {
        &[month, day] if in_range(month, 12) && in_range(day, 31) => Some(Ok((None, month, day))),
        &[year, month, day] if year.len() == 4 && month.len() <= 2 && day.len() <= 2 => {
            Some(Ok((Some(year), month, day)))
        }
        // 「27/1/9」は年月日の順が決まらない
        [_, _, _] if parts.iter().all(|part| part.len() <= 2) => Some(Err(DateProblem::Unreadable)),
        // 「24/7」「1/144」は日付ではないが、曜日が付いていれば日付の書き間違い
        _ => has_weekday.then_some(Err(DateProblem::NotExist)),
    }
}

/// 年を省いた日付は、次に来るその日 (当日を含む。2/29 は次のうるう年)
fn read_month_day(
    year: Option<&str>,
    month: &str,
    day: &str,
    year_word: Option<i32>,
    today: NaiveDate,
) -> Result<NaiveDate, DateProblem> {
    let (Ok(month), Ok(day)) = (month.parse(), day.parse()) else {
        return Err(DateProblem::NotExist);
    };
    let on = |year| NaiveDate::from_ymd_opt(year, month, day);
    if let Some(year) = year {
        // 「令和9年」の 9 を西暦と読まない
        let year = year.parse().ok().filter(|_| year.len() == 4);
        return in_years(year.and_then(on).ok_or(DateProblem::NotExist)?);
    }
    if let Some(offset) = year_word {
        let date = on(today.year() + offset).ok_or(DateProblem::NotExist)?;
        return upcoming(date, today);
    }
    // うるう日は最長で 8 年あく
    let next = (today.year()..=today.year() + 8)
        .filter_map(on)
        .find(|date| *date >= today);
    in_years(next.ok_or(DateProblem::NotExist)?)
}

/// 月を省いた日付 (「、10(日)」「〜11日」) が続くか。時刻 (「〜23時」) や「2日間」「10人」は含めない
fn continues(rest: &str) -> bool {
    static CONTINUES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"^\)? *(?:{TO}|[,、・･&/]|か|と|\bor\b|\band\b) *[0-9]{{1,2}}(?:$|[\s,、・･~)]|日(?:$|[^間])| *\( *(?:{SHORT_WEEKDAY}))"
        ))
        .expect("続く日付の正規表現")
    });
    CONTINUES.is_match(rest)
}

/// 月曜を 0 とする曜日。日本語は 1 文字目、英語は 2 文字目までで決まる
fn weekday(name: &str) -> i64 {
    const NAMES: [(&str, &str); 7] = [
        ("月", "mo"),
        ("火", "tu"),
        ("水", "we"),
        ("木", "th"),
        ("金", "fr"),
        ("土", "sa"),
        ("日", "su"),
    ];
    let position = NAMES
        .iter()
        .position(|(ja, en)| name.starts_with(ja) || name.starts_with(en));
    position.expect("正規表現は曜日だけに一致する") as i64
}

/// 当日を含む次のその曜日
fn nearest(weekday: i64, today: NaiveDate) -> NaiveDate {
    let from = i64::from(today.weekday().num_days_from_monday());
    today + Duration::days((weekday - from).rem_euclid(7))
}

fn in_years(date: NaiveDate) -> Result<NaiveDate, DateProblem> {
    if YEARS.contains(&date.year()) {
        Ok(date)
    } else {
        Err(DateProblem::NotExist)
    }
}

/// 「今週の土曜」「今年の1/9」が過ぎていれば、これから開く予定の日ではない
fn upcoming(date: NaiveDate, today: NaiveDate) -> Result<NaiveDate, DateProblem> {
    if date < today {
        return Err(DateProblem::Past);
    }
    in_years(date)
}

/// `span` にある時刻を読む。直前の時刻や数字と「〜」でつながっていれば範囲として読み、その始まりの位置を返す
fn read_time(
    text: &str,
    span: &Range<usize>,
    last: Option<&(Range<usize>, Token)>,
) -> (usize, Result<StartTime, TimeProblem>) {
    /// 範囲の始まりと「翌」。「21-23時」の 21 は、ほかの数の一部でなさそうなときだけ時刻とみなす
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?:(?P<range>^|(?:^|[\s()、。,:・|]|[はのにもで夜晩朝昼方前後])(?P<hour>[0-9]{{1,2}})) *{TO} *)?(?P<next>翌[日朝]?の? *)?$"
        ))
        .expect("時刻の前の正規表現")
    });
    /// 12 時間制かもしれない印
    static HALF_DAY_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:午前|午後|朝|昼|夕方?|夜|晩|未明|[ap]\.?m\.?)[のは]? *$")
            .expect("午前・午後の正規表現")
    });
    static HALF_DAY_AFTER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ *[ap]\.?m\b").expect("AM・PM の正規表現"));
    /// 「21〜22時ごろから」は、始まる時刻の幅
    static STARTS_BETWEEN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("^(?:くらい|ぐらい|ごろ|ころ|頃)?(?:から|開始|集合|スタート|に(?:開始|集合|始))")
            .expect("始まる時刻の幅の正規表現")
    });

    let clock = read_clock(&text[span.clone()]);
    let gap = last.map_or(0, |(span, _)| span.end);
    let before = BEFORE
        .captures(&text[gap..span.start])
        .expect("空でも一致する");
    let next_day = before.name("next");
    let range = match (before.name("hour"), before.name("range"), last) {
        // 終わりが「23:00」の形なら、手前の数字は時刻とは限らない
        (Some(hour), ..) if text[span.clone()].contains('時') => {
            let clock = hour
                .as_str()
                .parse()
                .ok()
                .and_then(|hour| Clock::new(hour, 0));
            Some((gap + hour.start(), clock))
        }
        (None, Some(_), Some((last, Token::Time(time))))
            if time.is_err() || time.is_ok_and(|time| time.minutes.is_none()) =>
        {
            Some((last.start, time.ok().map(|time| time.clock)))
        }
        _ => None,
    };
    let Some((start, from)) = range else {
        let time = match next_day {
            Some(_) => clock.and_then(Clock::next_day),
            None => clock,
        };
        let time = time.map(|clock| StartTime {
            clock,
            minutes: None,
        });
        let start = next_day.map_or(span.start, |next| gap + next.start());
        return (start, time.ok_or(TimeProblem::NotExist));
    };

    let rest = &text[span.end..];
    let (Some(from), Some(to)) = (from, clock) else {
        return (start, Err(TimeProblem::NotExist));
    };
    let half_day = HALF_DAY_BEFORE.is_match(&text[..start]) || HALF_DAY_AFTER.is_match(rest);
    let time = if half_day && from.hour <= 12 {
        Err(TimeProblem::Unreadable)
    } else if STARTS_BETWEEN.is_match(rest) {
        Err(TimeProblem::Ambiguous)
    } else {
        read_range(from, to, next_day.is_some())
    };
    (start, time)
}

fn read_range(from: Clock, to: Clock, next_day: bool) -> Result<StartTime, TimeProblem> {
    let mut minutes = to.minutes() - from.minutes();
    if next_day && to.minutes() < DAY_MINUTES {
        minutes += DAY_MINUTES;
    }
    if minutes < 0 {
        // 「22:00〜1:00」は翌日まで。「9:00〜5:00」は 12 時間制の 17:00 かもしれない
        if from.hour <= 12 {
            return Err(TimeProblem::Backward);
        }
        minutes += DAY_MINUTES;
    }
    match minutes {
        ..0 => Err(TimeProblem::Backward),
        0 => Err(TimeProblem::NotExist),
        _ => Ok(StartTime {
            clock: from,
            minutes: Some(minutes),
        }),
    }
}

fn read_clock(text: &str) -> Option<Clock> {
    let (hour, minute) = text.split_once([':', '時'])?;
    let minute = match minute {
        "" => 0,
        "半" => 30,
        minute => minute.trim_end_matches('分').parse().ok()?,
    };
    Clock::new(hour.parse().ok()?, minute)
}

fn read_duration(text: &str) -> Option<i64> {
    let minutes = match text.split_once("時間") {
        Some((hours, minutes)) => {
            let minutes = match minutes {
                "" => 0,
                minutes => minutes.strip_suffix('分')?.parse().ok()?,
            };
            let hours: i64 = hours.parse().ok()?;
            hours.checked_mul(60)?.checked_add(minutes)?
        }
        None => text.trim_end_matches('分').parse().ok()?,
    };
    Some(minutes).filter(|minutes| DURATION_MINUTES.contains(minutes))
}

fn read_english_duration(text: &str) -> Option<i64> {
    let (number, unit) = text.split_at(text.find(|c: char| c.is_ascii_alphabetic())?);
    let number: i64 = number.trim().parse().ok()?;
    let minutes = match unit.starts_with("hour") {
        true => number.checked_mul(60)?,
        false => number,
    };
    Some(minutes).filter(|minutes| DURATION_MINUTES.contains(minutes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 「決められない」ことを `null` で表した、書き方と結果の一覧
    #[derive(serde::Deserialize)]
    struct TestData {
        defaults: Defaults,
        dates: Vec<Case>,
        times: Vec<Case>,
        messages: Vec<Case>,
    }

    #[derive(serde::Deserialize)]
    struct Defaults {
        now: NaiveDateTime,
        locale: String,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        text: String,
        now: Option<NaiveDateTime>,
        locale: Option<String>,
        #[serde(default)]
        date: Option<NaiveDate>,
        #[serde(default)]
        time: Option<String>,
        #[serde(default)]
        minutes: Option<i64>,
    }

    impl Case {
        fn context(&self, defaults: &Defaults) -> (NaiveDateTime, Locale) {
            (
                self.now.unwrap_or(defaults.now),
                Locale::resolve(self.locale.as_ref().unwrap_or(&defaults.locale)),
            )
        }
    }

    fn test_data() -> TestData {
        serde_json::from_str(include_str!("../../shared/testdata/date_phrases.json")).unwrap()
    }

    /// `/quick` (全体を読む) と「予定にする」(文章から探す) は、同じ書き方で同じ日時になる
    #[test]
    fn quick_and_message_agree_on_dates() {
        let data = test_data();
        for case in &data.dates {
            let (now, locale) = case.context(&data.defaults);
            let label = format!("{} ({now}, {locale:?})", case.text);
            assert_eq!(
                parse_date(&case.text, now, locale).ok(),
                case.date,
                "{label}"
            );
            assert_eq!(find(&case.text, now, locale).date, case.date, "{label}");
        }
    }

    #[test]
    fn quick_and_message_agree_on_times() {
        let data = test_data();
        for case in &data.times {
            let parsed = parse_time(&case.text).ok();
            assert_eq!(
                parsed.map(|time| time.clock.to_string()),
                case.time,
                "{}",
                case.text
            );
            assert_eq!(
                parsed.and_then(|time| time.minutes),
                case.minutes,
                "{}",
                case.text
            );
            let found = find(&case.text, data.defaults.now, Locale::Ja);
            assert_eq!(
                found.time.map(|time| time.to_string()),
                case.time,
                "{}",
                case.text
            );
            assert_eq!(found.minutes, case.minutes, "{}", case.text);
            assert_eq!(found.date, None, "{}", case.text);
        }
    }

    #[test]
    fn finds_dates_times_and_durations_in_messages() {
        let data = test_data();
        for case in &data.messages {
            let (now, locale) = case.context(&data.defaults);
            let found = find(&case.text, now, locale);
            assert_eq!(
                (
                    found.date,
                    found.time.map(|time| time.to_string()),
                    found.minutes
                ),
                (case.date, case.time.clone(), case.minutes),
                "{}",
                case.text
            );
        }
    }

    #[test]
    fn explains_why_a_date_is_not_read() {
        let now = "2027-01-01T12:00:00".parse().unwrap();
        for (text, problem) in [
            ("", DateProblem::Unreadable),
            ("昨日", DateProblem::Unreadable),
            ("土曜以外", DateProblem::Unreadable),
            ("1/9 21:00", DateProblem::Unreadable),
            ("2026-2-03", DateProblem::Unreadable),
            ("24/7", DateProblem::Unreadable),
            ("土曜か日曜", DateProblem::Ambiguous),
            ("2/30", DateProblem::NotExist),
            ("13/40(土)", DateProblem::NotExist),
            ("今週の木曜", DateProblem::Past),
            (
                "1/9(日)",
                DateProblem::Weekday("2027-01-09".parse().unwrap()),
            ),
        ] {
            assert_eq!(parse_date(text, now, Locale::Ja), Err(problem), "{text}");
        }
        assert_eq!(
            parse_date("1/9", now, Locale::En),
            Err(DateProblem::MonthDayOrder)
        );
        assert_eq!(
            parse_date("1/9 tomorrow", now, Locale::En),
            Err(DateProblem::Ambiguous)
        );

        let BotError::User(message) = DateProblem::Weekday("2027-01-09".parse().unwrap()).into()
        else {
            panic!("入力エラー");
        };
        assert!(message.ja.contains("2027/01/09(土)"), "{message}");
        assert!(message.localized(Locale::En).contains("Sat, Jan 09, 2027"));
    }

    #[test]
    fn explains_why_a_time_is_not_read() {
        for (text, problem) in [
            ("", TimeProblem::Unreadable),
            ("夜", TimeProblem::Unreadable),
            ("21", TimeProblem::Unreadable),
            ("21:00:00", TimeProblem::Unreadable),
            ("明日21時", TimeProblem::Unreadable),
            ("21:00 2時間", TimeProblem::Unreadable),
            ("20時か21時", TimeProblem::Ambiguous),
            ("21:60", TimeProblem::NotExist),
            ("30:00", TimeProblem::NotExist),
            ("21:00〜21:00", TimeProblem::NotExist),
        ] {
            assert_eq!(parse_time(text), Err(problem), "{text}");
        }
    }

    /// Unicode の大文字・小文字の対応で英字に見える文字があっても、異常終了しない
    #[test]
    fn unusual_letters_are_not_weekdays() {
        let now = "2027-01-01T12:00:00".parse().unwrap();
        for text in ["ſunday 21:00", "ſaturday", "Tueſday 1/9(ſat)", "2 hourſ"] {
            let found = find(text, now, Locale::En);
            assert_eq!((found.date, found.minutes), (None, None), "{text}");
        }
    }

    #[test]
    fn times_after_midnight_point_to_the_next_day() {
        let date = "2026-12-31".parse().unwrap();
        for (text, expected) in [
            ("23:59", "2026-12-31T23:59:00"),
            ("24:00", "2027-01-01T00:00:00"),
            ("25:30", "2027-01-01T01:30:00"),
        ] {
            let time = parse_time(text).unwrap().clock;
            assert_eq!(time.on(date), Some(expected.parse().unwrap()), "{text}");
        }
    }
}
