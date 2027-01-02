//! 予定と Discord スケジュールイベントの対応付け (`event_discord_links`、#94)。
//!
//! 「Discord のイベントとしても作成する」を有効にした予定 1 件につき 1 行。
//! 行は `events` の削除に CASCADE で追随するが、Discord 側のイベント削除は
//! ルート層が削除前にこの表を読んで明示的に行う。

use chrono::NaiveDateTime;
use sqlx::PgExecutor;

use crate::discord::DiscordEventEntityType;

/// `event_discord_links` の 1 行 (#94, #325)
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventDiscordLink {
    pub scheduled_event_id: String,
    pub entity_type: DiscordEventEntityType,
    pub channel_id: Option<String>,
}

/// ギルド単位の勧告ロック (トランザクションの終わりまで保持)。
/// 対応付けを書き込むトランザクション (作成・更新) と、ギルドの予定を一括で消す
/// トランザクションが同じ順序で取ることで、一括削除が「消す対応付けの控え」を読んでから
/// `DELETE` するまでの間に連携付きの予定が増えて、Discord 側のイベントだけ取り残されるのを防ぐ
/// (新しく作られる行は既存行の `FOR UPDATE` では待たせられない)。
/// キーはギルド ID のハッシュなので、衝突しても無関係なギルドを誤って待たせるだけで整合性には影響しない
pub async fn lock_guild<'e>(executor: impl PgExecutor<'e>, guild_id: &str) -> sqlx::Result<()> {
    sqlx::query!(
        r#"SELECT pg_advisory_xact_lock(hashtext('event_discord_links'), hashtext($1)) AS "lock""#,
        guild_id
    )
    .fetch_one(executor)
    .await?;
    Ok(())
}

/// 予定に紐付く連携情報。未連携なら `None`。他ギルドの予定 ID を指定しても返さない
pub async fn get<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    event_id: i32,
) -> sqlx::Result<Option<EventDiscordLink>> {
    let row = sqlx::query!(
        "SELECT scheduled_event_id, entity_type, channel_id FROM event_discord_links WHERE event_id = $1 AND guild_id = $2",
        event_id,
        guild_id
    )
    .fetch_optional(executor)
    .await?;
    Ok(row.map(|r| EventDiscordLink {
        scheduled_event_id: r.scheduled_event_id,
        entity_type: DiscordEventEntityType::parse_db(&r.entity_type)
            .unwrap_or(DiscordEventEntityType::External),
        channel_id: r.channel_id,
    }))
}

pub async fn insert<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    event_id: i32,
    scheduled_event_id: &str,
    entity_type: DiscordEventEntityType,
    channel_id: Option<&str>,
    created_at: NaiveDateTime,
) -> sqlx::Result<()> {
    sqlx::query!(
        r#"
        INSERT INTO event_discord_links (event_id, guild_id, scheduled_event_id, entity_type, channel_id, created_at)
        VALUES ($1, $2, $3, $4, $5, $6)
        "#,
        event_id,
        guild_id,
        scheduled_event_id,
        entity_type.as_str(),
        channel_id,
        created_at
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// この scheduled_event_id を指す対応付けがあるか。
/// COMMIT の応答を受け取れなかったとき (実際には確定しているかもしれない) に、
/// 作った Discord イベントを消してよいかを別の接続で確かめるのに使う
pub async fn exists_by_scheduled_event_id<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    scheduled_event_id: &str,
) -> sqlx::Result<bool> {
    let row = sqlx::query!(
        r#"
        SELECT 1 AS "one!"
        FROM event_discord_links
        WHERE guild_id = $1 AND scheduled_event_id = $2
        "#,
        guild_id,
        scheduled_event_id
    )
    .fetch_optional(executor)
    .await?;
    Ok(row.is_some())
}

/// 対応先と開催場所を更新する (Discord 側で手動削除されたイベントを作り直したとき、
/// または開催場所を外部 ↔ ボイス / ステージで切り替えたとき)
pub async fn update<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    event_id: i32,
    scheduled_event_id: &str,
    entity_type: DiscordEventEntityType,
    channel_id: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query!(
        r#"
        UPDATE event_discord_links
        SET scheduled_event_id = $3, entity_type = $4, channel_id = $5
        WHERE event_id = $1 AND guild_id = $2
        "#,
        event_id,
        guild_id,
        scheduled_event_id,
        entity_type.as_str(),
        channel_id
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// 対応付けを外す (予定は残す)。消せたら `true`
pub async fn delete<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
    event_id: i32,
) -> sqlx::Result<bool> {
    let result = sqlx::query!(
        "DELETE FROM event_discord_links WHERE event_id = $1 AND guild_id = $2",
        event_id,
        guild_id
    )
    .execute(executor)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// ギルドの対応付けの scheduled_event_id をすべて返す。
/// 管理コンソールの一括削除で、消す予定に紐付く Discord イベントを控えるのに使う
pub async fn list_scheduled_event_ids<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
) -> sqlx::Result<Vec<String>> {
    let rows = sqlx::query!(
        "SELECT scheduled_event_id FROM event_discord_links WHERE guild_id = $1",
        guild_id
    )
    .fetch_all(executor)
    .await?;
    Ok(rows.into_iter().map(|r| r.scheduled_event_id).collect())
}

// ponytail: プロセス全体で最大5接続。処理量が必要になったら専用プールと設定値へ移す。
// テストは1プロセスで並列に走り、別々のDBのテスト同士で枠を取り合うので広げる。
static WRITER_CONNECTIONS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(if cfg!(test) { 32 } else { 5 });

pub struct WriterGuard {
    // 宣言順にdropし、接続を閉じてから枠を返す。
    _connection: sqlx::PgConnection,
    _permit: tokio::sync::SemaphorePermit<'static>,
}

/// 外部API呼び出しからDB確定・補償まで、複数プロセスのwriterを直列化する。
/// 待機中にプールを埋めないよう、競合時は即座に409で返す。
/// ponytail: ギルド単位の直列化。競合が増えたら予定単位と一括削除用の共有ロックに分ける。
pub async fn lock_writer(
    pool: &sqlx::PgPool,
    guild_id: &str,
) -> Result<WriterGuard, crate::error::ApiError> {
    use sqlx::Connection as _;
    let permit = WRITER_CONNECTIONS.try_acquire().map_err(|_| {
        crate::error::ApiError::Conflict("event writer capacity reached; retry later".into())
    })?;
    // 通常プールが1接続でも内側のトランザクションを進められる専用接続。
    // プールに戻さず、キャンセル・panicでも接続終了でセッションロックを解放する。
    let mut conn = sqlx::PgConnection::connect_with(pool.connect_options().as_ref()).await?;
    let locked: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext('event_writer'), hashtext($1))")
            .bind(guild_id)
            .fetch_one(&mut conn)
            .await?;
    if !locked {
        return Err(crate::error::ApiError::Conflict(
            "another event operation is in progress; retry later".into(),
        ));
    }
    Ok(WriterGuard {
        _connection: conn,
        _permit: permit,
    })
}
