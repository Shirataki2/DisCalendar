# DisCalendar API

DisCalendar の REST API (Rust / actix-web 4 / sqlx 0.9 / PostgreSQL)。
旧実装 (`tmp/DisCalendarV2/api`: actix-web 4 beta + sqlx 0.5 + serenity) を、
web 側の Better Auth 化に合わせて認証方式を変えつつ移行したもの。

## 旧実装からの変更点

| 項目 | 旧 | 新 |
|---|---|---|
| 認証 | Discord のユーザートークンを `access_token` cookie で受け取り、毎回 Discord API で確認 | **Better Auth のセッション cookie を検証**し、共有 DB の `session` / `account` から Discord ユーザー ID を引く。ブラウザに Discord トークンを出さない |
| メンバー確認・権限 | ユーザートークンで `/users/@me/guilds` など 4 回呼び出し | **Bot トークン**で `GET /guilds/{id}` と `GET /guilds/{id}/members/{user}` を呼び、ロールからギルド権限を計算。結果は短時間キャッシュ (moka) |
| restricted モード | クライアント側で表示制御のみ | **サーバー側で強制** (予定の作成・更新・削除を 403) |
| イベント更新/削除 | `event_id` だけで更新 (他ギルドの予定を触れた) | `guild_id` と `event_id` の両方で絞る |
| 予定の取得 | `start_at` + `date_type` で固定幅 | `start` / `end` の範囲指定 (FullCalendar の `fetchInfo` と同じ) で、期間に**重なる**予定を返す |
| 通知設定 | `{"key":0,"num":30,"type":"分前"}` の JSON 文字列配列 (`TEXT[]`) | API も DB (`JSONB`) も `{ "num": 30, "unit": "minutes" }` (#15 で移行) |
| Snowflake | serenity の `GuildId` (数値) → フロントで json-bigint が必要 | すべて文字列 |
| OpenAPI | なし | utoipa で `/openapi.json`、`/docs/` に Swagger UI |

DB スキーマ (`migrations/`) は旧実装のファイルを**そのまま**引き継いでいる
(適用済みのファイルは `_sqlx_migrations` のチェックサムと照合されるので変更しないこと。変更は新しいファイルで行う)。

旧 Bot / 旧 Web と同じ DB を共有していた間は凍結していたカラム型を、本番切替 (#12) の後に整理した (#15):

- `events.notifications` は `TEXT[]` (旧形式の JSON 文字列) から **`JSONB`** になり、API と同じ
  `[{ "num": 30, "unit": "minutes" }]` を保存する。変換前の生データは `events_notifications_legacy` に退避してある
- 日時 (`start_at` / `end_at` / `created_at`) は **タイムゾーンなしの JST (`TIMESTAMP`) のまま**。
  予定は「JST の壁時計時刻」であって絶対時刻ではなく (終日予定の 0:00 判定も JST の日付で決まる)、
  TIMESTAMPTZ にしても web / api / bot のどこかで JST に固定変換することになるため

## エンドポイント

すべて Better Auth のセッション cookie が必要 (`/`, `/healthz`, `/docs`, `/openapi.json` を除く)。
curl などからは cookie の値をそのまま `Authorization: Bearer <value>` で渡せる。

| メソッド | パス | 内容 |
|---|---|---|
| GET | `/` | バージョン文字列 |
| GET | `/healthz` | DB 疎通込みのヘルスチェック |
| GET | `/guilds/{guild_id}/members?ids=...` | メンバーのみ。カンマ区切りのユーザー ID (最大 20 件、このギルドの予定の操作者と、日程調整の作成者・回答者・回答してほしい人など) を表示名・アバターに解決。60 秒キャッシュ、同時問い合わせは最大 4 件。退出済みは ID のみ返す |
| POST | `/guilds/{guild_id}/member-search` | 日程調整で回答してほしい人を選ぶためのメンバー検索 (#545)。予定の編集権限が必要。本文は `{q}` (人の名前をログに残さないよう URL に入れない)。`q` は 1〜32 文字で、ユーザー名・ニックネームの前方一致か、17 桁以上ならユーザー ID の完全一致。最大 10 件の `{user_id,display_name,username,avatar_url}` を返し、Bot は除く (除いた分だけ 10 件より減る) |
| GET | `/guilds/joined?guild_ids=a,b,c` | 指定 ID のうち Bot が参加しているギルド |
| GET | `/guilds/{guild_id}` | ギルド情報 (メンバーのみ) |
| GET | `/guilds/{guild_id}/@me/permissions` | 自分のギルド権限 (`can_manage_server` と、編集ロール・restricted を含む `can_edit_events` など) |
| GET | `/guilds/{guild_id}/roles` | 編集許可に選べるロール (ID・名前・色・位置)。所属メンバーのみ。@everyone・managed は除外、位置の降順。ギルドの既存キャッシュを共有 (#170) |
| GET | `/guilds/{guild_id}/channels` | 通知先に選べるチャンネル (テキスト / アナウンス) と Bot がそこに投稿できるか (`can_post` と足りない権限)。返すのは呼び出した本人に「チャンネルを見る」があるチャンネルだけ。Discord の応答を 1 分キャッシュ (#181) |
| GET | `/guilds/{guild_id}/config` | ギルド設定 (`restricted` / `editor_role_ids` / `notify_at_start` / `all_day_notification_time` / `default_notifications` / `notification_channel_id` / `notification_channel_configured` / `poll_channel_id` / `poll_channel_configured`)。通知先は `/init` と同じ `event_settings` の先頭の行で、ID は管理権限を持つ呼び出し元にだけ返す (それ以外は設定済みかどうかだけ)。`poll_channel_id` は日程調整の投稿先で、null なら通知先と同じ。ID の扱いは通知先と同じ (#478)。`all_day_notification_time` は終日予定の通知時刻 (JST の `HH:mm`、既定 `00:00`、#548) |
| PUT | `/guilds/{guild_id}/config` | ギルド設定の更新 (管理権限が必要)。`restricted` 以外は省略すると変更しない。`editor_role_ids` は最大25件、空配列で全解除。指定されたロールは同一ギルドの選択可能なロールか確認する。通知先を変えるときは Bot が投稿できるチャンネルか確認し、できなければ 400 (#181)。`poll_channel_id` も同じ確認をし、明示的な `null` で通知先と同じに戻す (#478)。`all_day_notification_time` は `00:00`〜`23:59` の `HH:mm` だけを受け付ける (#548) |
| GET / PUT | `/guilds/{guild_id}/digest` | まとめ投稿の設定。GET はメンバー、PUT はサーバー管理権限が必要。`daily_enabled` / `daily_time` / `weekly_enabled` / `weekly_day` / `weekly_time` / `skip_empty` を全て指定。時刻は JST の `HH:mm`、曜日は月曜=0〜日曜=6。有効化には通知先設定が必要。Bot の投稿済み日付は変更しない |
| GET | `/events/{guild_id}?start=&end=` | 期間に重なる予定 |
| GET | `/events/{guild_id}/search?q=&scope=` | 全期間の予定のキーワード検索 (#488)。タイトル・説明・場所の部分一致 (`%` / `_` はそのままの文字)。`scope` は `future` (既定) / `past` / `all`。最大 100 件で、超えたら `truncated: true`。繰り返し予定は過去 366 日〜未来 730 日の回が対象 |
| POST | `/events/{guild_id}` | 予定の作成 (201) |
| POST | `/events/{guild_id}/recurrence/preview` | 保存せず直近3回を確認 |
| GET | `/events/{guild_id}/{event_id}` | 予定 1 件の今の内容 (#542)。形は一覧と同じで、閲覧もメンバー全員。web が、古いリンクから開かれた予定の今の日時を調べるのに使う。他サーバーの予定・ゴミ箱の予定・存在しない ID はどれも 404 |
| PUT | `/events/{guild_id}/{event_id}` | 予定の更新 |
| DELETE | `/events/{guild_id}/{event_id}` | 予定の削除 (204)。ゴミ箱 (#159) に入れるだけ (`events.deleted_at` / `deleted_by`) で、30 日間は元に戻せる。予定を読むすべての経路が `deleted_at IS NULL` で絞る。繰り返し予定の「この回以降」(`scope=future`) だけは行ごと消す |
| POST | `/events/{guild_id}/{event_id}/restore` | ゴミ箱の予定を元に戻す。権限は削除と同じ。Discord イベントとの連携は解除されたまま、繰り返し予定の 1 回は単発として戻る |
| GET | `/events/{guild_id}/trash` | ゴミ箱の一覧 (削除した日時の新しい順に 50 件ずつ。続きは `next_cursor` を `?cursor=` に渡す)。管理権限 (`can_manage_server`) が必要 |
| DELETE | `/events/{guild_id}/{event_id}/purge` | ゴミ箱の予定を完全に削除 (204)。管理権限が必要。30 日を過ぎた分は bot の定期タスクが消す |
| GET | `/events/{guild_id}/{event_id}/history` | 予定の変更履歴 (#165。`event_history`、新しい順に 50 件)。閲覧はメンバー全員。作成・更新・削除・復元 (web / 管理コンソール / MCP / ICS 取り込み、Bot の `/create`) が書き込みと同じトランザクションで 1 行ずつ残す |
| GET / POST / DELETE | `/events/{guild_id}/{event_id}/share` | 予定の共有リンクの取得 (未発行なら null)・発行・無効化。すべて予定の編集権限が必要。再コピーは同じ URL を返す |
| GET | `/share/{token}` | 認証不要の予定閲覧。タイトル・説明・日時・サーバー ID / 名前 / アイコンのみ。失効・削除・Bot 退出で 404 |
| GET | `/events/{guild_id}/{event_id}/ics` | 予定 1 件分の iCalendar (#348。`text/calendar`、`Content-Disposition: attachment`、`no-store`)。閲覧と同じくメンバー全員が取得でき、編集権限は見ない。`UID` は iCal フィードと同じ。Discord のチャンネルは本人が閲覧できるものだけ場所に出す。通知・作成者は含めない。説明の末尾にカレンダー画面のその予定へのリンクを足す。繰り返し予定もその回だけ (`RRULE` なし) |
| GET | `/share/{token}/ics` | 認証不要の、共有リンクの予定 1 件分の iCalendar (#348)。載せるのは `/share/{token}` と同じ項目だけで、予定 ID・サーバー ID は出さない (`UID` は共有リンクから決まる値)。説明の末尾のリンクは共有ページ。失効・削除・Bot 退出で 404 |
| GET | `/announcements` | 認証不要。表示期間中の利用者向けのお知らせ (#502。障害 → メンテナンス → お知らせの順に最大 3 件)。本文・英語の本文・リンク・期間・閉じられるか・`revision` のみで作成者は返さない。`Cache-Control: public, max-age=60` |
| GET | `/admin/me` | 管理者の確認 (`ADMIN_DISCORD_USER_IDS` 以外は 403)。`/admin/*` は管理コンソール用で、ギルドのメンバーシップを見ない代わりにホワイトリストで制限する (#33) |
| GET | `/admin/guilds?q=&page=` | 全ギルドの一覧・検索 (guild_id 完全一致 / 名前部分一致、50 件ずつ)。Bot 退出後にデータだけ残っているギルドも含む (`registered` = false)。`restricted` / 通知チャンネル / 予定数付き |
| GET | `/admin/guilds/{guild_id}` | ギルド詳細 (+ Bot の参加状況を Discord API で確認) |
| GET | `/admin/guilds/{guild_id}/events?start=&end=` | 任意のギルドの予定 (条件は `/events/{guild_id}` と同じ) |
| POST / PUT / DELETE | `/admin/guilds/{guild_id}/events[/{event_id}]` | 予定の作成・更新・削除。`admin_audit_logs` に変更前後を記録 (変更前は `FOR UPDATE` で読む)。どのテーブルにも無いギルドへの作成は 404 |
| PUT | `/admin/guilds/{guild_id}/config` | `restricted` の切替 (監査ログに記録)。未知のギルドは 404 |
| POST | `/admin/sql` | 読み取り専用 SQL の実行 (`{ "sql": "..." }`)。権限を絞ったロール `discalendar_sql_console` (保護テーブルの権限なし・非 superuser) でログインした専用の接続 + `BEGIN READ ONLY` + 10 秒の締切 + 先頭 500 行 / 4 MiB / 1 セル 4,000 文字 (`truncated` で通知)。SELECT / WITH / VALUES / TABLE / EXPLAIN / SHOW の 1 文のみ。`account` / `session` / `verification` / `pg_statistic` (`pg_stats`) を読む文は `EXPLAIN` の計画を見て実行前に 400。Postgres のエラーも 400 でメッセージをそのまま返す。ロールが使えなければ 503。成功・失敗とも `admin_audit_logs` (`sql.select`) に残す (SQL は文字列リテラルとコメントを伏せて保存) |
| GET | `/admin/sql/history` | SQL コンソールの実行履歴 (全管理者分、新しい順 20 件。監査ログから組み立てる) |
| POST | `/admin/ops/delete-guild-events` | 指定ギルド (`{ "guild_id": "..." }`) の予定をすべて削除。削除した予定は監査ログ (`ops.delete_guild_events`) の `before.events` に先頭 200 件まで残す (`detail.deleted` に件数)。未知のギルドは 404 |
| POST | `/admin/ops/purge-expired-sessions` | Better Auth の期限切れ `session` を削除 (`ops.purge_expired_sessions`)。普段は api の定期タスクが 1 時間おきに消すので、すぐ消したいとき用 |
| GET | `/admin/stats` | 概要の件数 (ギルド / 退出済み / 予定 / ユーザー / セッション / 今日 (JST) 発火する通知の数) と、直近に登録されたギルド・退出済みでデータが残っているギルド。`guilds` に日時が無いので「直近」は id 順と残っている予定の作成日時から推測 |
| GET | `/admin/status` | DB の疎通と PostgreSQL のバージョン・接続プール、`_sqlx_migrations` と実行ファイル内のマイグレーションの突き合わせ (未適用 / 失敗 / チェックサム不一致 / 未知の版)、ビルド情報 (`GIT_SHA` / `IMAGE_TAG` を `option_env!` で埋め込み) と起動時刻・稼働時間 |
| GET | `/admin/guilds/sync-check` | Bot の参加ギルド (Discord `GET /users/@me/guilds`、60 秒キャッシュ) と `guilds` テーブルの差分 (DB にだけある / Discord にだけある / 名前が違う。一覧は種類ごとに 200 件まで、件数は全数)。`/admin/guilds/{guild_id}` より先に登録すること |
| GET | `/admin/users?q=&page=` | Better Auth の `user` の一覧・検索 (user.id / Discord ユーザー ID の完全一致、名前・メールの部分一致、50 件ずつ)。連携済み Discord ID とセッション数付き。**トークン類は返さない** |
| GET | `/admin/users/{user_id}/sessions` | セッション一覧 (新しい順 100 件。作成・更新・期限と IP / User-Agent のみで、`session.token` は含めない)。存在しないユーザーは 404 |
| DELETE | `/admin/users/{user_id}/sessions` | 強制ログアウト (そのユーザーのセッションを全削除、`user.revoke_sessions` を監査ログに記録)。存在しないユーザーは 404 |
| GET | `/admin/audit-logs?action=&actor=&page=` | 監査ログの閲覧 (新しい順 50 件ずつ、`action` / 実行者の Discord ユーザー ID で絞り込み)。絞り込み用に記録済みの `action` 一覧も返す |
| GET / POST | `/admin/announcements` | 利用者向けのお知らせの一覧 (表示開始の新しい順 200 件) と作成 (201)。種類 (`info` / `maintenance` / `incident`)・本文 (200 文字)・英語の本文 (任意)・リンク (http(s) の URL か `/` から始まるパス)・表示期間 (RFC 3339、終了は任意)・閉じられるか。監査ログ `announcement.create` |
| PUT / DELETE | `/admin/announcements/{id}` | 更新 (`reshow: true` なら `revision` を増やし、閉じた人にも出し直す。`announcement.update`) と削除 (204、`announcement.delete`) |
| POST | `/admin/announcements/{id}/end` | 今すぐ表示を終える (終了日時を現在時刻に。予約中なら開始も寄せて表示されないまま終了済みにする。`announcement.end`) |

エラーは `{ "error": "<kind>", "message": "<説明>" }` (kind: `unauthorized` / `forbidden` / `not_found` /
`bad_request` / `rate_limited` / `unavailable` / `discord_error` / `database_error` / `internal_error`)。

日時は旧実装と同じく**タイムゾーンなしの JST** (`2026-08-22T10:00:00`)。

## 開発

前提: Rust (`rust-toolchain.toml` で 1.98 に固定、rustup が自動で入れる) / ローカルの PostgreSQL /
web 側のセットアップ済み (Better Auth のテーブルが同じ DB にあること)

```sh
cd api
cp .env.example .env   # DATABASE_URL / DISCORD_BOT_TOKEN / BETTER_AUTH_SECRET を設定

cargo run              # 起動時に migrations/ を適用して http://127.0.0.1:8080 で待ち受け
cargo test             # tests/ の DB テストは #[sqlx::test] が一時 DB を作って実行する (Postgres 必須)
cargo clippy --all-targets -- -D warnings
cargo fmt
```

`BETTER_AUTH_SECRET` は `web/.env.local` と同じ値にすること (違うとすべて 401 になる)。
ローカルで Discord 依存のエンドポイント (`/guilds/{id}/...`, `/events/...`) を叩くには
`DISCORD_BOT_TOKEN` に本物の Bot トークンが必要 (未設定だと Discord が 401 を返し、API は 502 `discord_error` になる)。
web にログインした状態なら、ブラウザの cookie `better-auth.session_token` の値をそのまま
`Authorization: Bearer <値>` に付ければ curl / Swagger UI から試せる。

### sqlx のコンパイル時チェック

`query!` / `query_as!` はビルド時に DB でクエリを検証する。

- ローカル: `.env` の `DATABASE_URL` (または環境変数) の DB に接続して検証
- CI / Docker: `SQLX_OFFLINE=true` で `.sqlx/` のキャッシュを使う

クエリを追加・変更したら `cargo sqlx prepare` (要 `cargo install sqlx-cli --no-default-features --features postgres,rustls`)
を実行して `.sqlx/` を更新し、コミットする。

### Docker

```sh
# リポジトリルートで
docker build -f api/Dockerfile -t discalendar-api .
docker run --rm -p 8080:8080 --env-file api/.env discalendar-api
```

`GET /admin/status` に出すビルド情報は実行ファイルに焼き込む (`src/build_info.rs` の `option_env!`) ので、
実行時の環境変数では変えられない。入れたいときはビルド時に渡す (未指定なら「不明」と表示されるだけ):

```sh
docker build -f api/Dockerfile -t discalendar-api \
  --build-arg GIT_SHA="$(git rev-parse HEAD)" --build-arg IMAGE_TAG=local .
```

## 構成

```
src/
  main.rs           エントリポイント (dotenv, tracing, Config)
  lib.rs            run(): DB 接続・マイグレーション・SQL コンソール用ロールとプールの用意・HttpServer 構築
  config.rs         環境変数
  error.rs          ApiError → JSON エラーレスポンス
  logging.rs        リクエスト完了ログ (ステータス・メソッド・ルート・所要時間を 1 行で出すミドルウェア)
  state.rs          AppState (pool / Discord client / auth 設定 / 管理者設定)
  auth.rs           AuthUser extractor (Better Auth の署名付き cookie を検証)
  auth_cleanup.rs   Better Auth の期限切れ行 (session / verification) の定期削除 (起動直後 + 1 時間おき)
  admin.rs          AdminUser extractor (AuthUser + ADMIN_DISCORD_USER_IDS のホワイトリスト)
  build_info.rs     ビルド時に埋め込むコミット SHA / イメージタグ (build.rs + Dockerfile の ARG)
  discord/          Bot トークンでの Discord API 呼び出し + 権限計算 + キャッシュ
  models/           sqlx クエリ (events / guilds / guild_config / admin_audit_logs) と通知形式の変換。
                    admin_sql.rs が SQL コンソールの実行 (読み取り専用・タイムアウト・行数上限・保護テーブルの判定)、
                    admin_stats.rs / admin_status.rs / admin_users.rs が概要・稼働状況・ユーザーとセッション
  routes/           ハンドラ (utoipa の path 定義付き)、GuildMember extractor。
                    admin_guilds.rs / admin_sql.rs / admin_ops.rs が管理コンソールのギルド・予定 / SQL / 定型操作、
                    admin_status.rs / admin_users.rs / admin_audit.rs が稼働状況・ユーザー / セッション・監査ログ
  openapi.rs        OpenAPI ドキュメント定義
build.rs            migrations/ の変更検知と GIT_SHA / IMAGE_TAG の再ビルド指示
migrations/         スキーマ (適用済みのファイルは変更禁止、変更は新ファイルで)
```

### 予定の作成者・更新者 (#156)

作成時はセッション (Bot はコマンド実行者) の Discord ID を `created_by` に保存します。
更新時は `updated_by` と JST naive の `updated_at` を記録し、作成者は変更しません。
管理コンソールからの作成・更新も管理者の ID を記録します。リクエスト本文からの操作者指定は受け付けません。
既存データは NULL のまま残します。表示名は詳細を開いたときに専用エンドポイントで取得し、
ニックネーム → グローバル表示名 → ユーザー名、アバターはサーバー別 → 全体の順に使います。
共有ページのレスポンスと iCal には操作者の情報を含めません。

### 個人のプッシュ通知 (#176)

`GET /users/@me/push-subscriptions` は予定の通知範囲 (`scope`)・自分宛てのお知らせを端末にも送るか (`personal`)・本人の端末一覧 (URL・暗号鍵を除く) を返す。
`POST` は `{endpoint,p256dh,auth,device_name}` で登録 (最大10台)。`DELETE /users/@me/push-subscriptions/{id}` で本人の端末を解除し、同パス末尾の ID を省いた `DELETE` は `{endpoint}` でログアウトする端末を解除する。
`PUT /users/@me/push-subscriptions` は `{endpoint,locale}` で本人の端末の言語を更新し、`{registered}` で本人の登録かどうかを返す。`false` は未登録と他人の登録を区別せず、他人の行も変えない (#531)。
`PUT /users/@me/push-settings` は `{scope: "all" | "created" | "off", personal: boolean}` のうち、指定した項目だけを保存する (両方の省略は 400)。すべて Better Auth のセッションが必要。
配信構成・VAPID・運用・実機確認は[プッシュ通知の構成と設定](../docs/push-notifications.md)を参照。

### 自分宛てのお知らせ (#526)

ヘッダーの 🔔 に出す、特定の 1 人に宛てたお知らせ。すべて Better Auth のセッションが必要で、対象は常にセッション本人 (宛先の ID は受け取らない)。
予定名を含むので、一覧・未読数・`up_to` はいま所属しているサーバーの分に絞る。所属を確認できないサーバーの分だけを除き、全体は失敗させない。

- `GET /users/@me/notifications?before=<id>`: 新しい順に 30 件と続きの有無 (`has_more`)。`event` は現在の開始日時で、開けない予定 (ゴミ箱・完全削除) は null。`poll` は締切のお知らせ (#545) の対象の日程調整 (確定済みかどうか) で、削除されていれば null
- `GET /users/@me/notifications/unread-count`: `{count}`
- `POST /users/@me/notifications/read`: `{ids}` (200 件まで) か `{up_to}` のどちらか一方。204

書き込みと掃除は bot と共用の `shared/user_notifications.rs`、端末へのプッシュ通知は `src/push/personal.rs`。設計は[自分宛ての通知](../docs/user-notifications.md)を参照。

### 予定の通知メンション (#93)

`EventInput.notification_mentions` は `[{"type":"everyone"},{"type":"role","id":"..."},{"type":"user","id":"..."}]` (合計10件、重複不可、IDは文字列)。`events.notification_mentions` に保存し、事前通知と開始時刻の通知の両方に使う。
省略時は作成では空、更新では現在値を保持し、空配列で解除する。`notifications` の JSON は変更しない。
開始時刻の通知はサーバー設定で独立して生成されるため、事前通知が空でも保持できる専用カラムとした。
通常・管理 API ともに、指定したユーザーの所属とロールの存在を確認する。通常 API の @everyone とメンション不可のロールは、操作者にギルドレベルの `MENTION_EVERYONE` 権限が必要。運営管理 API は `AdminUser` の認証を前提とし、代理編集する管理者本人のサーバー参加は要求しない。
通常 API の更新時はメンション先を省略しても保存済みの対象を検証する。権限が足りない場合は対象を解除して更新する。運営管理 API の代理編集では、明示的に指定された対象を検証し、省略時は現在値を維持する。
`GET /guilds/{guild_id}/roles` は `mentionable` も返す。`?for_mentions=true` では Discord 管理ロールも含め、編集許可の一覧は従来どおり除外する。
`GET /guilds/{guild_id}/mention-members?ids=...` は予定の編集権限が必要で、最大10人の表示名を解決する。通常利用者の表示名照会・予定保存による所属確認・日程調整のメンバー検索 (1回を1人分と数える) と回答してほしい人の所属確認は共通で、60秒間に120人分まで (利用者単位、超過時429)。Bot の特権インテントの追加は不要。
戻す場合は `api/rollback/20260912090000_drop_event_notification_mentions.sql` を使用する (メンション先は失われる)。

## MCP予定操作（検証環境限定）

専用OAuthトークンで許可済みサーバーと予定を読み取るルートは [MCP読み取り契約](../docs/mcp-read.md) を参照。
作成・部分更新・削除と結果照会は [MCP書き込み契約](../docs/mcp-write.md) を参照。
`MCP_ENABLED` は既定で停止、通常のWebセッション認証とは分離する。

予定の添付ファイルの設定・API・テスト・回収手順は[添付ファイルの運用](../docs/attachments.md)を参照。

繰り返し予定の条件・対象範囲・競合・移行は [繰り返し予定のAPI契約](../docs/recurring-events.md) を参照。

### 終日予定の通知時刻 (#548)

終日予定の通知は「初日の 0:00 − 事前通知」(基準) に、サーバーが選んだ時刻を足した時刻に送る。計算は bot と共用の `shared/all_day_notifications.rs` にあり、
Bot の通知・配信直前の確認 (`src/push.rs`)・管理コンソールの「今日の通知予定」(`models/notifications.rs` の `fire_times`) が同じ関数を使う。

足す時刻は、基準が来た時点 (基準より後に作った予定は作った時点) の設定で決める。設定を変えた日に同じ通知が二重に届いたり抜けたりしないようにするためで、
今の値だけでは決められないので `guild_all_day_notification_times` に変更の履歴を持つ (最新の行が今の設定、行が無ければ 0:00)。もう参照しない行は次の変更のときに消す。
戻す場合は `api/rollback/20270101120000_drop_guild_all_day_notification_times.sql` を使用する (設定は失われ、0:00 に戻る)。

### 日程調整 (#169・第1段階)

`/polls/{guild_id}` の GET / POST で最新100件の一覧・作成、`/{poll_id}` の GET / PUT / DELETE で詳細・編集・削除。
全ルートで `GuildMember` を必須にし、投票以外の書き込みは予定と同じ編集権限を要求する。
候補は1〜5件、タイトル32文字・説明1000文字以内、JST naive。終日の終了日は期間に含み、時刻は0時。
PUT は `expected_version` を必須とし、未変更の候補IDと回答を保持する。日時変更・削除した候補の回答は失われる。
`/{poll_id}/vote` の PUT は `{option_id,answer}` (`yes` / `maybe` / `no`) で本人の回答を上書きする。
`/close` の POST は `{expected_version}` で締め切る。期限超過も読み取り・投票時に closed として扱う。
`/confirm` の POST は `{option_id,expected_version,event: EventInput}`。候補日時を一致させ、繰り返しなしで送る。
既存の予定作成処理を通し、予定・確定状態・Webhookを同じトランザクションで保存する。
編集・削除・確定は既存のギルド単位writerロックで直列化し、投票とは親の行ロックで排他する。
メンバー名照会は予定の操作者に加え、同じギルドの日程調整の作成者・回答者・回答してほしい人だけを許可する。
案内は `guild_config.poll_channel_id` (無ければ予定の通知先) に投稿する (#478)。確定の案内には決まった日時と予定の詳細へのリンクを載せる (#543)。
作成・確定レスポンスの `announcement` は `sent` / `not_configured` / `failed`。投稿失敗で保存は取り消さない。

回答してほしい人 (#545) は `PollInput.invitee_ids` で指定する (最大10人、重複不可、IDは文字列)。省略すると作成では指定なし、更新では今の指定のままで、空配列で解除する。
新しく足す人だけ、サーバーに参加しているかを確かめる (参加していなければ400)。指定しても、回答できる人は限定しない。
詳細の `invitees` は `[{user_id,answered}]` で、`answered` は回答済みの候補の件数。答えていない候補が1件でも残っている人を未回答とする (判定は bot と共用の `shared/poll_invitees.rs`)。候補の変更で回答が消えた人や、候補が増えた人も未回答に戻る。

`/{poll_id}/remind` の POST は、未回答の人だけをメンションした案内を作成時と同じ投稿先に投稿する。本文は不要で、予定の編集権限が必要。
投稿できない理由は利用者が直せるものなので、エラーにせず 200 の `{status,count}` で返す (`count` は呼びかけた人数で、`sent` 以外は0。権限不足の403、日程調整が無いときの404などは従来どおり)。

| `status` | 意味 | 次に呼びかけられるとき |
|---|---|---|
| `sent` | 投稿した | 60分後 |
| `not_configured` | 投稿先のチャンネルが未設定 | 設定後すぐ |
| `closed` | 締切済み・確定済み | なし |
| `no_unanswered` | 未回答の人がいない | 未回答の人が出たとき |
| `too_soon` | 前の呼びかけから60分たっていない | 詳細の `next_reminder_at` (UTC。今すぐ呼びかけられるなら null) |
| `forbidden` / `channel_not_found` | Bot が投稿先に書き込めない / 投稿先が見つからない | 直したらすぐ |
| `failed` | 投稿されていないことが確かな失敗 (429 など) | すぐ |
| `unknown` | 投稿できたか分からない (タイムアウト・5xx) | 60分後 (二重に呼びかけないため) |

60分の間隔は日程調整ごとに数え、誰が押しても共通。同時に押されても1回だけ送るよう、`schedule_poll_reminders` に時刻を記録してから投稿し、投稿されていないことが確かなら記録を取り消す。
戻す場合は `rollback/20270102164641_drop_poll_invitees.sql` → `rollback/20270102162925_drop_poll_deadline_notices.sql` →
`rollback/20260929092000_drop_poll_vote_user_index.sql` →
`rollback/20260929091000_drop_poll_confirmed_event_index.sql` →
`rollback/20260929090000_drop_schedule_polls.sql` の順で実行し、5件のマイグレーション履歴を除去する。候補・回答・回答してほしい人の指定は失われ、確定済みの予定は残る。
