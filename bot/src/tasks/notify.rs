//! 予定の通知タスク (旧 `tasks/notify.rs` 相当)。
//!
//! 60秒ごとに全ギルド横断で未来の予定を取得し、各予定の通知設定 (「num unit 前」、
//! 予定開始そのものを含む。ギルド設定 `guild_config.notify_at_start` で止められる、#181) の
//! 発火時刻 (`start - num unit`。終日予定はこれにギルド設定の「終日予定の通知時刻」を加える、#548)
//! が前回チェックした時刻から今回までの間に入っていれば `event_settings` の通知先チャンネルへ embed を送る。
//! 固定長の判定窓ではなく前回時刻を引き継ぐ可変長の窓を使うことで、1回の実行が
//! 60秒を超えても (Discord API が遅い、対象が多いなど) 未判定区間が生まれず取りこぼさない。

use std::{
    collections::{HashMap, HashSet},
    time::Duration as StdDuration,
};

use chrono::{Duration, NaiveDate, NaiveDateTime};
use poise::serenity_prelude::{self as serenity, ChannelId, HttpError};

use crate::{
    all_day_notifications::{self, AllDayTimes, EventTiming},
    data::Data,
    models::{
        event_settings, event_share_links,
        events::{self, Event},
        guild_config,
        notifications::{Notification, NotificationUnit},
        now_jst,
    },
};

const INTERVAL: StdDuration = StdDuration::from_secs(60);
/// `is_permanent_discord_error` の許可リストに無い未知の恒久エラーに対する安全網。
/// この回数 (= 分) 送信を試みても成功しなければ諦めて処理済み扱いにし、
/// last_checked が凍結され続けて全ギルドの通知処理が長期停滞するのを防ぐ
const MAX_SEND_ATTEMPTS: u32 = 5;
/// 判定窓 `[last_checked, now)` の幅がこれを超えたら、last_checked を `now - MAX_STALE_WINDOW`
/// まで早送りし、それより古い発火時刻は諦める。
///
/// 1回の `run_once` の処理 (大量送信や Discord API の遅延) には現実的な範囲で時間がかかり得るが、
/// その正当な遅延と、DB 障害で last_checked が長時間 (数時間) 更新できなかったことによる
/// 判定窓の異常な拡大を区別する必要がある。前者は「今回の run_once 呼び出し時点の now」から
/// 「次回の run_once 呼び出し時点の now」までの差 (=処理時間) にしかならないので、
/// 通常の処理時間としてまず考えられない大きさをしきい値にすれば、後者だけを検出できる
const MAX_STALE_WINDOW: Duration = Duration::hours(1);
/// Bot 起動直後の `last_checked` を遡らせる幅。通常の再起動・デプロイ (数秒〜数十秒程度) で
/// 発生し得る停止中の通知を拾うことを目的とする。
///
/// `sent_in_window` はプロセス内メモリだけの状態なので再起動で失われ、この幅の中で
/// 停止前に送信済みだった通知は「未送信」として再判定され、再送され得る。
/// これを完全に防ぐには送信済み記録を DB などに永続化する必要があるが、今回のスコープでは
/// 見送る。`MAX_STALE_WINDOW` (1時間) をそのまま使うと再送のリスク窓も1時間に広がってしまう
/// ため、通常の再起動時間を十分にカバーしつつリスクを抑えられる、より短い値にする
const STARTUP_LOOKBACK: Duration = Duration::minutes(5);

/// 1 回の判定に使う条件
struct Tick {
    /// 判定窓 `[last_checked, now)`。固定長の窓ではなく実際に経過した時間で判定することで、1回の
    /// `run_once` が (対象が多い・Discord API が遅いなどで) 60秒を超えても、その間に発火時刻を
    /// 迎えた通知を取りこぼさない
    last_checked: NaiveDateTime,
    now: NaiveDateTime,
    /// ギルドごとの「終日予定の通知時刻」(#548)。無いギルドは 0:00。
    /// 判定窓に入る通知の時刻は後から設定を変えても動かないので、周期の先頭で 1 回だけ読めば足りる
    all_day_times: HashMap<String, AllDayTimes>,
}

impl Tick {
    fn contains(&self, fire: NaiveDateTime) -> bool {
        fire >= self.last_checked && fire < self.now
    }
}

pub async fn run_loop(ctx: serenity::Context, data: Data) {
    // sleep 方式だと実際の周期が「60秒 + 前回の処理時間」になるので、処理時間を含まない
    // 一定周期で tick できる interval を使う。判定窓自体は last_checked を引き継ぐので
    // tick が多少遅れても取りこぼしは起きない。ただし既定の Burst 挙動 (処理が遅れて溜まった
    // tick を間隔を空けずに連続で返す) のままだと、Discord API の一時障害などで処理が数分
    // 遅れたときに溜まった tick がほぼ同時に発火し、MAX_SEND_ATTEMPTS (5回 = 本来5分想定) を
    // 数秒〜数十秒で使い切って諦めてしまう。Delay にして、次の tick は必ず前回の処理完了から
    // INTERVAL 後になるようにし、再試行の間隔を保証する
    let mut interval = tokio::time::interval(INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // Bot の停止中 (再起動・デプロイ・クラッシュ) に発火時刻を迎えた通知も拾えるよう、
    // 起動直後の last_checked は「今」ではなく STARTUP_LOOKBACK だけ遡った時刻にする
    // (詳細は STARTUP_LOOKBACK のコメント参照)。これを超える長期停止分は、DB 障害時と同じ
    // clamp_stale_window のロジックで次の tick までに早送りされる (陳腐化した通知として扱う)
    let mut last_checked = now_jst() - STARTUP_LOOKBACK;
    // event_settings の取得などが一時的に失敗して last_checked を進められなかった tick の
    // 再試行時に、同じ判定窓で既に送信済みの (event_id, 発火時刻) を重複送信しないための記録。
    // キーに発火分数ではなく実際の発火時刻を使うのは、待機中にユーザーが予定の開始時刻を
    // 変更すると同じ (event_id, 分数) でも発火時刻が変わり、変更後の新しい発火時刻への通知まで
    // 「送信済み」と誤判定してしまうため (last_checked が確定した頃には既に判定窓の外になり、
    // その通知が永久に送られなくなる)。last_checked が確定したら次の窓では意味を持たないのでクリアする
    let mut sent_in_window: HashSet<(i32, NaiveDateTime)> = HashSet::new();
    // is_permanent_discord_error の許可リストに無い未知の恒久エラーで送信が失敗し続けたときの
    // 試行回数。MAX_SEND_ATTEMPTS に達したら諦めて処理済み扱いにする (sent_in_window と同様、
    // last_checked が確定したら次の窓では意味を持たないのでクリアする)
    let mut failure_counts: HashMap<(i32, NaiveDateTime), u32> = HashMap::new();
    loop {
        interval.tick().await;
        let now = now_jst();
        // DB 障害などで last_checked が長期間更新できず判定窓が異常に広がっている場合、
        // 1回の run_once の処理時間による正当な遅延と区別するため、窓の幅そのものが
        // MAX_STALE_WINDOW を超えているときだけ last_checked を早送りし、それより古い
        // 発火時刻は諦める (無限に近い再送信や sent_in_window の際限ない増加を防ぐ)。
        // clamp 後も clamped 以降の発火時刻は引き続き有効な判定窓なので、そこだけ全消去すると
        // 既に送信済みだった通知が (event_settings 取得の失敗などで last_checked が進まない間に)
        // 再送信されてしまう。clamped より古い、もう二度と判定窓に入らないキーだけを間引く。
        // ただし failure_counts に記録されている (まだ MAX_SEND_ATTEMPTS に達していない)
        // 再試行中のキーより前には早送りしない: 各 run_once が長時間かかる状態で同じ通知の
        // 送信が繰り返し失敗すると、その累積処理時間だけで MAX_STALE_WINDOW を超えてしまい、
        // まだ再試行の途中にある通知を判定窓の外に押し出して失ってしまうため
        if let Some(clamped) = clamp_stale_window(last_checked, now, &failure_counts) {
            tracing::warn!(
                skipped_from = %last_checked,
                new_last_checked = %clamped,
                "notification window was too wide (likely caused by a long outage); skipping the stale part"
            );
            last_checked = clamped;
            sent_in_window.retain(|&(_, fire)| fire >= clamped);
            failure_counts.retain(|&(_, fire), _| fire >= clamped);
        }
        // DB 取得に失敗した tick で last_checked を進めてしまうと、その窓で発火するはずだった
        // 通知が二度と `is_due` の判定範囲に入らず永久に失われる。成功した時だけ確定させ、
        // 失敗した窓は次の tick でも last_checked はそのままにして再試行する
        if run_once(
            &ctx,
            &data,
            last_checked,
            now,
            &mut sent_in_window,
            &mut failure_counts,
        )
        .await
        {
            last_checked = now;
            sent_in_window.clear();
            failure_counts.clear();
        }
    }
}

/// 判定窓 `[last_checked, now)` の幅が `MAX_STALE_WINDOW` を超えていたら、
/// 早送り後の `last_checked` を返す。超えていなければ None。
///
/// 早送り先は `now - MAX_STALE_WINDOW` が基本だが、`failure_counts` に記録されている
/// (まだ `MAX_SEND_ATTEMPTS` に達していない) 再試行中の発火時刻より前には早送りしない。
/// 各 `run_once` が長時間かかる状態で同じ通知の送信が繰り返し失敗すると、その累積処理時間
/// だけで `MAX_STALE_WINDOW` を超えてしまうことがあり、単純に `now - MAX_STALE_WINDOW` まで
/// 早送りすると、まだ再試行の途中にある通知を判定窓の外に押し出して失ってしまうため
fn clamp_stale_window(
    last_checked: NaiveDateTime,
    now: NaiveDateTime,
    failure_counts: &HashMap<(i32, NaiveDateTime), u32>,
) -> Option<NaiveDateTime> {
    if now.signed_duration_since(last_checked) <= MAX_STALE_WINDOW {
        return None;
    }
    let candidate = now - MAX_STALE_WINDOW;
    let floor = failure_counts.keys().map(|&(_, fire)| fire).min();
    let clamped = match floor {
        Some(floor) if floor < candidate => floor,
        _ => candidate,
    };
    (clamped > last_checked).then_some(clamped)
}

/// 予定の取得と全予定への通知処理がすべて成功したら true。
/// 呼び出し側はこれを見て `last_checked` を更新するかどうか決める
async fn run_once(
    ctx: &serenity::Context,
    data: &Data,
    last_checked: NaiveDateTime,
    now: NaiveDateTime,
    sent_in_window: &mut HashSet<(i32, NaiveDateTime)>,
    failure_counts: &mut HashMap<(i32, NaiveDateTime), u32>,
) -> bool {
    // 配信を停止した環境でも通知待ちが残り続けないよう、Bot 側でも古い記録を掃除する。
    if let Err(error) = sqlx::query!(
        "DELETE FROM push_outbox WHERE fire_at < $1",
        now - Duration::days(1)
    )
    .execute(&data.pool)
    .await
    {
        tracing::warn!(error = %error, "failed to clean up old push outbox");
    }
    if let Err(error) = crate::recurring_events::replenish(&data.pool, now).await {
        tracing::error!(error = %error,"failed to replenish recurring events");
        return false;
    }
    let events = match events::list_notifiable(&data.pool, last_checked).await {
        Ok(events) => events,
        Err(e) => {
            tracing::error!(error = %e, "failed to fetch upcoming events");
            return false;
        }
    };
    // 予定より後に読む。先に読むと、その間に「時刻を変えてから作った予定」を変更前の時刻で判定してしまう。
    // 読めないときに 0:00 とみなして続けると二重や抜けになるので、予定を読めないときと同じくこの窓をやり直す
    let all_day_times = match all_day_notifications::load_all(&data.pool).await {
        Ok(times) => times,
        Err(e) => {
            tracing::error!(error = %e, "failed to fetch all-day notification times");
            return false;
        }
    };
    let tick = Tick {
        last_checked,
        now,
        all_day_times,
    };
    let mut all_ok = true;
    for event in &events {
        if !notify_for_event(
            &ctx.http,
            data,
            event,
            &tick,
            sent_in_window,
            failure_counts,
        )
        .await
        {
            all_ok = false;
        }
    }
    all_ok
}

/// この予定の通知処理が (再試行可能な失敗なく) 完了したら true
async fn notify_for_event(
    http: &serenity::Http,
    data: &Data,
    event: &Event,
    tick: &Tick,
    sent_in_window: &mut HashSet<(i32, NaiveDateTime)>,
    failure_counts: &mut HashMap<(i32, NaiveDateTime), u32>,
) -> bool {
    // 先に今回送る通知があるかを手元のスナップショットで絞ってから予定を引き直す。
    // 全未来予定に対して毎 tick SELECT すると、予定が増えるほど DB 負荷とタスクの所要時間が
    // 際限なく伸びてしまうため、候補がある予定だけを引き直す。
    if due_notifications(event, tick).is_empty() {
        return true;
    }
    // `events` は周期の先頭でまとめて取得したもので、先の予定の Discord 投稿を待っている間に
    // 削除・日時の変更が入り得る (#461)。投稿 (と Push の登録) の直前に予定を引き直し、
    // 削除済みなら何も送らず、変更されていれば最新の内容で通知の要否を判定し直す
    let event = match events::find(&data.pool, &event.guild_id, event.id).await {
        Ok(Some(fresh)) => fresh,
        // 削除された (ゴミ箱を含む) 予定は通知しない。再試行しても状況は変わらないので処理済み扱い。
        // 以前の送信失敗で残った再試行の記録も捨てる (clamp_stale_window の早送りを止めないように)
        Ok(None) => {
            failure_counts.retain(|&(id, _), _| id != event.id);
            return true;
        }
        Err(e) => {
            tracing::error!(error = %e, event_id = event.id, "failed to re-fetch event before notifying");
            return false;
        }
    };
    let event = &event;
    let (start, end) = effective_range(event);
    let saved = event.notifications();
    let due = due_notifications(event, tick);
    if due.is_empty() {
        return true;
    }

    // 開始時刻に通知しないギルド (#181) では、自動で足した 0 分前を候補から外す。
    // 通知先と同じタイミングで引く (候補がある予定だけ、tick ごとに 1 回)
    let config = match guild_config::get(&data.pool, &event.guild_id).await {
        Ok(config) => config,
        Err(e) => {
            tracing::error!(error = %e, guild_id = event.guild_id, "failed to fetch guild config");
            return false;
        }
    };
    let due = if config.notify_at_start {
        due
    } else {
        without_start_notification(due, &saved)
    };
    if due.is_empty() {
        return true;
    }
    // Discord のチャンネル未設定・送信失敗とは独立に、同じ発火判定を API へ渡す。
    // UNIQUE(event_id, fire_at) により再試行・Bot 再起動でも同じ通知待ちは増えない。
    let mut all_enqueued = true;
    for (_, fire) in &due {
        if let Err(error) = sqlx::query!(
            "INSERT INTO push_outbox (event_id, fire_at, start_at) SELECT id, $2, $3 FROM events WHERE id = $1 AND deleted_at IS NULL AND EXISTS (SELECT 1 FROM push_subscriptions WHERE NOT disabled) ON CONFLICT (event_id, fire_at) DO NOTHING",
            event.id, *fire, start
        ).execute(&data.pool).await {
            tracing::error!(event_id = event.id, error = %error, "failed to enqueue push notification");
            all_enqueued = false;
        }
    }
    // Discord 送信済みでも enqueue は再試行する。片方の障害で他方を止めない。
    let mut due = due;
    due.retain(|(_, fire)| !sent_in_window.contains(&(event.id, *fire)));
    if due.is_empty() {
        return all_enqueued;
    }
    let setting = match event_settings::get(&data.pool, &event.guild_id).await {
        Ok(Some(setting)) => setting,
        Ok(None) => return all_enqueued,
        Err(e) => {
            tracing::error!(error = %e, guild_id = event.guild_id, "failed to fetch notification channel");
            // 一時的な DB エラーの可能性があるので、次の tick で同じ判定窓のまま再試行できるよう false を返す
            return false;
        }
    };
    // event_settings.channel_id は制約のない TEXT なので、旧データや手動修正で "0" が
    // 入っている可能性がある。ChannelId::new(0) は panic するので、u64 ではなく
    // NonZeroU64 としてパースし、0 も不正値として弾く
    let Ok(channel_id) = setting
        .channel_id
        .parse::<std::num::NonZeroU64>()
        .map(ChannelId::from)
    else {
        tracing::warn!(
            channel_id = setting.channel_id,
            "invalid channel id in event_settings"
        );
        // Discord は再試行しても直らないが、enqueue の結果は引き継ぐ。
        return all_enqueued;
    };

    let token = match event_share_links::get_token(&data.pool, &event.guild_id, event.id).await {
        Ok(token) => token,
        Err(e) => {
            tracing::error!(error = %e, event_id = event.id, "failed to fetch notification share link");
            return false;
        }
    };
    let locale = match crate::i18n::guild_locale(&data.pool, &event.guild_id).await {
        Ok(locale) => locale,
        Err(error) => {
            tracing::warn!(%error, "failed to read notification language");
            return false;
        }
    };
    let mut links = NotificationLinks::new(&data.site_base_url, event, token.as_deref());
    links.locale = locale;

    let mut all_sent = all_enqueued;
    for (notification, fire) in due {
        let key = (event.id, fire);
        let headline = if event.is_all_day {
            all_day_headline(notification, tick.now.date(), start.date(), locale)
        } else {
            headline(notification, locale)
        };
        if send_notification(http, channel_id, event, &headline, start, end, &links).await {
            sent_in_window.insert(key);
            failure_counts.remove(&key);
            continue;
        }
        // Discord API やネットワークの一時障害で embed もフォールバックも失敗した場合、
        // 送信済みとして記録すると次の判定窓で二度と再試行されず失われてしまう。
        // ただし is_permanent_discord_error の許可リストに無い未知の恒久エラーだと
        // この失敗が延々と繰り返され、last_checked が凍結されたまま他の全ギルドの
        // 通知まで巻き込んで長期停滞し得るので、一定回数を超えたら諦めて処理済み扱いにする
        let attempts = failure_counts.entry(key).or_insert(0);
        *attempts += 1;
        if *attempts >= MAX_SEND_ATTEMPTS {
            tracing::error!(
                event_id = event.id,
                attempts = *attempts,
                "giving up on notification after repeated failures"
            );
            sent_in_window.insert(key);
            failure_counts.remove(&key);
        } else {
            all_sent = false;
        }
    }
    all_sent
}

/// 判定窓 `[last_checked, now)` に発火時刻が入る通知と、その発火時刻。
/// 予定開始そのものへの通知を、他の「num unit 前」の通知と同じ仕組みで扱う。
/// ギルド設定で開始時刻の通知を止めているか (#181) はここでは見ない (呼び出し側で
/// 候補があるときだけ設定を引いて `without_start_notification` で外す)。
///
/// 終日予定の通知時刻 (#548) を変えた日は、「1時間前」と開始時刻の通知のように違う通知の発火時刻が
/// 重なることがあるので、同じ時刻のものは 1 回にまとめる。自動で足した開始時刻の通知は最後に
/// 並ぶので、重なったときは予定に保存された通知のほうが残る (開始時刻の通知を止めているギルドでも消えない)
fn due_notifications(event: &Event, tick: &Tick) -> Vec<(Notification, NaiveDateTime)> {
    let midnight = AllDayTimes::default();
    let times = tick.all_day_times.get(&event.guild_id).unwrap_or(&midnight);
    let timing = EventTiming {
        start_at: event.start_at,
        is_all_day: event.is_all_day,
        created_at: event.created_at,
    };
    let mut seen = HashSet::new();
    with_start_notification(event.notifications())
        .into_iter()
        .filter_map(|notification| {
            let fire =
                all_day_notifications::fire_at(&timing, notification.total_minutes(), times)?;
            (tick.contains(fire) && seen.insert(fire)).then_some((notification, fire))
        })
        .collect()
}

/// 予定に保存された通知に、開始時刻そのもの (0 分前) の通知を足して重複を除く。
/// web のフォームや API は同じ通知の重複を弾かないので、送信前に一度だけに絞る
/// (0 分前の開始時刻通知が DB に保存されていた場合もここで一本化される)
fn with_start_notification(mut saved: Vec<Notification>) -> Vec<Notification> {
    saved.push(Notification::new(0, NotificationUnit::Minutes));
    dedup_notifications(saved)
}

/// ギルド設定で開始時刻の通知を止めている (#181) ときに、自動で足した 0 分前の候補を外す。
/// 予定に保存された通知の中に 0 分前が明示されていれば (API を直接叩いた場合など)、それは
/// 予定側の指定として残す (api の `Notification::fire_minutes` と同じ規則)
fn without_start_notification(
    due: Vec<(Notification, NaiveDateTime)>,
    saved: &[Notification],
) -> Vec<(Notification, NaiveDateTime)> {
    if saved.iter().any(|n| n.total_minutes() == 0) {
        return due;
    }
    due.into_iter()
        .filter(|(notification, _)| notification.total_minutes() != 0)
        .collect()
}

/// 同じ発火時刻 (分換算値) を持つ通知の重複を除く (最初に現れた1件だけを残す)。
/// 「60分前」と「1時間前」のように `Notification` の構造体としては異なっても
/// `total_minutes()` が一致するものは同じタイミングで二重に通知してしまうため、
/// キーには構造体ではなく換算後の分数を使う
fn dedup_notifications(notifications: Vec<Notification>) -> Vec<Notification> {
    let mut seen = HashSet::new();
    notifications
        .into_iter()
        .filter(|n| seen.insert(n.total_minutes()))
        .collect()
}

/// 終日予定は開始日・終了日それぞれ 0:00 に丸めた範囲で判定・表示する (web / api と同じ規約)
fn effective_range(event: &Event) -> (NaiveDateTime, NaiveDateTime) {
    if event.is_all_day {
        let midnight = |dt: NaiveDateTime| {
            dt.date()
                .and_hms_opt(0, 0, 0)
                .expect("midnight is always valid")
        };
        (midnight(event.start_at), midnight(event.end_at))
    } else {
        (event.start_at, event.end_at)
    }
}

/// embed かフォールバックのプレーンテキストのいずれかが実際に届いたら true。
/// チャンネル削除・権限剥奪など再試行しても直らない Discord API エラーの場合も、
/// これ以上 last_checked を止めて他ギルドの通知まで巻き込まないよう true (処理済み) を返す
async fn send_notification(
    http: &serenity::Http,
    channel_id: ChannelId,
    event: &Event,
    headline: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
    links: &NotificationLinks,
) -> bool {
    let mut sanitized;
    let event = if event.discord_channel_id.is_some() {
        sanitized = event.clone();
        if let Ok(guild_id) = event
            .guild_id
            .parse::<std::num::NonZeroU64>()
            .map(serenity::GuildId::from)
        {
            crate::checks::redact_private_event_channels_for_everyone(
                None,
                http,
                guild_id,
                std::slice::from_mut(&mut sanitized),
            )
            .await;
        } else {
            sanitized.discord_channel_id = None;
        }
        &sanitized
    } else {
        event
    };
    let embed = build_embed(event, headline, start, end, links);
    let (mentions, allowed) =
        crate::models::notification_mentions::message_mentions(&event.notification_mentions);
    let result = channel_id
        .send_message(
            http,
            serenity::CreateMessage::new()
                .embed(embed)
                .content(&mentions)
                .allowed_mentions(allowed.clone())
                .components(vec![links.buttons()]),
        )
        .await;
    if let Err(e) = result {
        tracing::warn!(
            error = %e,
            channel_id = channel_id.get(),
            "failed to send notification embed, falling back to plain text"
        );
        let content = build_plain_text(event, headline, start, end, links);
        let content = if mentions.is_empty() {
            content
        } else {
            format!("{mentions}\n{content}")
        };
        // 自由入力中のメンションは build_plain_text で無効化し、選択された対象だけを許可する
        if let Err(e) = channel_id
            .send_message(
                http,
                serenity::CreateMessage::new()
                    .content(content)
                    .allowed_mentions(allowed),
            )
            .await
        {
            if is_permanent_discord_error(&e) {
                tracing::error!(
                    error = %e,
                    channel_id = channel_id.get(),
                    "notification channel is permanently unreachable, giving up"
                );
                return true;
            }
            tracing::error!(error = %e, channel_id = channel_id.get(), "failed to send notification");
            return false;
        }
    }
    true
}

/// Unknown Channel / Missing Access / Missing Permissions / Archived Thread は
/// 再試行しても直らないことが明確な Discord のエラーコード
/// (`/init` はスレッドも通知先チャンネルとして保存できるので、そのスレッドが後から
/// ロック・アーカイブされると Archived Thread で恒久的に送信できなくなる)。
/// HTTP ステータスコード (4xx かどうか) だけで判定すると、408 (Request Timeout) のような
/// 一時的なエラーまで巻き込んでしまうため、Discord 固有のエラーコードのホワイトリストで絞り込む。
/// これにより未知のエラーコードは安全側に倒れて一時的な障害として再試行対象のままになる
const PERMANENT_DISCORD_ERROR_CODES: [isize; 4] = [
    10003, // Unknown Channel
    50001, // Missing Access
    50013, // Missing Permissions
    50083, // Thread is archived
];

pub(super) fn is_permanent_discord_error(error: &serenity::Error) -> bool {
    let serenity::Error::Http(http_error) = error else {
        return false;
    };
    let HttpError::UnsuccessfulRequest(response) = http_error else {
        return false;
    };
    is_permanent_error_code(response.error.code)
}

/// `serenity::ErrorResponse` (`#[non_exhaustive]`) を経由せずテストできるよう、
/// Discord のエラーコードだけを見る判定をここに切り出す
fn is_permanent_error_code(code: isize) -> bool {
    PERMANENT_DISCORD_ERROR_CODES.contains(&code)
}

/// 時間指定の予定の見出し。
/// 「以下の予定が開催されます」(開始時刻通知) / 「30分後に以下の予定が開催されます」(事前通知)
fn headline(notification: Notification, locale: crate::i18n::Locale) -> String {
    if locale == crate::i18n::Locale::En {
        return if notification.num == 0 {
            "The following event is starting".into()
        } else {
            format!(
                "The following event starts in {}",
                notification.localized(locale).trim_end_matches(" before")
            )
        };
    }
    if notification.num == 0 {
        "以下の予定が開催されます".to_owned()
    } else {
        format!(
            "{}に以下の予定が開催されます",
            notification.to_string().replace('前', "後")
        )
    }
}

/// 終日予定の見出し (#548)。「今日は以下の予定があります」「3日後に以下の予定があります」
///
/// 終日予定には開始の時刻が無いので、「1時間後に」ではなく、送る日から予定の初日までの日数で書く。
/// 発火の日ではなく送る日を見るのは、日付をまたいで送るとき (23:59 の通知や送信のやり直し) に
/// 「明日は」が 1 日ずれないようにするため。
///
/// 時間・分で指定した事前通知は、当日の通知や「1日前」と同じ日に届くことがある。日数だけだと同じ文が
/// 2 回届いて二重送信に見えるので、どの通知かを添える
fn all_day_headline(
    notification: Notification,
    sent_on: NaiveDate,
    starts_on: NaiveDate,
    locale: crate::i18n::Locale,
) -> String {
    use crate::i18n::Locale;

    let days = (starts_on - sent_on).num_days().max(0);
    let (count, unit_ja, unit_en) = if days % 7 == 0 {
        (days / 7, "週間", "week")
    } else {
        (days, "日", "day")
    };
    let headline = match (days, locale) {
        (0, Locale::Ja) => "今日は以下の予定があります".to_owned(),
        (1, Locale::Ja) => "明日は以下の予定があります".to_owned(),
        (_, Locale::Ja) => format!("{count}{unit_ja}後に以下の予定があります"),
        (0, Locale::En) => "The following event starts today".to_owned(),
        (1, Locale::En) => "The following event starts tomorrow".to_owned(),
        (_, Locale::En) => format!(
            "The following event starts in {count} {unit_en}{}",
            if count == 1 { "" } else { "s" }
        ),
    };
    if notification.total_minutes() % (24 * 60) == 0 {
        return headline;
    }
    let reminder = notification.localized(locale);
    match locale {
        Locale::Ja => format!("{headline} ({reminder}の通知)"),
        Locale::En => format!("{headline} (reminder set for {reminder})"),
    }
}

/// 通知から辿る URL。`calendar` はその予定の詳細を開く (#542)。共有リンクは発行済みの場合だけ案内する。
struct NotificationLinks {
    calendar: String,
    share: Option<String>,
    locale: crate::i18n::Locale,
}

impl NotificationLinks {
    /// `event` は送信直前に引き直した予定を渡す (日時が古いと、リンクの日付も古くなる)
    fn new(site_base_url: &str, event: &Event, token: Option<&str>) -> Self {
        let base = site_base_url.trim_end_matches('/');
        Self {
            locale: crate::i18n::Locale::Ja,
            calendar: crate::dashboard_links::event_url(
                base,
                &event.guild_id,
                event.id,
                event.start_at,
            ),
            share: token.map(|token| format!("{base}/share/{token}")),
        }
    }

    fn buttons(&self) -> serenity::CreateActionRow {
        let mut buttons = vec![
            serenity::CreateButton::new_link(&self.calendar)
                .label(self.locale.text("カレンダーで開く", "Open calendar")),
        ];
        if let Some(url) = &self.share {
            buttons.push(
                serenity::CreateButton::new_link(url)
                    .label(self.locale.text("詳細を見る", "View details")),
            );
        }
        serenity::CreateActionRow::Buttons(buttons)
    }
}

fn build_embed(
    event: &Event,
    headline: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
    links: &NotificationLinks,
) -> serenity::CreateEmbed {
    let color = event.color.trim_start_matches('#');
    let color = u32::from_str_radix(color, 16).unwrap_or(0xff0000);
    let mut embed = serenity::CreateEmbed::new()
        .title(&event.name)
        .url(&links.calendar)
        .colour(color)
        .author(serenity::CreateEmbedAuthor::new(headline))
        .field(
            links.locale.text("日時", "Date/time"),
            crate::datetime::format_date_range_localized(
                event.is_all_day,
                start,
                end,
                links.locale,
            ),
            false,
        );
    if let Some(description) = &event.description {
        embed = embed.description(description);
    }
    if let Some(location) = event.location_field() {
        embed = embed.field(links.locale.text("場所", "Location"), location, false);
    }
    embed
}

/// embed の送信に失敗したとき用のプレーンテキスト版
fn build_plain_text(
    event: &Event,
    headline: &str,
    start: NaiveDateTime,
    end: NaiveDateTime,
    links: &NotificationLinks,
) -> String {
    use std::fmt::Write as _;

    let mut content = String::new();
    let _ = writeln!(content, ":bell: {headline}\n");
    let _ = writeln!(content, "**{}**", event.name);
    if let Some(description) = &event.description {
        let _ = writeln!(content, "{}\n", description);
    }
    if let Some(location) = event.location_field() {
        let indented = location.replace('\n', "\n　");
        let _ = writeln!(
            content,
            "**{}**\n　{}",
            links.locale.text("場所", "Location"),
            indented
        );
    }
    let _ = writeln!(
        content,
        "**{}**\n　{}",
        links.locale.text("日時", "Date/time"),
        crate::datetime::format_date_range_localized(event.is_all_day, start, end, links.locale)
    );
    let _ = writeln!(
        content,
        "{}: {}",
        links.locale.text("カレンダーで開く", "Open calendar"),
        links.calendar
    );
    if let Some(url) = &links.share {
        let _ = writeln!(
            content,
            "{}: {url}",
            links.locale.text("詳細を見る", "View details")
        );
    }
    content
        .replace("@everyone", "@\u{200b}everyone")
        .replace("@here", "@\u{200b}here")
        .replace("<@", "<@\u{200b}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datetime::format_date_range;

    fn dt(s: &str) -> NaiveDateTime {
        s.parse().unwrap()
    }

    /// `from` から 1 分間の判定窓 (終日予定の通知時刻を設定したギルドは無い)
    fn one_minute_from(from: NaiveDateTime) -> Tick {
        tick(from, from + Duration::minutes(1))
    }

    fn tick(last_checked: NaiveDateTime, now: NaiveDateTime) -> Tick {
        Tick {
            last_checked,
            now,
            all_day_times: HashMap::new(),
        }
    }

    /// 時間指定の予定の `minutes_before` 分前の通知が、判定窓 `[last_checked, now)` に入るか
    fn is_due(
        start: NaiveDateTime,
        minutes_before: i64,
        last_checked: NaiveDateTime,
        now: NaiveDateTime,
    ) -> bool {
        let timing = EventTiming {
            start_at: start,
            is_all_day: false,
            created_at: start,
        };
        all_day_notifications::fire_at(&timing, minutes_before, &AllDayTimes::default())
            .is_some_and(|fire| tick(last_checked, now).contains(fire))
    }

    #[sqlx::test(migrations = "../api/migrations")]
    async fn enqueue_failure_does_not_block_discord_and_retries_after_discord_sent(
        pool: sqlx::PgPool,
    ) {
        sqlx::raw_sql("INSERT INTO guilds (guild_id, name) VALUES ('111', 'テスト'); INSERT INTO event_settings (guild_id, channel_id) VALUES ('111', '222'); INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, device_name) VALUES ('user', 'https://fcm.googleapis.com/test', 'test', 'test', '端末'); ALTER TABLE push_outbox RENAME TO unavailable_push_outbox")
            .execute(&pool).await.unwrap();
        let start = dt("2026-09-07T10:00:00");
        let event = events::create(
            &pool,
            &events::NewEvent {
                guild_id: "111",
                name: "テスト",
                description: None,
                location: None,
                notifications: &[],
                color: "#0000ff",
                is_all_day: false,
                start_at: start,
                end_at: start + Duration::hours(1),
                created_at: start,
                created_by: "333",
            },
        )
        .await
        .unwrap();
        let data = Data {
            pool: pool.clone(),
            site_base_url: "https://example.com".into(),
            log_channel_id: None,
            invite_url: String::new(),
            support_guild_id: None,
            guild_sync: Default::default(),
            tasks_started: Default::default(),
            presence_tasks: Default::default(),
        };
        // Discord へは接続しない。到達不能なローカル宛先への試行回数で送信処理への到達を確認する。
        let http = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();
        let mut sent = HashSet::new();
        let mut failures = HashMap::new();
        assert!(
            !notify_for_event(
                &http,
                &data,
                &event,
                &one_minute_from(start),
                &mut sent,
                &mut failures
            )
            .await
        );
        assert_eq!(failures.get(&(event.id, start)), Some(&1));

        // Discord が既に送信済みでも、失敗していた enqueue は復旧後に再試行する。
        sent.insert((event.id, start));
        failures.clear();
        sqlx::query("ALTER TABLE unavailable_push_outbox RENAME TO push_outbox")
            .execute(&pool)
            .await
            .unwrap();
        assert!(
            notify_for_event(
                &http,
                &data,
                &event,
                &one_minute_from(start),
                &mut sent,
                &mut failures
            )
            .await
        );
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
        assert!(failures.is_empty());
    }

    /// 周期の先頭で取得した後に削除・日時変更された予定は、手元の古い内容で通知しない (#461)
    #[sqlx::test(migrations = "../api/migrations")]
    async fn events_deleted_or_rescheduled_after_fetch_are_not_notified(pool: sqlx::PgPool) {
        sqlx::raw_sql("INSERT INTO guilds (guild_id, name) VALUES ('111', 'テスト'); INSERT INTO event_settings (guild_id, channel_id) VALUES ('111', '222'); INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, device_name) VALUES ('user', 'https://fcm.googleapis.com/test', 'test', 'test', '端末')")
            .execute(&pool).await.unwrap();
        let start = dt("2026-09-07T10:00:00");
        let new_event = events::NewEvent {
            guild_id: "111",
            name: "テスト",
            description: None,
            location: None,
            notifications: &[],
            color: "#0000ff",
            is_all_day: false,
            start_at: start,
            end_at: start + Duration::hours(1),
            created_at: start,
            created_by: "333",
        };
        let deleted = events::create(&pool, &new_event).await.unwrap();
        let rescheduled = events::create(&pool, &new_event).await.unwrap();
        let kept = events::create(&pool, &new_event).await.unwrap();
        // 一覧を取得した後 (= 先の予定の投稿待ちの間) に web から削除・日時変更された状態を作る
        sqlx::query("UPDATE events SET deleted_at = $2 WHERE id = $1")
            .bind(deleted.id)
            .bind(start)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("UPDATE events SET start_at = start_at + interval '1 day', end_at = end_at + interval '1 day' WHERE id = $1")
            .bind(rescheduled.id)
            .execute(&pool)
            .await
            .unwrap();
        let data = Data {
            pool: pool.clone(),
            site_base_url: "https://example.com".into(),
            log_channel_id: None,
            invite_url: String::new(),
            support_guild_id: None,
            guild_sync: Default::default(),
            tasks_started: Default::default(),
            presence_tasks: Default::default(),
        };
        // Discord へは接続しない。到達不能なローカル宛先への試行回数で送信処理への到達を確認する。
        let http = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();
        let mut sent = HashSet::new();
        // 削除前の送信失敗で残っていた再試行の記録は、削除を確認した時点で捨てる
        let mut failures = HashMap::from([((deleted.id, start), 1)]);
        for stale in [&deleted, &rescheduled] {
            assert!(
                notify_for_event(
                    &http,
                    &data,
                    stale,
                    &one_minute_from(start),
                    &mut sent,
                    &mut failures
                )
                .await
            );
        }
        // 送信を試みておらず (失敗回数が付かない)、Push の通知待ちも積んでいない
        assert!(failures.is_empty());
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 0);

        // 変更のない予定はこれまでどおり送信を試みる
        assert!(
            !notify_for_event(
                &http,
                &data,
                &kept,
                &one_minute_from(start),
                &mut sent,
                &mut failures
            )
            .await
        );
        assert_eq!(failures.get(&(kept.id, start)), Some(&1));
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[sqlx::test(migrations = "../api/migrations")]
    async fn recurring_occurrences_have_distinct_due_keys_and_duplicate_settings_send_once(
        pool: sqlx::PgPool,
    ) {
        check_recurring_notifications(
            pool,
            crate::recurrence::Rule::Daily {
                end: crate::recurrence::Ending::Count { count: 3 },
            },
        )
        .await;
    }

    #[sqlx::test(migrations = "../api/migrations")]
    async fn yearly_occurrences_replenish_and_notify_without_duplicates(pool: sqlx::PgPool) {
        check_recurring_notifications(
            pool,
            crate::recurrence::Rule::Yearly {
                end: crate::recurrence::Ending::Count { count: 3 },
            },
        )
        .await;
    }

    async fn check_recurring_notifications(pool: sqlx::PgPool, rule: crate::recurrence::Rule) {
        sqlx::raw_sql("INSERT INTO guilds(guild_id,name) VALUES ('111','定例'); INSERT INTO event_settings(guild_id,channel_id) VALUES ('111','222'); INSERT INTO push_subscriptions(user_id,endpoint,p256dh,auth,device_name) VALUES ('user','https://fcm.googleapis.com/test','test','test','端末')").execute(&pool).await.unwrap();
        let now = dt("2026-09-21T10:00:00");
        let start = now + Duration::days(700);
        let mut tx = pool.begin().await.unwrap();
        crate::recurring_events::create_series(
            &mut tx,
            "111",
            serde_json::json!({
                "name":"定例","description":null,"color":"#2196F3","is_all_day":false,
                "notifications":[{"num":100,"unit":"weeks"},{"num":100,"unit":"weeks"}]
            }),
            &rule,
            start,
            start + Duration::hours(1),
            Some("333"),
            now,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        crate::recurring_events::replenish(&pool, now)
            .await
            .unwrap();
        let replenish_at = if matches!(rule, crate::recurrence::Rule::Yearly { .. }) {
            now + Duration::days(crate::recurrence::LOOKAHEAD_DAYS)
        } else {
            now
        };
        crate::recurring_events::replenish(&pool, replenish_at)
            .await
            .unwrap();
        let events = events::list_notifiable(&pool, now).await.unwrap();
        assert_eq!(events.len(), 3);
        let data = Data {
            pool: pool.clone(),
            site_base_url: "https://example.com".into(),
            log_channel_id: None,
            invite_url: String::new(),
            support_guild_id: None,
            guild_sync: Default::default(),
            tasks_started: Default::default(),
            presence_tasks: Default::default(),
        };
        let http = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();
        let mut sent = HashSet::new();
        let mut failures = HashMap::new();
        for event in &events {
            let fire = event.start_at - Duration::days(700);
            assert!(
                !notify_for_event(
                    &http,
                    &data,
                    event,
                    &one_minute_from(fire),
                    &mut sent,
                    &mut failures
                )
                .await
            );
            assert_eq!(failures.get(&(event.id, fire)), Some(&1));
            // Discord送信済みの再試行でもPushは重複しない。
            sent.insert((event.id, fire));
            assert!(
                notify_for_event(
                    &http,
                    &data,
                    event,
                    &one_minute_from(fire),
                    &mut sent,
                    &mut failures
                )
                .await
            );
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 3);
        sqlx::query("DELETE FROM events WHERE id=$1")
            .bind(events[0].id)
            .execute(&pool)
            .await
            .unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM push_outbox")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 2);
    }

    #[test]
    fn is_due_when_fire_time_falls_within_the_checked_window() {
        let start = dt("2026-08-23T10:00:00");
        // 30分前通知の発火時刻は 09:30:00。前回チェックが 09:29:00、今回が 09:30:00 の tick では
        // まだ発火時刻に届いていない ([09:29:00, 09:30:00) は 09:30:00 を含まない)
        assert!(!is_due(
            start,
            30,
            dt("2026-08-23T09:29:00"),
            dt("2026-08-23T09:30:00")
        ));
        // 次の tick (09:30:00 → 09:31:00) の間に発火時刻が入るので通知する
        assert!(is_due(
            start,
            30,
            dt("2026-08-23T09:30:00"),
            dt("2026-08-23T09:31:00")
        ));
        // さらに次の tick では既に過ぎているので通知しない (1回きり)
        assert!(!is_due(
            start,
            30,
            dt("2026-08-23T09:31:00"),
            dt("2026-08-23T09:32:00")
        ));
    }

    #[test]
    fn is_due_for_start_time_notification() {
        let start = dt("2026-08-23T10:00:00");
        assert!(is_due(
            start,
            0,
            dt("2026-08-23T09:59:30"),
            dt("2026-08-23T10:00:30")
        ));
        assert!(!is_due(
            start,
            0,
            dt("2026-08-23T09:58:30"),
            dt("2026-08-23T09:59:30")
        ));
    }

    #[test]
    fn is_due_covers_gaps_caused_by_slow_processing() {
        // 60秒 tick のはずが処理に時間がかかり、前回チェックから70秒空いたケース。
        // 固定長の1分窓なら取りこぼし得るが、可変長の窓なのでその間の発火時刻を確実に拾える
        let start = dt("2026-08-23T10:00:00");
        assert!(is_due(
            start,
            0,
            dt("2026-08-23T09:59:50"),
            dt("2026-08-23T10:01:00")
        ));
    }

    #[test]
    fn clamp_stale_window_leaves_normal_processing_delays_alone() {
        let last_checked = dt("2026-08-23T10:00:00");
        let no_retries = HashMap::new();
        // 1回の run_once の処理に (大量送信や Discord API の遅延で) 20分かかったケース。
        // これは正当な遅延であり、その間に発火した通知を諦めさせてはいけない
        assert_eq!(
            clamp_stale_window(last_checked, dt("2026-08-23T10:20:00"), &no_retries),
            None
        );
        // ちょうど1時間までは許容 (境界は超えたときだけ早送りする)
        assert_eq!(
            clamp_stale_window(last_checked, dt("2026-08-23T11:00:00"), &no_retries),
            None
        );
    }

    #[test]
    fn clamp_stale_window_skips_long_outages() {
        let last_checked = dt("2026-08-23T10:00:00");
        let no_retries = HashMap::new();
        // DB 障害が数時間続いた後の復旧のような、大幅な遅れは早送りする
        assert_eq!(
            clamp_stale_window(last_checked, dt("2026-08-23T13:00:00"), &no_retries),
            Some(dt("2026-08-23T12:00:00"))
        );
    }

    #[test]
    fn clamp_stale_window_protects_notifications_still_being_retried() {
        let last_checked = dt("2026-08-23T10:00:00");
        let now = dt("2026-08-23T13:00:00");
        // 通常なら now - 1時間 = 12:00:00 まで早送りするところ、10:30:00 に発火した通知が
        // まだ MAX_SEND_ATTEMPTS に達していない (failure_counts に記録がある) ので、
        // その発火時刻より前には早送りしない
        let mut retries = HashMap::new();
        retries.insert((1, dt("2026-08-23T10:30:00")), 3);
        assert_eq!(
            clamp_stale_window(last_checked, now, &retries),
            Some(dt("2026-08-23T10:30:00"))
        );
    }

    #[test]
    fn clamp_stale_window_does_not_clamp_when_retry_is_already_at_last_checked() {
        let last_checked = dt("2026-08-23T10:00:00");
        let now = dt("2026-08-23T13:00:00");
        // 再試行中の発火時刻が既に last_checked と同じ (それより前に早送りしようがない) 場合は
        // 早送り自体をしない
        let mut retries = HashMap::new();
        retries.insert((1, last_checked), 3);
        assert_eq!(clamp_stale_window(last_checked, now, &retries), None);
    }

    #[test]
    fn is_due_does_not_panic_on_overflowing_notification_values() {
        // num: u32 は API 側で値域を検証していないので、巨大な「N週間前」が保存され得る。
        // 日時演算がオーバーフローしても panic せず、単に対象外として扱う
        let start = dt("2026-08-23T10:00:00");
        let last_checked = dt("2026-08-23T09:59:00");
        let now = dt("2026-08-23T10:00:00");
        assert!(!is_due(
            start,
            i64::from(u32::MAX) * 10_080,
            last_checked,
            now
        ));
        assert!(!is_due(start, i64::MAX, last_checked, now));
        assert!(!is_due(start, i64::MIN, last_checked, now));
    }

    #[test]
    fn start_notification_is_added_once() {
        let saved = vec![
            Notification::new(30, NotificationUnit::Minutes),
            Notification::new(0, NotificationUnit::Minutes),
        ];
        assert_eq!(with_start_notification(saved.clone()), saved);
        assert_eq!(
            with_start_notification(vec![]),
            vec![Notification::new(0, NotificationUnit::Minutes)]
        );
    }

    #[test]
    fn start_notification_is_dropped_when_the_guild_turned_it_off() {
        let start = dt("2026-08-23T10:00:00");
        let saved = vec![Notification::new(30, NotificationUnit::Minutes)];
        let due = vec![
            (
                Notification::new(30, NotificationUnit::Minutes),
                dt("2026-08-23T09:30:00"),
            ),
            (Notification::new(0, NotificationUnit::Minutes), start),
        ];
        // 自動で足した 0 分前だけが消え、事前通知は残る
        assert_eq!(
            without_start_notification(due.clone(), &saved),
            vec![due[0]]
        );
        // 事前通知が無ければ何も送らない
        assert!(without_start_notification(vec![due[1]], &[]).is_empty());
        // 予定側に 0 分前が明示されていれば、それは予定の指定として残す
        let explicit = vec![Notification::new(0, NotificationUnit::Minutes)];
        assert_eq!(without_start_notification(due.clone(), &explicit), due);
    }

    /// 終日予定の通知時刻 (#548) を `changes` (変更日時, 時刻) のように変えてきたギルド "123" の判定窓
    fn tick_with_all_day_times(last_checked: &str, now: &str, changes: &[(&str, &str)]) -> Tick {
        let times = AllDayTimes::new(
            changes
                .iter()
                .map(|(at, time)| (dt(at), time.parse().unwrap()))
                .collect(),
        );
        Tick {
            all_day_times: HashMap::from([("123".to_owned(), times)]),
            ..tick(dt(last_checked), dt(now))
        }
    }

    fn all_day_event(start: &str, notifications: serde_json::Value) -> Event {
        Event {
            is_all_day: true,
            start_at: dt(start),
            end_at: dt(start),
            created_at: dt("2026-08-01T00:00:00"),
            notifications,
            ..sample_event()
        }
    }

    #[test]
    fn all_day_events_are_due_at_the_guild_time_and_timed_events_are_not_moved() {
        let changes = [("2026-08-01T12:00:00", "09:00:00")];
        let hour = serde_json::json!([{ "num": 1, "unit": "hours" }]);
        let event = all_day_event("2026-08-23T00:00:00", hour.clone());
        let fires = |event: &Event, from: &str, to: &str| -> Vec<NaiveDateTime> {
            due_notifications(event, &tick_with_all_day_times(from, to, &changes))
                .into_iter()
                .map(|(_, fire)| fire)
                .collect()
        };
        // 0:00 基準なら届いていた前日の 23:00 と当日の 0:00 には送らず、8:00 と 9:00 に送る
        assert!(fires(&event, "2026-08-22T00:00:00", "2026-08-23T08:00:00").is_empty());
        assert_eq!(
            fires(&event, "2026-08-23T08:00:00", "2026-08-23T09:01:00"),
            [dt("2026-08-23T08:00:00"), dt("2026-08-23T09:00:00")]
        );
        // 設定の無いギルドは 0:00 のまま
        let other = Event {
            guild_id: "456".to_owned(),
            ..event
        };
        assert_eq!(
            fires(&other, "2026-08-22T00:00:00", "2026-08-24T00:00:00"),
            [dt("2026-08-22T23:00:00"), dt("2026-08-23T00:00:00")]
        );
        // 時間指定の予定は動かない
        let timed = Event {
            notifications: hour,
            ..sample_event()
        };
        assert_eq!(
            fires(&timed, "2026-08-22T00:00:00", "2026-08-24T00:00:00"),
            [dt("2026-08-23T09:00:00"), dt("2026-08-23T10:00:00")]
        );
    }

    #[test]
    fn notifications_that_fall_on_the_same_moment_after_a_change_are_sent_once() {
        // 8/22 の 23:30 に 9:00 → 8:00。「1時間前」は変更前の 9:00 から数えて 8/23 の 8:00、
        // 当日の通知は新しい 8:00 で、同じ時刻になる
        let tick = tick_with_all_day_times(
            "2026-08-23T08:00:00",
            "2026-08-23T08:01:00",
            &[
                ("2026-08-01T12:00:00", "09:00:00"),
                ("2026-08-22T23:30:00", "08:00:00"),
            ],
        );
        let event = all_day_event(
            "2026-08-23T00:00:00",
            serde_json::json!([{ "num": 1, "unit": "hours" }]),
        );
        let due = due_notifications(&event, &tick);
        let hour_before = Notification::new(1, NotificationUnit::Hours);
        assert_eq!(due, [(hour_before, dt("2026-08-23T08:00:00"))]);
        // 開始時刻の通知を止めているギルドでも、予定に保存された「1時間前」は残る
        assert_eq!(
            without_start_notification(due.clone(), &event.notifications()),
            due
        );
    }

    #[test]
    fn all_day_headlines_count_the_days_until_the_event() {
        use crate::i18n::Locale::{En, Ja};
        use NotificationUnit::{Days, Hours, Minutes, Weeks};
        let date = |s: &str| s.parse::<NaiveDate>().unwrap();
        for (num, unit, sent_on, ja, en) in [
            (
                0,
                Minutes,
                "2026-08-23",
                "今日は以下の予定があります",
                "The following event starts today",
            ),
            (
                1,
                Days,
                "2026-08-22",
                "明日は以下の予定があります",
                "The following event starts tomorrow",
            ),
            (
                3,
                Days,
                "2026-08-20",
                "3日後に以下の予定があります",
                "The following event starts in 3 days",
            ),
            (
                1,
                Weeks,
                "2026-08-16",
                "1週間後に以下の予定があります",
                "The following event starts in 1 week",
            ),
            (
                14,
                Days,
                "2026-08-09",
                "2週間後に以下の予定があります",
                "The following event starts in 2 weeks",
            ),
            // 当日の通知や「1日前」と同じ日に届くものは、どの通知かを添える
            (
                1,
                Hours,
                "2026-08-23",
                "今日は以下の予定があります (1時間前の通知)",
                "The following event starts today (reminder set for 1 hour before)",
            ),
            (
                30,
                Minutes,
                "2026-08-22",
                "明日は以下の予定があります (30分前の通知)",
                "The following event starts tomorrow (reminder set for 30 minutes before)",
            ),
            // 送信が日付をまたいだら、送る日から数える。予定の日を過ぎても「-1日後」にはしない
            (
                1,
                Days,
                "2026-08-23",
                "今日は以下の予定があります",
                "The following event starts today",
            ),
            (
                0,
                Minutes,
                "2026-08-24",
                "今日は以下の予定があります",
                "The following event starts today",
            ),
        ] {
            let notification = Notification::new(num, unit);
            for (locale, expected) in [(Ja, ja), (En, en)] {
                assert_eq!(
                    all_day_headline(notification, date(sent_on), date("2026-08-23"), locale),
                    expected
                );
            }
        }
    }

    /// 終日予定は 0:00 を過ぎても、設定した時刻に Discord と端末への通知が出る (#548)
    #[sqlx::test(migrations = "../api/migrations")]
    async fn all_day_events_of_today_are_notified_at_the_chosen_time(pool: sqlx::PgPool) {
        sqlx::raw_sql("INSERT INTO guilds (guild_id, name) VALUES ('111', 'テスト'); INSERT INTO event_settings (guild_id, channel_id) VALUES ('111', '222'); INSERT INTO push_subscriptions (user_id, endpoint, p256dh, auth, device_name) VALUES ('user', 'https://fcm.googleapis.com/test', 'test', 'test', '端末'); INSERT INTO guild_all_day_notification_times (guild_id, changed_at, notification_time) VALUES ('111', '2026-09-01 12:00:00', '09:00')")
            .execute(&pool).await.unwrap();
        let start = dt("2026-09-07T00:00:00");
        let event = events::create(
            &pool,
            &events::NewEvent {
                guild_id: "111",
                name: "終日",
                description: None,
                location: None,
                notifications: &[],
                color: "#0000ff",
                is_all_day: true,
                start_at: start,
                // 複数日でも初日を基準にする
                end_at: start + Duration::days(2),
                created_at: start,
                created_by: "333",
            },
        )
        .await
        .unwrap();
        let data = Data {
            pool: pool.clone(),
            site_base_url: "https://example.com".into(),
            log_channel_id: None,
            invite_url: String::new(),
            support_guild_id: None,
            guild_sync: Default::default(),
            tasks_started: Default::default(),
            presence_tasks: Default::default(),
        };
        let http = serenity::HttpBuilder::new("test")
            .proxy("http://127.0.0.1:1")
            .ratelimiter_disabled(true)
            .build();
        let mut sent = HashSet::new();
        let mut failures = HashMap::new();
        let nine = dt("2026-09-07T09:00:00");
        for (from, due) in [
            (start, false),
            (nine, true),
            (nine + Duration::days(1), false),
        ] {
            let tick = Tick {
                all_day_times: all_day_notifications::load_all(&pool).await.unwrap(),
                ..one_minute_from(from)
            };
            // 9:00 の時点でも候補に入る (0:00 に始まった予定として外さない)
            let candidates = events::list_notifiable(&pool, from).await.unwrap();
            for candidate in &candidates {
                notify_for_event(&http, &data, candidate, &tick, &mut sent, &mut failures).await;
            }
            assert_eq!(
                failures.remove(&(event.id, nine)).is_some(),
                due,
                "{from} からの 1 分間"
            );
            assert!(failures.is_empty());
        }
        let outbox: Vec<(NaiveDateTime, NaiveDateTime)> =
            sqlx::query_as("SELECT fire_at, start_at FROM push_outbox")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(outbox, [(nine, start)]);
    }

    #[test]
    fn dedup_notifications_keeps_only_the_first_occurrence() {
        let notifications = vec![
            Notification::new(30, NotificationUnit::Minutes),
            Notification::new(1, NotificationUnit::Days),
            Notification::new(30, NotificationUnit::Minutes),
            Notification::new(0, NotificationUnit::Minutes),
        ];
        assert_eq!(
            dedup_notifications(notifications),
            vec![
                Notification::new(30, NotificationUnit::Minutes),
                Notification::new(1, NotificationUnit::Days),
                Notification::new(0, NotificationUnit::Minutes),
            ]
        );
    }

    #[test]
    fn dedup_notifications_treats_equal_minute_values_as_duplicates() {
        // 「60分前」と「1時間前」、「24時間前」と「1日前」は Notification としては別要素でも
        // total_minutes() が一致するので、どちらか片方だけ残す
        let notifications = vec![
            Notification::new(60, NotificationUnit::Minutes),
            Notification::new(1, NotificationUnit::Hours),
            Notification::new(24, NotificationUnit::Hours),
            Notification::new(1, NotificationUnit::Days),
        ];
        assert_eq!(
            dedup_notifications(notifications),
            vec![
                Notification::new(60, NotificationUnit::Minutes),
                Notification::new(24, NotificationUnit::Hours),
            ]
        );
    }

    #[test]
    fn permanent_error_codes_are_a_specific_discord_code_allowlist() {
        // Unknown Channel / Missing Access / Missing Permissions / Archived Thread は
        // 再試行しても直らない (Archived Thread は /init でスレッドを通知先にしたケース)
        assert!(is_permanent_error_code(10003));
        assert!(is_permanent_error_code(50001));
        assert!(is_permanent_error_code(50013));
        assert!(is_permanent_error_code(50083));
        // 未知のエラーコード (408 相当の一時的なものを含む) は安全側に倒し、再試行対象のままにする
        assert!(!is_permanent_error_code(0));
        assert!(!is_permanent_error_code(50035)); // Invalid Form Body
        assert!(!is_permanent_error_code(20028)); // レート制限系
    }

    #[test]
    fn effective_range_rounds_all_day_events_to_midnight() {
        let event = Event {
            id: 1,
            guild_id: "1".to_owned(),
            name: "終日".to_owned(),
            description: None,
            location: None,
            notifications: serde_json::json!([]),
            notification_mentions: serde_json::json!([]),
            color: "#0000ff".to_owned(),
            is_all_day: true,
            start_at: dt("2026-08-23T15:30:00"),
            end_at: dt("2026-08-24T09:00:00"),
            created_at: dt("2026-08-01T00:00:00"),
            created_by: None,
            updated_by: None,
            updated_at: None,
            discord_entity_type: None,
            discord_channel_id: None,
        };
        assert_eq!(
            effective_range(&event),
            (dt("2026-08-23T00:00:00"), dt("2026-08-24T00:00:00"))
        );
    }

    #[test]
    fn effective_range_keeps_exact_time_for_normal_events() {
        let event = Event {
            id: 1,
            guild_id: "1".to_owned(),
            name: "通常".to_owned(),
            description: None,
            location: None,
            notifications: serde_json::json!([]),
            notification_mentions: serde_json::json!([]),
            color: "#0000ff".to_owned(),
            is_all_day: false,
            start_at: dt("2026-08-23T10:00:00"),
            end_at: dt("2026-08-23T11:00:00"),
            created_at: dt("2026-08-01T00:00:00"),
            created_by: None,
            updated_by: None,
            updated_at: None,
            discord_entity_type: None,
            discord_channel_id: None,
        };
        assert_eq!(
            effective_range(&event),
            (dt("2026-08-23T10:00:00"), dt("2026-08-23T11:00:00"))
        );
    }

    #[test]
    fn headline_distinguishes_start_time_from_advance_notice() {
        let locale = crate::i18n::Locale::Ja;
        assert_eq!(
            headline(Notification::new(0, NotificationUnit::Minutes), locale),
            "以下の予定が開催されます"
        );
        assert_eq!(
            headline(Notification::new(30, NotificationUnit::Minutes), locale),
            "30分後に以下の予定が開催されます"
        );
        assert_eq!(
            headline(Notification::new(1, NotificationUnit::Days), locale),
            "1日後に以下の予定が開催されます"
        );
    }

    #[test]
    fn formats_date_range_for_all_day_single_and_multi_day() {
        // JST では同日でも UTC では前日から当日にまたがるため、終了日を省略しない。
        assert_eq!(
            format_date_range(false, dt("2026-08-23T00:30:00"), dt("2026-08-23T23:30:00")),
            "<t:1787412600:F> - <t:1787495400:F> (<t:1787412600:R>)"
        );
        assert_eq!(
            format_date_range(false, dt("1970-01-01T09:00:00"), dt("1970-01-01T10:00:00")),
            "<t:0:F> - <t:3600:F> (<t:0:R>)"
        );
        assert_eq!(
            format_date_range(true, dt("2026-08-23T00:00:00"), dt("2026-08-23T00:00:00")),
            "2026/08/23"
        );
        assert_eq!(
            format_date_range(true, dt("2026-08-23T00:00:00"), dt("2026-08-25T00:00:00")),
            "2026/08/23 - 2026/08/25"
        );
        assert_eq!(
            format_date_range(false, dt("2026-08-23T10:00:00"), dt("2026-08-23T11:30:00")),
            "<t:1787446800:F> - <t:1787452200:F> (<t:1787446800:R>)"
        );
        assert_eq!(
            format_date_range(false, dt("2026-08-23T22:00:00"), dt("2026-08-24T01:00:00")),
            "<t:1787490000:F> - <t:1787500800:F> (<t:1787490000:R>)"
        );
    }
    fn sample_event() -> Event {
        Event {
            id: 1,
            guild_id: "123".to_owned(),
            name: "定例".to_owned(),
            description: Some("説明".to_owned()),
            location: Some("会議室 A".to_owned()),
            notifications: serde_json::json!([]),
            notification_mentions: serde_json::json!([]),
            color: "#2196F3".to_owned(),
            is_all_day: false,
            start_at: dt("2026-08-23T10:00:00"),
            end_at: dt("2026-08-23T11:30:00"),
            created_at: dt("2026-08-01T00:00:00"),
            created_by: None,
            updated_by: None,
            updated_at: None,
            discord_entity_type: None,
            discord_channel_id: None,
        }
    }

    #[test]
    fn notification_links_open_the_event_and_include_an_issued_share_link() {
        let event = sample_event();
        for base in [
            "https://staging.discalendar.app",
            "https://staging.discalendar.app/",
        ] {
            let links = NotificationLinks::new(base, &event, None);
            assert_eq!(
                links.calendar,
                "https://staging.discalendar.app/dashboard/123?date=2026-08-23&event=1"
            );
            assert!(links.share.is_none());
            let row = serde_json::to_value(links.buttons()).unwrap();
            assert_eq!(row["components"].as_array().unwrap().len(), 1);
            assert_eq!(row["components"][0]["label"], "カレンダーで開く");
            assert_eq!(row["components"][0]["url"], links.calendar);
            assert_eq!(row["components"][0]["style"], 5);

            let token = "a".repeat(64);
            let links = NotificationLinks::new(base, &event, Some(&token));
            let row = serde_json::to_value(links.buttons()).unwrap();
            assert_eq!(row["components"].as_array().unwrap().len(), 2);
            assert_eq!(row["components"][1]["label"], "詳細を見る");
            assert_eq!(
                row["components"][1]["url"],
                format!("https://staging.discalendar.app/share/{token}")
            );
            assert_eq!(row["components"][1]["style"], 5);
        }
    }

    #[test]
    fn english_notification_units_and_links_are_localized() {
        let locale = crate::i18n::Locale::En;
        assert_eq!(
            headline(Notification::new(1, NotificationUnit::Hours), locale),
            "The following event starts in 1 hour"
        );
        assert_eq!(
            headline(Notification::new(2, NotificationUnit::Days), locale),
            "The following event starts in 2 days"
        );
        assert_eq!(
            headline(Notification::new(0, NotificationUnit::Minutes), locale),
            "The following event is starting"
        );
        let mut links =
            NotificationLinks::new("https://example.com", &sample_event(), Some("test"));
        links.locale = locale;
        let buttons = serde_json::to_value(links.buttons()).unwrap();
        assert_eq!(buttons["components"][0]["label"], "Open calendar");
        assert_eq!(buttons["components"][1]["label"], "View details");
        assert_eq!(
            crate::datetime::format_date_range_localized(
                true,
                dt("2026-12-31T00:00:00"),
                dt("2027-01-01T00:00:00"),
                locale
            ),
            "Dec 31, 2026 - Jan 01, 2027"
        );
    }

    #[test]
    fn notification_embed_and_plain_text_include_dates_and_links() {
        let mut event = sample_event();
        let headline = "30分後に以下の予定が開催されます";
        for token in [None, Some("published-token")] {
            let links = NotificationLinks::new("https://discalendar.app", &event, token);
            let embed = serde_json::to_value(build_embed(
                &event,
                headline,
                event.start_at,
                event.end_at,
                &links,
            ))
            .unwrap();
            assert_eq!(embed["url"], links.calendar);
            assert_eq!(embed["author"]["name"], headline);
            assert_eq!(
                embed["fields"][0]["value"],
                "<t:1787446800:F> - <t:1787452200:F> (<t:1787446800:R>)"
            );
            let text = build_plain_text(&event, headline, event.start_at, event.end_at, &links);
            assert!(text.contains(embed["fields"][0]["value"].as_str().unwrap()));
            assert!(text.contains(&links.calendar));
            assert!(text.contains("会議室 A"));
            assert!(text.contains(headline));
            assert_eq!(embed["fields"][1]["name"], "場所");
            assert_eq!(text.contains("詳細を見る"), token.is_some());
            if let Some(url) = &links.share {
                assert!(text.contains(url));
            }
        }
        event.name = "@everyone @here".into();
        event.description = Some("<@123> <@!123> <@&456>".into());
        let links = NotificationLinks::new("https://discalendar.app", &event, None);
        let text = build_plain_text(&event, headline, event.start_at, event.end_at, &links);
        assert!(
            !text.contains("@everyone")
                && !text.contains("@here")
                && !text.contains("<@123>")
                && !text.contains("<@!123>")
                && !text.contains("<@&456>")
        );
    }
}
