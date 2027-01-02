//! 日程調整で回答してほしい人 (#545)。未回答の決め方を Web / api と Bot で揃える。
use sqlx::PgConnection;

/// 回答してほしい人のうち、答えていない候補が残っている人。
/// 候補を変更・追加すると、その候補に答えるまで未回答に戻る
pub async fn unanswered(conn: &mut PgConnection, poll_id: i32) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar(
        "SELECT i.user_id FROM schedule_poll_invitees i
         WHERE i.poll_id = $1 AND EXISTS (
             SELECT 1 FROM schedule_poll_options o
             WHERE o.poll_id = i.poll_id AND NOT EXISTS (
                 SELECT 1 FROM schedule_poll_votes v
                 WHERE v.option_id = o.id AND v.user_id = i.user_id))
         ORDER BY i.user_id",
    )
    .bind(poll_id)
    .fetch_all(conn)
    .await
}

/// 呼びかけの先頭に並べるメンション
pub fn mentions(user_ids: &[String]) -> String {
    user_ids
        .iter()
        .map(|id| format!("<@{id}>"))
        .collect::<Vec<_>>()
        .join(" ")
}
