use sqlx::{PgConnection, PgExecutor, PgPool};

/// 予定の通知先チャンネル (`event_settings` テーブル)。`/init` で設定し、通知の定期タスク (#4) が読む
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventSettings {
    pub guild_id: String,
    pub channel_id: String,
}

/// ギルドの通知先。未設定なら `None`。
/// 旧スキーマには `guild_id` の一意制約がないので、複数行あっても先頭の 1 行を使う
pub async fn get(pool: &PgPool, guild_id: &str) -> sqlx::Result<Option<EventSettings>> {
    fetch(pool, guild_id).await
}

pub(crate) async fn fetch<'e>(
    executor: impl PgExecutor<'e>,
    guild_id: &str,
) -> sqlx::Result<Option<EventSettings>> {
    sqlx::query_as!(
        EventSettings,
        "SELECT guild_id, channel_id FROM event_settings WHERE guild_id = $1 ORDER BY id LIMIT 1",
        guild_id
    )
    .fetch_optional(executor)
    .await
}

/// 通知先を設定する。既に設定があれば置き換え、なければ追加する。
/// 戻り値は変更前の通知先 (初回設定なら `None`)
pub async fn set(
    pool: &PgPool,
    guild_id: &str,
    channel_id: &str,
) -> sqlx::Result<Option<EventSettings>> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, guild_id).await?;
    let previous = fetch(&mut *tx, guild_id).await?;
    if previous.is_some() {
        // 旧 Bot の時代に同じギルドの行が複数できていれば、まとめて更新する
        sqlx::query!(
            "UPDATE event_settings SET channel_id = $2 WHERE guild_id = $1",
            guild_id,
            channel_id
        )
        .execute(&mut *tx)
        .await?;
    } else {
        insert(&mut tx, guild_id, channel_id).await?;
    }
    tx.commit().await?;
    Ok(previous)
}

/// 通知先が未設定のときだけ設定する (#540)。
/// すでに設定されていれば書き換えず、その設定を返す (設定できたら `None`)
pub async fn set_if_unset(
    pool: &PgPool,
    guild_id: &str,
    channel_id: &str,
) -> sqlx::Result<Option<EventSettings>> {
    let mut tx = pool.begin().await?;
    lock(&mut tx, guild_id).await?;
    let existing = fetch(&mut *tx, guild_id).await?;
    if existing.is_none() {
        insert(&mut tx, guild_id, channel_id).await?;
    }
    tx.commit().await?;
    Ok(existing)
}

/// 一意制約がないので ON CONFLICT は使えない。同じギルドの設定が同時に走ったときに
/// 両方が「未設定」と判断して 2 行 INSERT しないよう、ギルド ID ごとのアドバイザリロックで
/// 読み取りから書き込みまでを直列化する (ロックはトランザクション終了時に自動で外れる)
async fn lock(conn: &mut PgConnection, guild_id: &str) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(guild_id)
        .execute(conn)
        .await?;
    Ok(())
}

async fn insert(conn: &mut PgConnection, guild_id: &str, channel_id: &str) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO event_settings (guild_id, channel_id) VALUES ($1, $2)",
        guild_id,
        channel_id
    )
    .execute(conn)
    .await?;
    Ok(())
}
