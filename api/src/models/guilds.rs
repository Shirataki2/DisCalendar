use chrono::{Duration, NaiveTime};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgExecutor, PgPool};
use utoipa::ToSchema;

use super::{
    notifications::{Notification, NotificationUnit},
    now_jst,
};
use crate::all_day_notifications;

/// Bot が参加しているギルド (`guilds` テーブル。Bot が参加/更新時に書き込む)
#[derive(Debug, Serialize, ToSchema)]
pub struct Guild {
    #[schema(example = "782502586817314816")]
    pub guild_id: String,
    pub name: String,
    pub avatar_url: Option<String>,
    #[schema(example = "ja")]
    pub locale: String,
}

pub async fn find_by_guild_id(pool: &PgPool, guild_id: &str) -> sqlx::Result<Option<Guild>> {
    sqlx::query_as!(
        Guild,
        "SELECT guild_id, name, avatar_url, locale FROM guilds WHERE guild_id = $1",
        guild_id
    )
    .fetch_optional(pool)
    .await
}

/// 指定した ID のうち Bot が参加しているギルド
pub async fn find_joined(pool: &PgPool, guild_ids: &[String]) -> sqlx::Result<Vec<Guild>> {
    sqlx::query_as!(
        Guild,
        "SELECT guild_id, name, avatar_url, locale FROM guilds WHERE guild_id = ANY($1) ORDER BY name",
        guild_ids
    )
    .fetch_all(pool)
    .await
}

/// 設定していないサーバーの「新しい予定の既定の事前通知」(#181)。
/// web のフォームがもともと持っていた初期値 (1 日前と 1 時間前) と同じで、
/// マイグレーション (`20260906111934`) の `default_notifications` の DEFAULT とも同じ値
pub const DEFAULT_NOTIFICATIONS: [Notification; 2] = [
    Notification {
        num: 1,
        unit: NotificationUnit::Days,
    },
    Notification {
        num: 1,
        unit: NotificationUnit::Hours,
    },
];

/// ギルドごとの設定。`locale` / `restricted` / `notify_at_start` / `default_notifications` / `poll_channel_id` は
/// `guild_config` テーブル、`all_day_notification_time` は `guild_all_day_notification_times` テーブル、
/// `notification_channel_id` は `/init` と共有の `event_settings` テーブル (#181)
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GuildConfig {
    /// チャンネル投稿・定期通知の言語。個人返信と端末通知には使わない。
    pub locale: String,
    #[schema(example = "782502586817314816")]
    pub guild_id: String,
    /// true の場合、予定の追加・編集・削除を管理権限
    /// (管理者 / サーバー管理 / メッセージの管理 / ロールの管理) または編集ロールを持つユーザーに限定する
    pub restricted: bool,
    /// restricted モードでも予定を編集できる Discord ロール ID
    pub editor_role_ids: Vec<String>,
    /// 予定の開始時刻に通知するか (#181)。false なら Bot は事前通知だけを送る。既定は true
    pub notify_at_start: bool,
    /// 終日予定の通知の基準にする時刻 (#548)。JST の HH:mm (00:00〜23:59)。既定は 00:00。
    /// 09:00 なら開始の通知は当日の 9:00、「1 日前」は前日の 9:00、「1 時間前」は当日の 8:00 に届く
    #[schema(example = "09:00")]
    pub all_day_notification_time: String,
    /// web で予定を新規作成するときの事前通知の初期値 (#181)。既定は 1 日前と 1 時間前
    pub default_notifications: Vec<Notification>,
    /// 通知先チャンネルの ID (`/init` またはサーバー設定で設定する)。
    /// **サーバー管理権限を持つ人にだけ返す** (それ以外は設定済みでも null。本人に見えないスタッフ専用
    /// チャンネルの ID を一般メンバーに知らせないため、[`GuildConfig::without_channel_ids`])
    #[schema(example = "782502586817314820")]
    pub notification_channel_id: Option<String>,
    /// 通知先チャンネルが設定されているか。`notification_channel_id` が伏せられていても分かるようにする
    /// (未設定なら通知は届かないので、web はその案内を出す)
    pub notification_channel_configured: bool,
    /// 日程調整の投稿先チャンネルの ID (#478)。null なら予定の通知先と同じチャンネルに投稿する。
    /// `notification_channel_id` と同じく、**サーバー管理権限を持つ人にだけ返す**
    #[schema(example = "782502586817314821")]
    pub poll_channel_id: Option<String>,
    /// 日程調整の投稿先が通知先とは別に設定されているか (`poll_channel_id` が伏せられていても分かるように)
    pub poll_channel_configured: bool,
}

impl GuildConfig {
    /// 日程調整の案内を投稿するチャンネル。専用の投稿先が無ければ予定の通知先 (#478)。
    /// Bot の投票メッセージ (`bot/src/tasks/polls.rs`) と同じ決め方にすること
    pub fn poll_destination(&self) -> Option<&str> {
        self.poll_channel_id
            .as_deref()
            .or(self.notification_channel_id.as_deref())
    }

    /// Web の権限表示と API の書き込み認可に使う最終判定 (#170)。
    pub fn can_edit_events(&self, can_manage_server: bool, roles: &[String]) -> bool {
        !self.restricted
            || can_manage_server
            || roles.iter().any(|id| self.editor_role_ids.contains(id))
    }

    /// 通知先・日程調整の投稿先チャンネルの ID を伏せる (管理権限のない呼び出し元への応答用)
    pub fn without_channel_ids(self) -> Self {
        Self {
            notification_channel_id: None,
            poll_channel_id: None,
            ..self
        }
    }
}

/// 未設定なら既定値 (restricted = false、開始時刻に通知する、終日予定の通知は 0:00 から、既定の事前通知は
/// [`DEFAULT_NOTIFICATIONS`]、通知先なし) を返す。読み取りでは行を作らない。
/// 通知先は旧スキーマに `guild_id` の一意制約が無いので、Bot (`event_settings::get`) と同じく先頭の 1 行を使う
pub async fn get_config<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
) -> sqlx::Result<GuildConfig> {
    let row = sqlx::query!(
        r#"
        SELECT
            COALESCE(gc.locale, guild.locale, 'ja') AS "locale!",
            COALESCE(gc.editor_role_ids, '{}'::text[]) AS "editor_role_ids!",
            COALESCE(gc.restricted, FALSE) AS "restricted!",
            COALESCE(gc.notify_at_start, TRUE) AS "notify_at_start!",
            COALESCE((
                SELECT to_char(notification_time, 'HH24:MI') FROM guild_all_day_notification_times
                WHERE guild_id = g.guild_id ORDER BY changed_at DESC LIMIT 1
            ), '00:00') AS "all_day_notification_time!",
            COALESCE(gc.default_notifications, $2::jsonb) AS "default_notifications!",
            gc.poll_channel_id AS "poll_channel_id?",
            es.channel_id AS "notification_channel_id?"
        FROM (SELECT $1::text AS guild_id) g
        LEFT JOIN guilds guild ON guild.guild_id = g.guild_id
        LEFT JOIN guild_config gc ON gc.guild_id = g.guild_id
        LEFT JOIN LATERAL (
            SELECT channel_id FROM event_settings WHERE guild_id = g.guild_id ORDER BY id LIMIT 1
        ) es ON TRUE
        "#,
        guild_id,
        Notification::encode_all(&DEFAULT_NOTIFICATIONS)
    )
    .fetch_one(executor)
    .await?;
    Ok(GuildConfig {
        locale: crate::i18n::Locale::resolve(&row.locale).as_str().into(),
        guild_id: guild_id.to_owned(),
        restricted: row.restricted,
        editor_role_ids: row.editor_role_ids,
        notify_at_start: row.notify_at_start,
        all_day_notification_time: row.all_day_notification_time,
        default_notifications: Notification::decode_all(&row.default_notifications),
        notification_channel_configured: row.notification_channel_id.is_some(),
        notification_channel_id: row.notification_channel_id,
        poll_channel_configured: row.poll_channel_id.is_some(),
        poll_channel_id: row.poll_channel_id,
    })
}

/// 監査ログの「変更前」として設定を読み、同じトランザクションの終わりまで行をロックする。
/// 行がまだ無いギルドでは `FOR UPDATE` だけだと何もロックできず、読み取りから upsert までの間に
/// 通常 API や別の管理リクエストが最初の行を作ると before (既定値) と実際の直前値がずれるので、
/// 先に既定値の行を `INSERT ... ON CONFLICT DO NOTHING` で確保してから `FOR UPDATE` で読む
/// (並行する upsert はこのトランザクションの完了まで行ロックで待つ。トランザクションを
/// ロールバックすれば確保した行も消える)。トランザクション内で呼ぶこと
pub async fn lock_config_for_update(
    conn: &mut PgConnection,
    guild_id: &str,
) -> sqlx::Result<GuildConfig> {
    sqlx::query!(
        "INSERT INTO guild_config (guild_id) VALUES ($1) ON CONFLICT (guild_id) DO NOTHING",
        guild_id
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "SELECT guild_id FROM guild_config WHERE guild_id = $1 FOR UPDATE",
        guild_id
    )
    .fetch_one(&mut *conn)
    .await?;
    // スナップショットには通知先 (event_settings) も入るので、`/init` や web の通知先変更が
    // 変更前と変更後の読み取りの間に割り込んで「管理者が通知先も変えた」ように記録されないよう、
    // 通知先の書き込みと同じアドバイザリロックも取っておく (トランザクション終了で外れる)
    lock_notification_channel(&mut *conn, guild_id).await?;
    get_config(&mut *conn, guild_id).await
}

/// 通知先 (`event_settings`) と日程調整の投稿先 (`guild_config.poll_channel_id`) の読み書きを直列化するギルド ID ごとのアドバイザリロック。
/// Bot の `/init` (`event_settings::set`) や日程調整の投稿 (`tasks/polls.rs`) と同じキー。トランザクション内で呼ぶこと
async fn lock_notification_channel(conn: &mut PgConnection, guild_id: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(guild_id)
        .execute(conn)
        .await?;
    Ok(())
}

/// [`upsert_config`] で変える項目。`None` の項目は今の値のまま
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GuildConfigUpdate {
    /// 編集制限。`None` なら今の値のまま (行が無ければ false)。古いフォームから他の項目を保存したときに
    /// 別の管理者が変えた値を巻き戻さないよう、変えるときだけ指定する (#456)
    pub restricted: Option<bool>,
    pub editor_role_ids: Option<Vec<String>>,
    pub notify_at_start: Option<bool>,
    pub default_notifications: Option<Vec<Notification>>,
}

impl GuildConfigUpdate {
    /// restricted だけを変える (管理コンソール用)
    pub fn restricted(restricted: bool) -> Self {
        Self {
            restricted: Some(restricted),
            ..Self::default()
        }
    }
}

/// `guild_config` の行を作る・更新する。通知先 (`event_settings`)・日程調整の投稿先・終日予定の通知時刻は含まない
/// ([`set_notification_channel`] / [`set_poll_channel`] / [`set_all_day_notification_time`])。
/// 監査ログと同じトランザクションで呼べるよう接続を受け取る。結果は [`get_config`] で読み直す
pub async fn upsert_config(
    conn: &mut PgConnection,
    guild_id: &str,
    update: &GuildConfigUpdate,
) -> sqlx::Result<()> {
    let default_notifications = update
        .default_notifications
        .as_deref()
        .map(Notification::encode_unique);
    sqlx::query!(
        r#"
        INSERT INTO guild_config (guild_id, restricted, notify_at_start, default_notifications, editor_role_ids)
        VALUES ($1, COALESCE($2::boolean, FALSE), COALESCE($3::boolean, TRUE), COALESCE($4::jsonb, $5::jsonb), COALESCE($6::text[], '{}'::text[]))
        ON CONFLICT (guild_id) DO UPDATE SET
            restricted = COALESCE($2::boolean, guild_config.restricted),
            editor_role_ids = COALESCE($6::text[], guild_config.editor_role_ids),
            notify_at_start = COALESCE($3::boolean, guild_config.notify_at_start),
            default_notifications = COALESCE($4::jsonb, guild_config.default_notifications)
        "#,
        guild_id,
        update.restricted,
        update.notify_at_start,
        default_notifications,
        Notification::encode_all(&DEFAULT_NOTIFICATIONS),
        update.editor_role_ids.as_deref()
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// 終日予定の通知時刻を変える (#548)。変更を 1 行足し、もう参照しない古い行を消す。今と同じ値なら何もしない。
///
/// [`upsert_config`] と同じトランザクションで、**コミットの直前に**呼ぶこと。
///
/// - `upsert_config` が取る `guild_config` の行ロックで、同時の変更を直列にする
/// - 変更日時を記録してからコミットするまでの間は、Bot からまだ変更が見えない。その間に 0:00 などの基準を
///   またぐと、Bot は変更前の時刻で判定したのに、あとからは変更後の時刻だったことになり、通知が二重に届くか抜ける。
///   ほかのロック待ち (まとめ投稿の送信中は数十秒かかる) を挟まなければ、その隙間はごく短い
pub async fn set_all_day_notification_time(
    conn: &mut PgConnection,
    guild_id: &str,
    time: NaiveTime,
) -> sqlx::Result<()> {
    let current = all_day_notifications::load(&mut *conn, guild_id)
        .await?
        .current();
    if current == time {
        return Ok(());
    }
    let now = now_jst();
    sqlx::query!(
        "INSERT INTO guild_all_day_notification_times (guild_id, changed_at, notification_time) VALUES ($1, $2, $3)",
        guild_id,
        now,
        time
    )
    .execute(&mut *conn)
    .await?;
    // 保持期間の始まりの時点で有効だった行は残す (それより後の通知が参照する)
    sqlx::query!(
        r#"
        DELETE FROM guild_all_day_notification_times
        WHERE guild_id = $1 AND changed_at < (
            SELECT max(changed_at) FROM guild_all_day_notification_times
            WHERE guild_id = $1 AND changed_at <= $2
        )
        "#,
        guild_id,
        now - Duration::days(all_day_notifications::HISTORY_DAYS)
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// 通知先チャンネルを設定する (`/init` と同じ `event_settings` の行を書く、#181)。
/// 戻り値は変更前のチャンネル ID (初回設定なら `None`)。
///
/// 旧スキーマには `guild_id` の一意制約が無いので `ON CONFLICT` は使えない。web と `/init` が同時に
/// 走ったときに両方が「未設定」と判断して 2 行 INSERT しないよう、Bot (`event_settings::set`) と
/// 同じギルド ID ごとのアドバイザリロックで読み取りから書き込みまでを直列化する
/// (ロックはトランザクション終了時に自動で外れる)。トランザクション内で呼ぶこと
pub async fn set_notification_channel(
    conn: &mut PgConnection,
    guild_id: &str,
    channel_id: &str,
) -> sqlx::Result<Option<String>> {
    lock_notification_channel(&mut *conn, guild_id).await?;
    let previous = sqlx::query_scalar!(
        "SELECT channel_id FROM event_settings WHERE guild_id = $1 ORDER BY id LIMIT 1",
        guild_id
    )
    .fetch_optional(&mut *conn)
    .await?;
    if previous.is_some() {
        // 旧 Bot の時代に同じギルドの行が複数できていれば、まとめて更新する
        sqlx::query!(
            "UPDATE event_settings SET channel_id = $2 WHERE guild_id = $1",
            guild_id,
            channel_id
        )
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query!(
            "INSERT INTO event_settings (guild_id, channel_id) VALUES ($1, $2)",
            guild_id,
            channel_id
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(previous)
}

/// 日程調整の投稿先を設定する (#478)。`None` なら予定の通知先と同じに戻す。
/// 投稿先を決めている最中の Bot が古い値を使わないよう、通知先と同じロックを取ってから書く。
/// トランザクション内で呼ぶこと
pub async fn set_poll_channel(
    conn: &mut PgConnection,
    guild_id: &str,
    channel_id: Option<&str>,
) -> sqlx::Result<()> {
    lock_notification_channel(&mut *conn, guild_id).await?;
    sqlx::query!(
        r#"
        INSERT INTO guild_config (guild_id, poll_channel_id) VALUES ($1, $2)
        ON CONFLICT (guild_id) DO UPDATE SET poll_channel_id = EXCLUDED.poll_channel_id
        "#,
        guild_id,
        channel_id
    )
    .execute(conn)
    .await?;
    Ok(())
}
