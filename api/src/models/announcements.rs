//! 利用者向けのお知らせ (`announcements` テーブル、#502)。
//!
//! 管理コンソール (`/admin/announcements`) で作成・編集・終了・削除し、表示期間中のものを
//! 公開用の `GET /announcements` で返す。web はダッシュボードと LP の上部にバナーで出し、
//! 閉じた記録は `id` と `revision` の組でブラウザ (localStorage) に持つ (DB には残さない)。
//!
//! 表示期間は絶対時刻なので `TIMESTAMPTZ` で持つ (予定のような JST の naive ではない)。
//! API の入出力は RFC 3339 で、JST での入力・表示は web が行う。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgExecutor;
use utoipa::ToSchema;

use crate::error::ApiError;

/// 本文の最大文字数 (日本語・英語それぞれ)。バナーは 1〜2 行で読める長さに抑える
pub const BODY_MAX_CHARS: usize = 200;
/// リンク先 URL の最大文字数
pub const LINK_URL_MAX_CHARS: usize = 500;
/// 管理コンソールの一覧に返す件数 (新しい順)。お知らせは多くても月に数件の想定
pub const ADMIN_LIST_LIMIT: i64 = 200;
/// 公開用に返す件数。バナーが画面を埋めないよう、同時に出すのはこの件数まで
pub const ACTIVE_LIMIT: i64 = 3;

/// お知らせの種類。バナーの色とラベルが変わる
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AnnouncementKind {
    /// お知らせ
    Info,
    /// メンテナンス
    Maintenance,
    /// 障害
    Incident,
}

impl AnnouncementKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Maintenance => "maintenance",
            Self::Incident => "incident",
        }
    }
}

/// 保存済みのお知らせ (管理コンソール用。作成者や更新日時も含む)
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct Announcement {
    pub id: i64,
    /// `info` / `maintenance` / `incident`
    #[schema(example = "maintenance")]
    pub kind: String,
    #[schema(example = "12月20日 3:00〜3:30 (JST) はサーバー移行のため利用できません。")]
    pub body: String,
    /// 英語表示のときの本文。無ければ日本語の本文を出す
    pub body_en: Option<String>,
    pub link_url: Option<String>,
    pub starts_at: DateTime<Utc>,
    /// 無ければ終了日時なし (終了するまで出す)
    pub ends_at: Option<DateTime<Utc>>,
    /// false なら閉じるボタンを出さない
    pub dismissible: bool,
    /// 「閉じた人にも出し直す」編集で増える。閉じた記録は `id` と組で持つ
    #[schema(example = 1)]
    pub revision: i32,
    /// 作成した管理者の Discord ユーザー ID
    #[schema(example = "123456789012345678")]
    pub created_by: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// 公開用のお知らせ (`GET /announcements`)。ログイン不要で返すので作成者などは含めない
#[derive(Debug, Clone, Serialize, ToSchema, sqlx::FromRow)]
pub struct PublicAnnouncement {
    pub id: i64,
    /// `info` / `maintenance` / `incident`
    #[schema(example = "maintenance")]
    pub kind: String,
    pub body: String,
    pub body_en: Option<String>,
    pub link_url: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub dismissible: bool,
    #[schema(example = 1)]
    pub revision: i32,
}

/// 作成・更新の入力
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AnnouncementInput {
    pub kind: AnnouncementKind,
    /// 本文 (日本語。必須、200 文字まで)
    pub body: String,
    /// 英語の本文 (任意、200 文字まで)。空なら英語表示でも日本語の本文を出す
    #[serde(default)]
    pub body_en: Option<String>,
    /// 「詳しく見る」のリンク先 (任意)。`http(s)://` の URL か、`/` から始まるサイト内のパス
    #[serde(default)]
    pub link_url: Option<String>,
    /// 表示を始める日時 (RFC 3339。web は JST で入力して `+09:00` 付きで送る)
    pub starts_at: DateTime<Utc>,
    /// 表示を終える日時 (任意。`starts_at` 以降。同じ時刻なら表示されない
    /// (予約中に取りやめたお知らせがこの形になり、そのまま編集できるように許す))
    #[serde(default)]
    pub ends_at: Option<DateTime<Utc>>,
    /// 閉じられるようにするか
    pub dismissible: bool,
    /// 更新のときだけ使う。true なら `revision` を増やし、閉じた人にももう一度表示する
    #[serde(default)]
    pub reshow: bool,
}

/// 検証・正規化済みの入力
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidAnnouncement {
    pub kind: AnnouncementKind,
    pub body: String,
    pub body_en: Option<String>,
    pub link_url: Option<String>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: Option<DateTime<Utc>>,
    pub dismissible: bool,
    pub reshow: bool,
}

impl AnnouncementInput {
    /// 本文・リンク・期間を検証し、前後の空白を除いて空の任意項目を `None` にする
    pub fn validate(self) -> Result<ValidAnnouncement, ApiError> {
        let body = self.body.trim().to_owned();
        if body.is_empty() {
            return Err(ApiError::BadRequest("body is required".into()));
        }
        check_length("body", &body, BODY_MAX_CHARS)?;
        let body_en = non_empty(self.body_en);
        if let Some(body_en) = &body_en {
            check_length("body_en", body_en, BODY_MAX_CHARS)?;
        }
        let link_url = non_empty(self.link_url);
        if let Some(link_url) = &link_url {
            check_length("link_url", link_url, LINK_URL_MAX_CHARS)?;
            if !is_allowed_link(link_url) {
                return Err(ApiError::BadRequest(
                    "link_url must be an http(s) URL or a path starting with /".into(),
                ));
            }
        }
        if let Some(ends_at) = self.ends_at
            && ends_at < self.starts_at
        {
            return Err(ApiError::BadRequest(
                "ends_at must not be before starts_at".into(),
            ));
        }
        Ok(ValidAnnouncement {
            kind: self.kind,
            body,
            body_en,
            link_url,
            starts_at: self.starts_at,
            ends_at: self.ends_at,
            dismissible: self.dismissible,
            reshow: self.reshow,
        })
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn check_length(field: &str, value: &str, max: usize) -> Result<(), ApiError> {
    if value.chars().count() > max {
        return Err(ApiError::BadRequest(format!(
            "{field} must be at most {max} characters"
        )));
    }
    Ok(())
}

/// バナーのリンクに使えるか。`javascript:` などを入れられないよう、http(s) の URL か
/// サイト内の絶対パスだけを許す (`//example.com` のようなスキーム相対 URL は外部に飛ぶので拒否する)
pub fn is_allowed_link(value: &str) -> bool {
    if value.chars().any(char::is_whitespace) {
        return false;
    }
    if let Some(rest) = value.strip_prefix('/') {
        return !rest.starts_with('/') && !rest.starts_with('\\');
    }
    match url::Url::parse(value) {
        Ok(url) => matches!(url.scheme(), "http" | "https") && url.host_str().is_some(),
        Err(_) => false,
    }
}

/// 管理コンソールの一覧 (表示開始の新しい順に [`ADMIN_LIST_LIMIT`] 件)
pub async fn list<'e>(executor: impl PgExecutor<'e>) -> sqlx::Result<Vec<Announcement>> {
    sqlx::query_as!(
        Announcement,
        r#"
        SELECT id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision,
               created_by, created_at, updated_at
        FROM announcements
        ORDER BY starts_at DESC, id DESC
        LIMIT $1
        "#,
        ADMIN_LIST_LIMIT,
    )
    .fetch_all(executor)
    .await
}

/// 1 件を行ロック付きで読む (更新・削除の監査ログに変更前を残すため)
pub async fn get_for_update<'e>(
    executor: impl PgExecutor<'e>,
    id: i64,
) -> sqlx::Result<Option<Announcement>> {
    sqlx::query_as!(
        Announcement,
        r#"
        SELECT id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision,
               created_by, created_at, updated_at
        FROM announcements
        WHERE id = $1
        FOR UPDATE
        "#,
        id,
    )
    .fetch_optional(executor)
    .await
}

pub async fn create<'e>(
    executor: impl PgExecutor<'e>,
    input: &ValidAnnouncement,
    created_by: &str,
) -> sqlx::Result<Announcement> {
    sqlx::query_as!(
        Announcement,
        r#"
        INSERT INTO announcements
            (kind, body, body_en, link_url, starts_at, ends_at, dismissible, created_by)
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
        RETURNING id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision,
                  created_by, created_at, updated_at
        "#,
        input.kind.as_str(),
        input.body,
        input.body_en,
        input.link_url,
        input.starts_at,
        input.ends_at,
        input.dismissible,
        created_by,
    )
    .fetch_one(executor)
    .await
}

/// 内容を置き換える。`reshow` なら `revision` を 1 増やす。無ければ `None`
pub async fn update<'e>(
    executor: impl PgExecutor<'e>,
    id: i64,
    input: &ValidAnnouncement,
) -> sqlx::Result<Option<Announcement>> {
    sqlx::query_as!(
        Announcement,
        r#"
        UPDATE announcements
        SET kind = $2, body = $3, body_en = $4, link_url = $5, starts_at = $6, ends_at = $7,
            dismissible = $8,
            revision = revision + CASE WHEN $9 THEN 1 ELSE 0 END,
            updated_at = now()
        WHERE id = $1
        RETURNING id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision,
                  created_by, created_at, updated_at
        "#,
        id,
        input.kind.as_str(),
        input.body,
        input.body_en,
        input.link_url,
        input.starts_at,
        input.ends_at,
        input.dismissible,
        input.reshow,
    )
    .fetch_optional(executor)
    .await
}

/// 今すぐ表示を終える (`ends_at` を現在時刻にする)。予約中 (まだ始まっていない) なら
/// `starts_at` も現在時刻に寄せ、どの時刻にも表示されない期間にする。
/// すでに終わっているものは変えずにそのまま返す。無ければ `None`
pub async fn end_now<'e>(
    executor: impl PgExecutor<'e>,
    id: i64,
) -> sqlx::Result<Option<Announcement>> {
    sqlx::query_as!(
        Announcement,
        r#"
        UPDATE announcements
        SET ends_at = CASE WHEN ends_at IS NOT NULL AND ends_at <= now() THEN ends_at ELSE now() END,
            starts_at = LEAST(starts_at, now()),
            updated_at = CASE WHEN ends_at IS NOT NULL AND ends_at <= now() THEN updated_at ELSE now() END
        WHERE id = $1
        RETURNING id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision,
                  created_by, created_at, updated_at
        "#,
        id,
    )
    .fetch_optional(executor)
    .await
}

/// 削除して、消した行を返す。無ければ `None`
pub async fn delete<'e>(
    executor: impl PgExecutor<'e>,
    id: i64,
) -> sqlx::Result<Option<Announcement>> {
    sqlx::query_as!(
        Announcement,
        r#"
        DELETE FROM announcements
        WHERE id = $1
        RETURNING id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision,
                  created_by, created_at, updated_at
        "#,
        id,
    )
    .fetch_optional(executor)
    .await
}

/// 表示期間中 (`starts_at <= now < ends_at`) のお知らせ。障害 → メンテナンス → お知らせの順、
/// 同じ種類なら新しく始まったものから [`ACTIVE_LIMIT`] 件
pub async fn list_active<'e>(
    executor: impl PgExecutor<'e>,
) -> sqlx::Result<Vec<PublicAnnouncement>> {
    sqlx::query_as!(
        PublicAnnouncement,
        r#"
        SELECT id, kind, body, body_en, link_url, starts_at, ends_at, dismissible, revision
        FROM announcements
        WHERE starts_at <= now() AND (ends_at IS NULL OR ends_at > now())
        ORDER BY CASE kind WHEN 'incident' THEN 0 WHEN 'maintenance' THEN 1 ELSE 2 END,
                 starts_at DESC, id DESC
        LIMIT $1
        "#,
        ACTIVE_LIMIT,
    )
    .fetch_all(executor)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input() -> AnnouncementInput {
        AnnouncementInput {
            kind: AnnouncementKind::Maintenance,
            body: "  メンテナンスのお知らせ  ".into(),
            body_en: Some("   ".into()),
            link_url: Some(" /changelog ".into()),
            starts_at: "2026-12-20T00:00:00+09:00".parse().unwrap(),
            ends_at: Some("2026-12-20T03:30:00+09:00".parse().unwrap()),
            dismissible: true,
            reshow: false,
        }
    }

    #[test]
    fn trims_and_drops_empty_optional_fields() {
        let valid = input().validate().unwrap();
        assert_eq!(valid.body, "メンテナンスのお知らせ");
        assert_eq!(valid.body_en, None);
        assert_eq!(valid.link_url.as_deref(), Some("/changelog"));
    }

    #[test]
    fn rejects_empty_or_too_long_body() {
        let mut i = input();
        i.body = " ".into();
        assert!(i.validate().is_err());

        let mut i = input();
        i.body = "あ".repeat(BODY_MAX_CHARS);
        assert!(i.validate().is_ok());
        let mut i = input();
        i.body = "あ".repeat(BODY_MAX_CHARS + 1);
        assert!(i.validate().is_err());

        let mut i = input();
        i.body_en = Some("a".repeat(BODY_MAX_CHARS + 1));
        assert!(i.validate().is_err());
    }

    #[test]
    fn requires_end_not_before_start() {
        let mut i = input();
        i.ends_at = Some(i.starts_at - chrono::Duration::minutes(1));
        assert!(i.validate().is_err());
        // 取りやめたお知らせ (開始 = 終了) は本文だけ直して保存し直せる
        let mut i = input();
        i.ends_at = Some(i.starts_at);
        assert!(i.validate().is_ok());
        let mut i = input();
        i.ends_at = None;
        assert!(i.validate().is_ok());
    }

    #[test]
    fn allows_only_http_links_and_site_paths() {
        for ok in [
            "https://discalendar.app/docs",
            "http://example.com",
            "/docs/maintenance?from=banner#top",
            "/",
        ] {
            assert!(is_allowed_link(ok), "{ok}");
        }
        for ng in [
            "javascript:alert(1)",
            "data:text/html,hi",
            "//evil.example.com",
            "/\\evil.example.com",
            "mailto:support@example.com",
            "https://",
            "docs",
            "https://example.com/a b",
        ] {
            assert!(!is_allowed_link(ng), "{ng}");
        }
        let mut i = input();
        i.link_url = Some("javascript:alert(1)".into());
        assert!(i.validate().is_err());
        let mut i = input();
        i.link_url = Some(format!("/{}", "a".repeat(LINK_URL_MAX_CHARS)));
        assert!(i.validate().is_err());
    }

    #[test]
    fn kind_uses_snake_case_names() {
        let kind: AnnouncementKind = serde_json::from_str(r#""incident""#).unwrap();
        assert_eq!(kind, AnnouncementKind::Incident);
        assert_eq!(kind.as_str(), "incident");
        assert!(serde_json::from_str::<AnnouncementKind>(r#""other""#).is_err());
    }
}
