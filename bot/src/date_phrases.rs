//! 文章や引数に書かれた日時の読み取り (#293, #544, #556)。`/quick` と「予定にする」で同じ処理を使う。
//!
//! 違う日時が入るくらいなら読み取らない方針。候補が複数ある・日付と曜日が食い違う・「今週の土曜」が過ぎているときは、
//! 推測せずに理由を返す (「予定にする」は空欄、`/quick` はエラーにする)。相対的な日付は実行時の JST が基準。
//! 年まで書かれた日付は、過ぎていてもそのまま読む。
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
    /// `next Saturday`・「第3土曜」など、どの週の曜日か決まらない
    Week,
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
    /// 「夜12時」「夜9時〜11時」のように、午前か午後か、その日か翌日かが決まらない
    HalfDay,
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
            DateProblem::Week => crate::user_error!(
                "どの週の曜日か決まりません。YYYY-MM-DD で入力してください",
                "It is unclear which week is meant. Enter the date as YYYY-MM-DD."
            ),
        }
    }
}

impl From<TimeProblem> for BotError {
    fn from(problem: TimeProblem) -> Self {
        match problem {
            TimeProblem::Unreadable => crate::user_error!(
                "開始時刻を読み取れませんでした。21:00・21時半・午後9時・25:00（翌日の 1:00）・21:00〜23:00 のように、時刻だけを入力してください",
                "Could not read the start time. Enter only a time, such as 21:00, 9:00 PM, 25:00 (1:00 the next day), or 21:00-23:00."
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
            TimeProblem::HalfDay => crate::user_error!(
                "午前か午後か、またはその日か翌日かが決まりません。午後 9 時は 21:00、翌日の 1 時は 25:00 のように、24 時間表記で入力してください",
                "It is unclear whether the time is AM or PM, or which day it falls on. Use a 24-hour time, such as 21:00, or 25:00 for 1:00 the next day."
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
    /// 月/日の順に読んだ日付。英語の `1/9` のように `value` を決められないときも入る
    date: Option<NaiveDate>,
    kind: DateKind,
}

impl DateToken {
    fn new(value: Result<NaiveDate, DateProblem>, kind: DateKind) -> Self {
        let date = value.ok();
        Self { value, date, kind }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DateKind {
    /// 今日・明日・YYYY-MM-DD。次の `Weekday` とあわせて、#544 より前から読めていた書き方
    Basic,
    /// 曜日だけ
    Weekday,
    /// 曜日も年も付いていない `1/9`。人数の `3/8` と見分けがつかない
    Bare,
    /// 「募集3/8」「4/5 あと1人」のように、人数らしい `1/9`
    Count,
    /// 本日・今夜・今晩。「本日はお疲れ様でした」のように、予定の日付ではないことも多い
    Today,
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
/// 括弧の中に書かれた曜日。「(日本時間)」「(月例会)」は曜日ではないので、閉じ括弧まで確かめる
const BRACKETED_WEEKDAY: &str = concat!(
    r"\( *(?:[月火水木金土日](?:曜日?)?",
    r"|(?:mon(?:day)?|tue(?:s(?:day)?)?|wed(?:nesday)?|thu(?:rs?(?:day)?)?|fri(?:day)?|sat(?:urday)?|sun(?:day)?)\.?",
    r")(?: *[・･,、/]? *祝日?)? *\)"
);
/// 「21:00〜23:00」「1/9〜11」のつなぎ。`〜` は normalize で `~` に揃えてある。
/// 矢印は「21:00→22:00 に変更」のように使うので、時刻の範囲には含めない
const TO: &str = r"(?:[~\-－‐‑–—―−ー]|から|to|till|until)";
const OR: &str = r"(?:か|または|又は|もしくは|or)";
/// 「翌1:00」「翌日の1時」
const NEXT_DAY: &str = "翌[日朝]?の? *";

static CANDIDATES: LazyLock<Regex> = LazyLock::new(|| {
    let (weeks, years, days) = (words(&WEEKS), words(&YEAR_WORDS), words(&DAYS));
    let month = concat!(
        r"(?:jan(?:uary)?|feb(?:ruary)?|mar(?:ch)?|apr(?:il)?|may|june?|july?|aug(?:ust)?",
        r"|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?)"
    );
    let nth = "[0-9]{1,2}(?:st|nd|rd|th)?";
    let month_name = format!(r"\b(?:{month}\.? +{nth}|{nth} +(?:of +)?{month})\b");
    let pattern = [
        // 「基本日曜」の「本日」や、挨拶の「今晩は!」は日付ではない
        r"(?P<skip>[基熊松山橋根日]本|ああした|今晩は(?:[!。\n]|$))",
        // 日付。前後に付いた曜日は日付の一部として読み、別の候補に数えない
        &format!(r"|(?:(?P<before>{WEEKDAY})(?P<before_gap> *(?:[のは,、]|\n)? *\(? *))?"),
        &format!(r"(?:(?:(?P<year_word>{years})|(?P<year>[0-9]+)年) *[の)]? *)?"),
        r"(?:(?P<iso>[0-9]{4}[-－−ー][0-9]{2}[-－−ー][0-9]{2})|(?P<slash>[0-9]+(?:/[0-9]+)+)",
        r"|(?P<month>[0-9]+)月 *(?P<day>[0-9]+)日",
        &format!(r"|(?P<word>{days}))"),
        &format!(r"(?: *(?P<after_bracketed>{BRACKETED_WEEKDAY})"),
        &format!(r"|(?P<after_gap> *(?:[のは,、(]|\n)? *)(?P<after>{WEEKDAY}))?"),
        // 月を省いた日付と、英語の月名の日付 (`read_partial_date`)
        &format!(r"|(?P<partial>[0-9]{{1,2}}日? *(?P<weekday_1>{BRACKETED_WEEKDAY})"),
        &format!(r"|[0-9]{{1,2}}日 *の? *(?P<weekday_2>{WEEKDAY})"),
        &format!(r"|(?P<weekday_3>{WEEKDAY}) *\( *[0-9]{{1,2}}日 *\)"),
        r"|[0-9]{1,2}日 *[にへ] *(?:延期|変更|ずら|移動|変わ|なり)",
        &format!(r"|(?P<weekday_first>{WEEKDAY})(?: *(?P<days>[0-9]{{1,2}})日"),
        &format!(r"|,? *\(? *(?:the +)?{month_name}|,? +\(?the +{nth}\b"),
        r"|,? +\(?(?P<ordinal>[0-9]{1,2}(?:st|nd|rd|th))\b)",
        &format!(r"|{month_name},? *\(? *(?P<weekday_4>{WEEKDAY}))"),
        // 週を付けた曜日。「今週か来週の土曜」「来週の金・土曜」は決められない
        &format!(r"|(?P<or_week>(?:{weeks})末? *(?:{OR}|と|[・、,/]) *)?(?P<week>{weeks})末?"),
        r" *[のはも、,]? *(?:(?P<or_day>(?:[月火水木金土日](?:曜日?)? *[かと・、,/~] *)+)?",
        &format!(r"(?P<week_day>{WEEKDAY})|(?P<week_day_bracketed>{BRACKETED_WEEKDAY}))"),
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
            if found.name("skip").is_some() {
                continue;
            }
            let token = if found.name("time").is_some() {
                let (start, time) = read_time(&scan.text, &span, scan.tokens.last());
                // 範囲の始まりとして読んだ時刻は、範囲にまとめる
                scan.tokens.pop_if(|(last, _)| start <= last.start);
                (start..span.end, Token::Time(time))
            } else if let Some(text) = found.name("duration") {
                (span, Token::Duration(read_duration(text.as_str())))
            } else if let Some(text) = found.name("english_duration") {
                (span, Token::Duration(read_english_duration(text.as_str())))
            } else {
                let (date, next) = read_date(&found, &scan.text, today, locale);
                position = next;
                let Some((span, date)) = date else {
                    continue;
                };
                (span, Token::Date(date))
            };
            scan.tokens.push(token);
        }
        scan.resolve_half_days();
        scan.reject_weekdays_after_week();
        scan.reject_unclear_weeks();
        scan
    }

    /// 「午後9時」「9:00 PM」を 21:00 と読む。範囲は `check_range` で除いてあり、ここでは扱わない
    fn resolve_half_days(&mut self) {
        let mut last = None;
        for (span, token) in &mut self.tokens {
            if let Token::Time(time) = token
                && let Ok(StartTime {
                    clock,
                    minutes: None,
                }) = *time
            {
                let (read, clock) = read_half_day(&self.text, span.clone(), last, clock);
                *span = read;
                *time = clock.map(|clock| StartTime {
                    clock,
                    minutes: None,
                });
            }
            last = Some((span.end, matches!(token, Token::Time(_))));
        }
    }

    /// 「来週の定例は土曜」「来週レイドやります！日時: 土曜」の土曜を、直近の土曜と読まない
    fn reject_weekdays_after_week(&mut self) {
        static LATER_WEEK: LazyLock<Regex> = LazyLock::new(|| {
            let weeks = WEEKS.iter().filter(|(_, weeks)| *weeks > Some(0));
            let weeks: Vec<_> = weeks.map(|(word, _)| *word).collect();
            Regex::new(&format!(r"(?:{})\s*[^\n。!?]*", weeks.join("|"))).expect("週の正規表現")
        });
        /// 「来週はお休みです。土曜21時から」は、来週の話がその文で終わる
        static ENDS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new("休|中止|なし|無し|向け").expect("予定が無い週の正規表現"));
        for sentence in LATER_WEEK.find_iter(&self.text) {
            let is_ended = ENDS.is_match(sentence.as_str());
            let later = sentence.start()..if is_ended {
                sentence.end()
            } else {
                self.text.len()
            };
            for (span, token) in &mut self.tokens {
                if let Token::Date(date) = token
                    && date.kind == DateKind::Weekday
                    && later.contains(&span.start)
                {
                    date.value = Err(DateProblem::Ambiguous);
                }
            }
            if !is_ended {
                break;
            }
        }
    }

    /// 「next Saturday」「第3土曜」を、直近の土曜と読まない。
    /// 「next Saturday 2027-01-09」「第1土曜(2日)」のように、日付も書かれていればその日付を使う
    fn reject_unclear_weeks(&mut self) {
        static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
            let number = "[1-5一二三四五]";
            let day = "[月火水木金土日](?:曜日?)?";
            Regex::new(&[
                // 「第1・第3土曜」「第3週の土曜」「第2金・土曜」
                &format!(r"(?:第 *{number}(?:[第・、,/と ]+{number})*(?:週目?)?|最終週?)の?"),
                &format!(r"[ (]*(?:{day}[・、,/と] *)*$|(?:(?:^|[^0-9十]){number}週目|最後)の *$"),
                r"|(?:^|[^a-z])(?:(?:next|last|previous|following|first|second|third|fourth|fifth",
                r"|[1-5](?:st|nd|rd|th)|week from) +|next week[^\n.!?]*)$",
            ]
            .concat())
            .expect("週の前の言葉の正規表現")
        });
        static AFTER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^,? *(?:of +)?(?:next week|after next)(?:[^a-z]|$)")
                .expect("週の後ろの言葉の正規表現")
        });
        for (span, token) in &mut self.tokens {
            if let Token::Date(date) = token
                && date.kind == DateKind::Weekday
                && !self.text[span.clone()].contains(|c: char| c.is_ascii_digit())
                && (BEFORE.is_match(&self.text[..span.start])
                    || AFTER.is_match(&self.text[span.end..]))
            {
                date.value = Err(DateProblem::Week);
            }
        }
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
        // 今まで読めていた書き方が 1 つだけあれば、その結果をなるべく変えない
        let mut basics = dates
            .iter()
            .filter(|(_, date)| matches!(date.kind, DateKind::Basic | DateKind::Weekday));
        let only_basic = basics.next().filter(|_| basics.next().is_none());
        // 「土曜レイド 1/16」の 1/16 も土曜なら、どちらの土曜か決まらない
        let is_other_week = |date: NaiveDate| {
            dates.iter().any(|(_, other)| {
                other.kind == DateKind::Weekday
                    && other
                        .date
                        .is_some_and(|other| other != date && other.weekday() == date.weekday())
            })
        };
        let is_counted = |i: usize| {
            let (span, date) = &dates[i];
            let is_linked = || {
                let left = i.checked_sub(1).map(|i| dates[i].0.end..span.start);
                let right = dates.get(i + 1).map(|(right, _)| span.end..right.start);
                let mut gaps = [left, right].into_iter().flatten();
                gaps.any(|gap| self.is_link(gap, date))
            };
            match (date.kind, only_basic) {
                // 「明日21時 3/8」の 3/8 は人数かもしれない。「土曜か1/10」「明日(1/9)」のように
                // 隣の日付とつないだものだけを数える
                (DateKind::Bare, Some(_)) => date.date.is_some_and(is_other_week) || is_linked(),
                // 「本日はお疲れ様でした。次は土曜」は土曜。「今夜21時から。明日は休み」は決められない
                (DateKind::Today, Some((_, basic))) => {
                    let next = self
                        .tokens
                        .partition_point(|(other, _)| other.start <= span.start);
                    let has_time = matches!(self.tokens.get(next), Some((_, Token::Time(_))));
                    basic.date != date.date && (has_time || is_linked())
                }
                (DateKind::Count, _) => date.date.is_some_and(is_other_week),
                _ => true,
            }
        };
        // 「明日は第1土曜」の明日が土曜なら、どの週の土曜か分かる
        let is_known_week = |i: usize| {
            let (_, unclear) = &dates[i];
            unclear.value == Err(DateProblem::Week)
                && dates.iter().any(|(_, date)| {
                    date.kind != DateKind::Weekday
                        && date.value.is_ok()
                        && date.value.ok() == unclear.date
                })
        };
        let counted = (0..dates.len()).filter(|i| is_counted(*i) && !is_known_week(*i));
        match single(counted.map(|i| dates[i].1.value)) {
            Ok(date) => date.unwrap_or(Err(DateProblem::Unreadable)),
            Err(Differ) => Err(DateProblem::Ambiguous),
        }
    }

    /// 日付 (`date`) と隣の日付の間 (`gap`) が、つなぎの言葉か括弧だけか
    fn is_link(&self, gap: Range<usize>, date: &DateToken) -> bool {
        static LINK: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(&format!("^ *(?:{TO}|{OR}|[→・･&]|と|and) *$"))
                .expect("日付のつなぎの正規表現")
        });
        let gap = &self.text[gap];
        // 英語の「tomorrow (1/9)」は、月日の順が決まらなくても明日と分かる
        let in_brackets =
            gap.trim_matches(' ') == "(" && date.value != Err(DateProblem::MonthDayOrder);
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

/// 全角の英数字・記号や括弧の種類、英字の大文字と小文字を揃える。リンクの中の数字は日時ではないので除く
fn normalize(text: &str) -> String {
    static URL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new("(?i)https?://[!-~]+").expect("URL の正規表現"));
    let to_half_width = |c| match c {
        // 負号にも使うダッシュ類は、範囲のつなぎ (`TO`) のほうで受け付ける
        '－' => c,
        '！'..='～' => char::from_u32(c as u32 - '！' as u32 + '!' as u32).expect("ASCII の記号"),
        _ => c,
    };
    URL.replace_all(text, " ")
        .chars()
        .map(|c| match to_half_width(c) {
            '〜' => '~',
            '[' | '【' | '〔' => '(',
            ']' | '】' | '〕' => ')',
            // 太字などの記号は、日付と曜日の間に入っていても読めるように空白にする
            '\u{3000}' | '\t' | '*' | '_' | '`' => ' ',
            // (?i) は「ſ」なども英字とみなすので使わず、ここで小文字に揃える
            c => c.to_ascii_lowercase(),
        })
        .collect()
}

/// 読んだ日付とその範囲 (人数など、日付ではなければ `None`) と、次に読み始める位置
type ReadDate = (Option<(Range<usize>, DateToken)>, usize);

/// 日付の候補を読む
fn read_date(found: &Captures<'_>, text: &str, today: NaiveDate, locale: Locale) -> ReadDate {
    use DateKind::{Bare, Basic, Count, Other, Today, Weekday};
    let span = found.get(0).expect("全体の一致").range();
    let name = |name| found.name(name).map(|value| value.as_str());
    let token = |value, kind| (Some((span.clone(), DateToken::new(value, kind))), span.end);
    let only_weekday = |day: Match<'_>, next: usize| {
        let value = in_years(nearest(weekday(day.as_str()), today));
        (Some((day.range(), DateToken::new(value, Weekday))), next)
    };
    if let Some(day) = found.name("weekday") {
        return only_weekday(day, span.end);
    }
    if name("partial").is_some() {
        return read_partial_date(found, text, today, only_weekday);
    }
    if let Some(week) = name("week") {
        if name("or_week").or(name("or_day")).is_some() {
            return token(Err(DateProblem::Ambiguous), Other);
        }
        let Some(weeks) = lookup(&WEEKS, week) else {
            return token(Err(DateProblem::Unreadable), Other);
        };
        let day = name("week_day").or(name("week_day_bracketed"));
        let days = weeks * 7 + weekday(day.expect("週に付いた曜日"));
        let monday = today - Duration::days(today.weekday().num_days_from_monday().into());
        return token(upcoming(monday + Duration::days(days), today), Other);
    }

    // 日付そのもの (曜日は後で照合する)
    let has_year = name("year").or(name("year_word")).is_some();
    let (body, readings, kind) = if let Some(word) = found.name("word") {
        if word.as_str() == "本日" && text[word.end()..].starts_with('曜') {
            return (None, word.start() + "本".len());
        }
        let date = in_years(today + Duration::days(lookup(&DAYS, word.as_str())));
        let kind = match word.as_str() {
            "今日" | "明日" | "today" | "tomorrow" => Basic,
            "本日" | "今夜" | "今晩" => Today,
            _ => Other,
        };
        (word.range(), [date, date], kind)
    } else if let Some(iso) = found.name("iso") {
        let digits = |range| {
            iso.as_str()
                .chars()
                .skip(range)
                .take_while(char::is_ascii_digit)
        };
        let [year, month, day] = [0, 5, 8].map(|start| digits(start).collect::<String>());
        let date = read_month_day(Some(&year), &month, &day, None, today);
        (iso.range(), [date, date], Basic)
    } else if let Some(slash) = found.name("slash") {
        let parts: Vec<&str> = slash.as_str().split('/').collect();
        let (year, [month, day]) = match *parts.as_slice() {
            [month, day] if is_month_day(month, day) => (name("year"), [month, day]),
            [year, month, day] if year.len() == 4 && month.len() <= 2 && day.len() <= 2 => {
                (Some(year), [month, day])
            }
            // 「27/1/9」「1/9/27」は年月日の順が決まらない。「2/2/4」は役割ごとの人数など
            [first, _, last]
                if parts.iter().all(|part| part.len() <= 2)
                    && [first, last]
                        .iter()
                        .any(|part| part.parse().is_ok_and(|n: u32| n > 12)) =>
            {
                (None, ["", ""])
            }
            // 「24/7」「1/144」は日付ではないが、曜日が付いていれば日付の書き間違い
            _ if name("after_bracketed").is_some() => {
                return token(Err(DateProblem::NotExist), Other);
            }
            _ => return not_date(found, slash, only_weekday),
        };
        let year_word = name("year_word").map(|word| lookup(&YEAR_WORDS, word));
        let read = |month, day| read_month_day(year, month, day, year_word, today);
        let readings = match month.is_empty() {
            true => [Err(DateProblem::Unreadable); 2],
            // 英語では月/日と日/月のどちらもありうる
            false => [read(month, day), read(day, month)],
        };
        let is_plain = year.is_none() && year_word.is_none();
        (slash.range(), readings, if is_plain { Bare } else { Other })
    } else {
        let (month, day) = (found.name("month"), found.name("day"));
        let (month, day) = month.zip(day).expect("残りは N月N日 だけ");
        let year_word = name("year_word").map(|word| lookup(&YEAR_WORDS, word));
        let date = read_month_day(name("year"), month.as_str(), day.as_str(), year_word, today);
        (month.start()..day.end() + "日".len(), [date, date], Other)
    };

    // 付いている曜日。「、」「は」や改行をはさむ曜日は、日付と合うときだけ、付いているとみなす
    let fits = |day: Match<'_>| {
        let day = weekday(day.as_str());
        move |date: NaiveDate| i64::from(date.weekday().num_days_from_monday()) == day
    };
    let is_attached = |day: Match<'_>, gap: &str| {
        !gap.contains([',', '、', 'は', '\n']) || readings.iter().flatten().copied().any(fits(day))
    };
    let (before, after) = (found.name("before"), found.name("after"));
    let bracketed = found.name("after_bracketed");
    if let Some(day) = before
        && !is_attached(day, name("before_gap").unwrap_or_default())
    {
        return only_weekday(day, day.end());
    }
    let after = after.filter(|day| is_attached(*day, name("after_gap").unwrap_or_default()));
    let end = match (bracketed, after) {
        (None, None) => body.end,
        _ => span.end,
    };
    let weekdays = [before, bracketed.or(after)];
    let fits_all = |date: NaiveDate| weekdays.iter().flatten().all(|day| fits(*day)(date));

    if let (Bare, Some(slash), None) = (kind, found.name("slash"), bracketed) {
        match read_count(text, slash.range()) {
            Some(CountSign::Sure) => return not_date(found, slash, only_weekday),
            // 「募集1/9 土曜」は、曜日が合うので日付とみなす
            Some(CountSign::Likely) if after.is_none() || !readings[0].is_ok_and(fits_all) => {
                // 付いている曜日は、別の候補として改めて読む
                if let Some(day) = before {
                    return only_weekday(day, day.end());
                }
                let date = DateToken::new(readings[0], Count);
                return (Some((slash.range(), date)), slash.end());
            }
            _ => {}
        }
    }

    let has_weekday = weekdays.iter().any(Option::is_some);
    let kind = if has_weekday && kind == Bare {
        Other
    } else {
        kind
    };
    // 日本語の曜日が付いた `1/9(土)` は、日本語の順 (月/日) で書かれている
    let is_japanese = weekdays
        .iter()
        .flatten()
        .any(|day| !day.as_str().is_ascii());
    let value = if continues(&text[end..]) && kind != Basic && name("word").is_none() {
        Err(DateProblem::Ambiguous)
    } else if name("slash").is_some_and(|slash| slash.matches('/').count() == 1)
        && !has_year
        && locale == Locale::En
        && !is_japanese
    {
        Err(DateProblem::MonthDayOrder)
    } else {
        readings[0].and_then(|date| {
            if fits_all(date) {
                return Ok(date);
            }
            // 1/9(土) を 1/10 に読んだとき。翌年の曜日とは合わないが、書き間違いではない
            let just_passed = (!has_year && name("iso").is_none())
                .then(|| date.with_year(date.year() - 1))
                .flatten()
                .filter(|last| *last < today && today - *last < Duration::days(60));
            Err(match just_passed {
                Some(last) if fits_all(last) => DateProblem::Past,
                _ => DateProblem::Weekday(date),
            })
        })
    };
    // 「来年の明日」「2026年 2027-01-09」は、どちらの年か決まらない
    let year = match (name("year"), name("year_word")) {
        (Some(year), _) => year.parse().ok().filter(|_| year.len() == 4),
        (None, word) => word.map(|word| today.year() + lookup(&YEAR_WORDS, word)),
    };
    let value = value.and_then(|date| match year {
        Some(year) if year != date.year() => Err(DateProblem::Ambiguous),
        _ => Ok(date),
    });
    // 「今夜1時」は翌日のことが多く、今日とも明日とも決められない
    let value = value.and_then(|date| match name("word") {
        Some("今夜" | "今晩") => Err(DateProblem::Unreadable),
        _ => Ok(date),
    });
    // 「勤続10年 明日」の 10 年は日付に含めず、読まなかった文字として残す
    let start = match year {
        None if has_year => body.start,
        _ => span.start,
    };
    let date = readings[0].ok();
    (Some((start..end, DateToken { value, date, kind })), end)
}

/// 月を省いた日付 (「16日(土)」「土曜16日」) と、英語の月名の日付 (「Saturday, Jan 16」) を読む。
/// どの月か決まらないので、直近のその曜日と日にちが合うときだけ、その日とみなす
fn read_partial_date(
    found: &Captures<'_>,
    text: &str,
    today: NaiveDate,
    only_weekday: impl Fn(Match<'_>, usize) -> ReadDate,
) -> ReadDate {
    const MONTHS: [&str; 12] = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ];
    /// 「1泊2日 土曜」「あと3日 土曜」の日数や、「シーズン3(土曜)」の番号
    static NOT_DAY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("(?:(?:泊|あと|残り?) *|[a-zァ-ヶー])$").expect("日数の正規表現")
    });
    /// 「土曜 2日連続」は日数
    static DAYS_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("^(?:間|中|連|目|前|後|以|分|おき|ごと|ぶり)").expect("日数の後ろの正規表現")
    });
    /// 「Saturday 16th at 21:00」は日付、「Saturday 2nd run」は回数
    static ORDINAL_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^ *(?:$|[\n).,!@0-9-]|at\b|from\b)").expect("日にちの後ろの正規表現")
    });
    /// 「来月2日(土)」「3.16(土)」は、ほかの月のこともある
    static OTHER_MONTH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:月の? *|[0-9./-])$").expect("月の正規表現"));

    let span = found.get(0).expect("全体の一致").range();
    let date = &text[span.clone()];
    let digit = |c: char| c.is_ascii_digit();
    let start = span.start + date.find(digit).expect("日にち");
    let number: String = text[start..].chars().take_while(|c| digit(*c)).collect();
    let (before, after) = (&text[..start], &text[start + number.len()..]);
    let rest = &text[span.end..];
    if NOT_DAY.is_match(before) {
        return (None, start + number.len());
    }

    let first = found.name("weekday_first");
    let month = MONTHS.iter().position(|month| {
        let mut words = date.split(|c: char| !c.is_ascii_alphabetic());
        words.any(|word| word.starts_with(month))
    });
    let is_date = if found.name("days").is_some() {
        number != "1" && !DAYS_END.is_match(rest)
    } else if found.name("ordinal").is_some() {
        ORDINAL_END.is_match(rest)
    } else {
        // 「Saturday March 21:00」の 21 は時刻
        !rest.starts_with(':')
    };
    if let Some(day) = first.filter(|_| !is_date) {
        return only_weekday(day, day.end());
    }

    let mut weekdays = ["weekday_1", "weekday_2", "weekday_3", "weekday_4"].into_iter();
    let weekday_match = first.or_else(|| weekdays.find_map(|name| found.name(name)));
    let nearest = weekday_match.map(|day| nearest(weekday(day.as_str()), today));
    // 「1.2(土)」のように「日」の無い数字は、日にちとは限らない
    let is_clear = month.is_some() || !after.trim_start().starts_with('(');
    let same = nearest.filter(|date| {
        number.parse() == Ok(date.day())
            && month.is_none_or(|month| date.month0() as usize == month)
            && is_clear
            && !OTHER_MONTH.is_match(before)
    });
    let token = match same {
        Some(date) => DateToken::new(in_years(date), DateKind::Weekday),
        None => DateToken::new(Err(DateProblem::Unreadable), DateKind::Other),
    };
    (Some((span.clone(), token)), span.end)
}

fn is_month_day(month: &str, day: &str) -> bool {
    let in_range = |part: &str, max: u32| {
        part.len() <= 2
            && part
                .parse()
                .is_ok_and(|part: u32| (1..=max).contains(&part))
    };
    in_range(month, 12) && in_range(day, 31)
}

/// 日付ではなかった `/` の数字。前に付いた曜日と、最後の数字から後ろ (「20/21時」の 21時) は改めて読む
fn not_date(
    found: &Captures<'_>,
    slash: Match<'_>,
    only_weekday: impl Fn(Match<'_>, usize) -> ReadDate,
) -> ReadDate {
    let next = slash.start() + slash.as_str().rfind('/').expect("/ の形") + 1;
    match found.name("before") {
        Some(day) => only_weekday(day, next),
        None => (None, next),
    }
}

/// `1/9` の形の数字が、日付ではなく人数だと分かる度合い
enum CountSign {
    Sure,
    /// 「募集1/9」「1/9 あと3人」は、日付のこともある
    Likely,
}

/// `1/9` の形の数字が、人数 (「現在2/4」「2/5 @3」「3/5人揃いました」)・版や章の番号・時刻の一部か
fn read_count(text: &str, slash: Range<usize>) -> Option<CountSign> {
    static SURE_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:(?:現在|現状|今|残り?|あと|[@👥]) *:? *|@ *[0-9]+ *\(?)$")
            .expect("人数の前の正規表現")
    });
    static LIKELY_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        let words = "募集中!?|参加(?:者|表明)?|メンバー|人数|定員|空き|枠|windows";
        let left = r"(?:あと|残り) *[0-9一二三] *[人名枠][^\n0-9]{0,4}";
        Regex::new(&format!(
            r"(?:[a-z/.]|募集|(?:{words}) *:? *\(? *|{left}[ (]*)$"
        ))
        .expect("人数かもしれない数字の前の正規表現")
    });
    /// 「1/9人狼」「1/9名古屋」は日付
    static SURE_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?::[0-9]{2}|[時分]",
            r"| *[名人枠席](?:$|[^\p{Han}]|[募集参限埋確以揃決待済目様来到]|[月火水木金土日]曜)",
            r"| *(?:players?|people|members?|signed|joined|spots?|slots?|seats?)\b)"
        ))
        .expect("人数の後ろの正規表現")
    });
    /// 「1/9 集まろう」は日付
    static LIKELY_AFTER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:[ !、,(→\n]*(?:@ *[0-9]|求 *@?[0-9]|ラスト *[0-9一]",
            r"|あと *(?:[0-9一二三四五六七八九]|ひとり|ふたり))",
            r"|[ !、,(→]*(?:募集中|[0-9一二三] *[人名]募集|残り|残 *[0-9]|空き|埋ま|満員|満席)",
            r"| *集ま(?:りました|った|って))"
        ))
        .expect("人数かもしれない数字の後ろの正規表現")
    });
    let (before, after) = (&text[..slash.start], &text[slash.end..]);
    if SURE_BEFORE.is_match(before) || SURE_AFTER.is_match(after) {
        Some(CountSign::Sure)
    } else if LIKELY_BEFORE.is_match(before) || LIKELY_AFTER.is_match(after) {
        Some(CountSign::Likely)
    } else {
        None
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

/// 月を省いた日付 (「、10(日)」「〜11日」「か16の」) が続くか。時刻 (「〜23時」) や「2日間」「10人」は含めない
fn continues(rest: &str) -> bool {
    static CONTINUES: LazyLock<Regex> = LazyLock::new(|| {
        let after_day = concat!(
            r"$|[\s,、・･~)のでかにはがもと]|or|または|日(?:$|[^間目])",
            "|どちら|どっち|だと|両日|両方|各日|以外|開催|参加"
        );
        Regex::new(&format!(
            r"^(?:\)? *(?:{TO}|{OR}|[→,、・･&/]|と|and) *[0-9]{{1,2}}(?:{after_day}| *{BRACKETED_WEEKDAY})|(?:\.[0-9]{{1,2}}){{2}})"
        ))
        .expect("続く日付の正規表現")
    });
    CONTINUES.is_match(rest)
}

/// 月曜を 0 とする曜日。「(土)」のように括弧が付いていてもよい。日本語は 1 文字目、英語は 2 文字目までで決まる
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
    let name = name.trim_start_matches(['(', ' ']);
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
    /// 「21:00〜」に続いているか、「21-23時」のように数字だけの始まりがあるか
    static RANGE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"(?:^|(?P<hour>[0-9]{{1,2}}))(?P<left> *){TO}(?P<right> *)(?:{NEXT_DAY})?$"
        ))
        .expect("時刻の範囲の正規表現")
    });
    let clock = read_clock(&text[span.clone()]);
    let gap_start = last.map_or(0, |(span, _)| span.end);
    let gap = &text[gap_start..span.start];
    let next_day = find_next_day(gap);
    let single_time = || {
        let time = match next_day {
            Some(_) => clock.and_then(Clock::next_day),
            None => clock,
        };
        let time = time.map(|clock| StartTime {
            clock,
            minutes: None,
        });
        let start = next_day.map_or(span.start, |next| gap_start + next.start());
        (start, time.ok_or(TimeProblem::NotExist))
    };
    let Some(range) = RANGE.captures(gap) else {
        return single_time();
    };
    let (start, from) = match (range.name("hour"), last) {
        (Some(hour), _) => {
            let spaces = [&range["left"], &range["right"]].map(|space| !space.is_empty());
            let from = hour
                .as_str()
                .parse()
                .ok()
                .and_then(|hour| Clock::new(hour, 0));
            let start = gap_start + hour.start();
            match from.map(|from| is_range_start(&gap[..hour.start()], from, spaces)) {
                Some(Some(true)) => (start, from),
                Some(None) => return (start, Err(TimeProblem::Unreadable)),
                _ => return single_time(),
            }
        }
        (None, Some((last, Token::Time(time))))
            if time.is_err() || time.is_ok_and(|time| time.minutes.is_none()) =>
        {
            (last.start, time.ok().map(|time| time.clock))
        }
        _ => return single_time(),
    };
    let time = match from.zip(clock) {
        Some((from, to)) => check_range(text, start..span.end, from, to)
            .and_then(|()| read_range(from, to, next_day.is_some())),
        None => Err(TimeProblem::NotExist),
    };
    (start, time)
}

/// 「21-23時」の 21 が始まりの時刻か。「vol.3〜21時」「スプラトゥーン 3 - 21時」の 3 は違う。
/// どちらとも言えなければ `None`。`before` は 21 より前の文字、`spaces` はつなぎの前と後ろに空白があるか
fn is_range_start(before: &str, from: Clock, spaces: [bool; 2]) -> Option<bool> {
    /// 番号や人数が続く言葉
    static NUMBERED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:その|第|シーズン|パート|レベル|参加者|人数|定員|(?:^|[^a-z])(?:ff|vol|no|ver|lv|ep",
            r"|part|season|day|week|level|stage|round|chapter|act))[.:]?$"
        ))
        .expect("番号が続く言葉の正規表現")
    });
    let word = before.trim_end();
    let Some(last) = word.chars().next_back() else {
        return Some(true); // 文頭か、日付の直後
    };
    if before[word.len()..].contains('\n') {
        return Some(true);
    }
    if NUMBERED.is_match(word) {
        return Some(false);
    }
    let is_attached = word.len() == before.len();
    let is_tight = spaces == [false, false];
    // 13 以上なら、番号や人数より時刻のことが多い
    let is_24_hour = from.hour > 12;
    match last {
        // 「スプラ3」「vol.3」「@3」「★3」の 3
        '0'..='9' | '.' | '-' | '~' | '+' | '@' | '#' | '★' | '☆' if is_attached => Some(false),
        '/' if is_attached && word[..word.len() - 1].ends_with(|c: char| c.is_ascii_digit()) => {
            Some(false)
        }
        // 「ps5 - 21時」の 5 は番号、「apex21-23時」はどちらか決まらない
        'a'..='z' if is_attached => (!(is_24_hour && is_tight)).then_some(false),
        last if !last.is_alphanumeric() => {
            // 「参加者: 10〜 21時」「ラブライブ!2 - 21時」は範囲とは限らない
            let is_clear = match spaces {
                [false, false] => true,
                [false, true] => false,
                _ => !is_attached || "(「『:・、,|".contains(last),
            };
            (is_24_hour || is_clear).then_some(true)
        }
        last if "はのにもで間始夜晩朝昼方前後日約".contains(last) => Some(true),
        // 「スプラ3 21〜23時」の 3 は題名で、21 は時刻
        '0'..='9' if is_24_hour => Some(true),
        // 「レイド21-23時」は範囲。「レイド9-17時」と、「シーズン15 - 21時」「レイド20 - 22時」は区別できない
        _ if is_tight => is_24_hour.then_some(true),
        _ => (!is_24_hour).then_some(false),
    }
}

/// 範囲の前後の言葉から、終わりの時刻ではないもの・12 時間制かもしれないものを除く
fn check_range(text: &str, range: Range<usize>, from: Clock, to: Clock) -> Result<(), TimeProblem> {
    /// 「21〜22時ごろから」「21時〜22時の間に集合」は始まる時刻の幅
    static NOT_END: LazyLock<Regex> = LazyLock::new(|| {
        let start = "開始|集合|スタート|始";
        let around = "くらい|ぐらい|ごろ|ころ|頃|あたり";
        Regex::new(&format!(
            r"^(?:(?:{around}|前後|過ぎ)?(?:から|{start}|には?(?:{start})|の間に?(?:{start}))|のどこか|(?:{around})に(?:や|行|し)| +(?:{start})(?:$|[\s。、!で]))"
        ))
        .expect("終わりではない時刻の正規表現")
    });
    /// 「21時から22時に変更」は変更前後の時刻
    static CHANGED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            "^[にへ](?:時間を?)?",
            "(?:変更|変わ|ずら|移|延期|繰|遅ら|遅く|後ろ|前倒|早め(?:ます|まし|る|て|た)|リスケ)"
        ))
        .expect("変更後の時刻の正規表現")
    });
    /// 「21時から22時にします」も変更前後の時刻。「21時〜23時にします」は範囲
    static CHANGED_FROM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new("^[にへ](?:し(?:ます|まし|て|た|よう)|する|なり|なる|なっ)")
            .expect("変更後の時刻の正規表現")
    });
    static MOVED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"\b(?:moved|changed|rescheduled|pushed|postponed|delayed|shifted)\b",
            r"|\b(?:(?:mov|chang|reschedul|postpon)(?:e|es|ing)|(?:push|delay|shift)(?:s|es|ing)?)\b",
            r".* from *$"
        ))
        .expect("変更の正規表現")
    });
    static MORNING_BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:午前|朝|昼|未明|a\.?m\.?)[のは]? *$").expect("午前の正規表現")
    });

    let line_start = text[..range.start].rfind('\n').map_or(0, |at| at + 1);
    let line_end = text[range.end..]
        .find('\n')
        .map_or(text.len(), |at| range.end + at);
    let (before, after) = (&text[line_start..range.start], &text[range.end..line_end]);
    // 「20:00〜9:00 PM」の終わりは、翌日の 9:00 ではない
    let is_other_half =
        find_am_pm(after).is_some_and(|(_, half_day)| half_day.apply(to) != Some(to));
    let is_changed = CHANGED.is_match(after)
        || MOVED.is_match(before)
        || (text[range.clone()].contains("から") && CHANGED_FROM.is_match(after));
    if is_changed || NOT_END.is_match(after) {
        return Err(TimeProblem::Ambiguous);
    }
    let is_unclear = from.hour <= 12
        && (MORNING_BEFORE.is_match(before) || may_be_afternoon(text, &range, from));
    if is_unclear || is_other_half {
        return Err(TimeProblem::HalfDay);
    }
    Ok(())
}

/// 「夜」などが `span` の時刻と同じ行か、それより前にあって、9:00 が 21:00 のことかもしれないか
fn may_be_afternoon(text: &str, span: &Range<usize>, clock: Clock) -> bool {
    static EVENING: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?P<greeting>今晩は[!。\n])|(?P<noon>昼)|午後|夕|夜|晩",
            r"|(?:^|[^a-z])(?:tonight|evenings?|afternoons?|nights?|p\.?m)(?:[^a-z]|$)"
        ))
        .expect("午後の正規表現")
    });
    let line_end = text[span.end..]
        .find('\n')
        .map_or(text.len(), |at| span.end + at);
    let mut words = EVENING.captures_iter(&text[..line_end]);
    clock.hour <= 12
        && words.any(|word| match word.name("noon") {
            // 昼の 10 時や 12 時と、「5:00出発 昼に解散」の 5 時は、書かれたとおりの時刻
            Some(noon) => clock.hour < 6 && noon.start() < span.start,
            None => word.name("greeting").is_none(),
        })
}

/// 時刻に付いた午前・午後など
#[derive(Clone, Copy)]
enum HalfDay {
    Morning,
    Noon,
    Afternoon,
    Night,
    LateNight,
    /// 後ろに付いた PM。12:00 PM は正午と決まっている
    Pm,
}

impl HalfDay {
    /// 24 時間表記に直す。正午か夜中か、その日か翌日かが決まらなければ `None`
    fn apply(self, clock: Clock) -> Option<Clock> {
        let hour = match (self, clock.hour) {
            // 「21:00 AM」は食い違う。25:00 は翌日の午前 1 時なので、午前と書いてもよい
            (Self::Morning, 13..=23) => return None,
            (_, hour @ 13..) | (Self::Morning, hour @ ..=11) => hour,
            (Self::Noon, hour @ 6..) | (Self::Pm, hour @ 12) => hour,
            (Self::Noon | Self::Afternoon | Self::Pm, hour) if hour != 12 => hour + 12,
            (Self::Night, hour @ 6..=11) | (Self::LateNight, hour @ 10..=11) => hour + 12,
            _ => return None,
        };
        Clock::new(hour, clock.minute)
    }
}

/// 時刻の前後に付いた午前・午後などを読み、それを含めた範囲と時刻を返す。
/// `last` は直前の候補の終わりと、それが時刻かどうか
fn read_half_day(
    text: &str,
    span: Range<usize>,
    last: Option<(usize, bool)>,
    clock: Clock,
) -> (Range<usize>, Result<Clock, TimeProblem>) {
    /// 「前夜」「十五夜」「一晩」は、時刻に付いた夜とは限らない
    static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?:(?P<morning>午前|朝|未明)|(?P<noon>昼)|(?P<afternoon>午後|夕方)|(?P<late>深夜)",
            r"|(?:^|[^\p{Han}]|[今昨毎末週月火水木金土日曜])(?P<night>[夜晩])",
            r"|(?:^|[^a-z])(?:(?P<am>a\.?m\.?)|(?P<pm>p\.?m\.?))) *[のは、,]? *$"
        ))
        .expect("時刻の前の午前・午後の正規表現")
    });
    /// 「9 PM - 11:00 PM」「午後9〜午後11時」の 11:00 は終わりの時刻
    static RANGE_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(&format!(
            r"[0-9] *(?:(?P<half>[ap]\.?m\.?) *)?{TO} *(?:{NEXT_DAY})?$"
        ))
        .expect("範囲の終わりの正規表現")
    });
    let last_end = last.map_or(0, |(end, _)| end);
    // 「今夜9時」の今夜は日付の候補でもある。「9:00 PM 10:00」の PM は前の時刻のもの
    let from = last.map_or(0, |(end, is_time)| if is_time { end } else { 0 });
    let before = BEFORE.captures(&text[from..span.start]).and_then(|found| {
        let read = [
            ("morning", HalfDay::Morning),
            ("am", HalfDay::Morning),
            ("noon", HalfDay::Noon),
            ("afternoon", HalfDay::Afternoon),
            ("pm", HalfDay::Afternoon),
            ("late", HalfDay::LateNight),
            ("night", HalfDay::Night),
        ];
        read.into_iter().find_map(|(name, half_day)| {
            let word = found.name(name)?;
            Some((last_end.max(from + word.start()), half_day))
        })
    });
    let after = find_am_pm(&text[span.end..]);
    let start = before.map_or(span.start, |(start, _)| start);
    let end = span.end + after.map_or(0, |(len, _)| len);
    let gap = &text[last_end..start];
    let is_range_end = RANGE_END
        .captures(gap)
        .is_some_and(|found| before.is_some() || found.name("half").is_some());
    // 「翌1:00 PM」は翌日の 13:00 で、25:00 ではない。翌日の分は `read_time` で足してある
    let is_next_afternoon = after.is_some_and(|(_, half_day)| {
        let time = Clock {
            hour: clock.hour % 24,
            ..clock
        };
        text[span.clone()].starts_with('翌') && half_day.apply(time) != Some(time)
    });
    if is_range_end || is_next_afternoon {
        return (start..end, Err(TimeProblem::HalfDay));
    }

    let half_days = [before, after].map(|read| read.map(|(_, half_day)| half_day));
    let clock = match single(
        half_days
            .into_iter()
            .flatten()
            .map(|read| read.apply(clock)),
    ) {
        // 「朝9:00 PM」は食い違う
        Ok(Some(None)) | Err(Differ) => return (start..end, Err(TimeProblem::HalfDay)),
        Ok(Some(Some(clock))) => clock,
        Ok(None) => {
            let clock = match may_be_afternoon(text, &(start..end), clock) {
                true => Err(TimeProblem::HalfDay),
                false => Ok(clock),
            };
            return (start..end, clock);
        }
    };
    // 「翌日の午前1時」
    match find_next_day(gap).filter(|_| before.is_some()) {
        Some(next) => {
            let clock = clock.next_day().ok_or(TimeProblem::NotExist);
            (last_end + next.start()..end, clock)
        }
        None => (start..end, Ok(clock)),
    }
}

/// 時刻のすぐ後ろに付いた AM・PM と、その終わりの位置
fn find_am_pm(text: &str) -> Option<(usize, HalfDay)> {
    static AM_PM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^ *\(? *(?:(?P<am>a\.?m\.?)|(?P<pm>p\.?m\.?))(?:[^a-z]|$)")
            .expect("時刻の後ろの AM・PM の正規表現")
    });
    let found = AM_PM.captures(text)?;
    let am = found.name("am").map(|am| (am.end(), HalfDay::Morning));
    am.or_else(|| Some((found.name("pm")?.end(), HalfDay::Pm)))
}

/// 時刻の直前に付いた「翌」「翌日の」
fn find_next_day(gap: &str) -> Option<Match<'_>> {
    static AFTER_NEXT_DAY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!("{NEXT_DAY}$")).expect("翌日の正規表現"));
    AFTER_NEXT_DAY.find(gap)
}

fn read_range(from: Clock, to: Clock, next_day: bool) -> Result<StartTime, TimeProblem> {
    // 「翌1:00」「25:00」は、もう翌日を指している
    let to_has_day = next_day || to.minutes() >= DAY_MINUTES;
    let mut minutes = to.minutes() - from.minutes();
    if next_day && to.minutes() < DAY_MINUTES {
        minutes += DAY_MINUTES;
    }
    // 「22:00〜1:00」は翌日まで。「9:00〜5:00」は 12 時間制の 17:00 かもしれないので決めない
    if minutes < 0 && !to_has_day && from.hour > 12 {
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

    /// 食い違いを最後にまとめて出す
    fn assert_all(mismatches: Vec<String>) {
        assert!(mismatches.is_empty(), "\n{}", mismatches.join("\n"));
    }

    /// `/quick` (全体を読む) と「予定にする」(文章から探す) は、同じ書き方で同じ日時になる
    #[test]
    fn quick_and_message_agree_on_dates() {
        let data = test_data();
        let check = |case: &Case| {
            let (now, locale) = case.context(&data.defaults);
            let quick = parse_date(&case.text, now, locale);
            let message = find(&case.text, now, locale).date;
            (quick.ok() != case.date || message != case.date).then(|| {
                format!(
                    "{:?} ({now}, {locale:?}): {quick:?} / {message:?}, 期待 {:?}",
                    case.text, case.date
                )
            })
        };
        assert_all(data.dates.iter().filter_map(check).collect());
    }

    #[test]
    fn quick_and_message_agree_on_times() {
        let data = test_data();
        let check = |case: &Case| {
            let expected = (case.time.clone(), case.minutes);
            let quick = parse_time(&case.text);
            let message = find(&case.text, data.defaults.now, Locale::Ja);
            let values = [
                quick.ok().map(|time| (time.clock, time.minutes)),
                message.time.map(|clock| (clock, message.minutes)),
            ]
            .map(|time| {
                let (clock, minutes) = time.unzip();
                (clock.map(|clock| clock.to_string()), minutes.flatten())
            });
            (values.iter().any(|value| *value != expected) || message.date.is_some()).then(|| {
                format!(
                    "{:?}: {quick:?} / {message:?}, 期待 {expected:?}",
                    case.text
                )
            })
        };
        assert_all(data.times.iter().filter_map(check).collect());
    }

    #[test]
    fn finds_dates_times_and_durations_in_messages() {
        let data = test_data();
        let check = |case: &Case| {
            let (now, locale) = case.context(&data.defaults);
            let found = find(&case.text, now, locale);
            let values = (
                found.date,
                found.time.map(|time| time.to_string()),
                found.minutes,
            );
            let expected = (case.date, case.time.clone(), case.minutes);
            (values != expected).then(|| format!("{:?}: {values:?}, 期待 {expected:?}", case.text))
        };
        assert_all(data.messages.iter().filter_map(check).collect());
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
            ("next Saturday", DateProblem::Week),
            ("Saturday next week", DateProblem::Week),
            ("第3土曜", DateProblem::Week),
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
            ("夜12時", TimeProblem::HalfDay),
            ("12:30 AM", TimeProblem::HalfDay),
            ("夜9時〜11時", TimeProblem::HalfDay),
            ("午前9:00 PM", TimeProblem::HalfDay),
            ("今夜9時", TimeProblem::Unreadable),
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
