# DisCalendar Bot

DisCalendar の Discord Bot (Rust / poise 0.6 / serenity 0.12 / sqlx 0.9 / PostgreSQL)。
旧実装 (`tmp/DisCalendarV2/bot`: poise 0.3 + serenity 0.10 + sqlx 0.5 + sentry) をルートの Cargo workspace に移し、
依存を更新しながら段階的に移行している。

## 移行状況

| 機能 | 状態 |
|---|---|
| 起動・DB 接続・ギルド登録イベント (`guilds` テーブルの更新) | 移行済み (#2) |
| スラッシュコマンド (help / create / list / init / invite / register) | 移行済み (#3)。`/search` は #206 で追加。旧版のプレフィックスコマンド `cal ...` は廃止 (下記) |
| 定期タスク (予定の通知 / presence / 日付アイコン更新) | 移行済み (#4) |
| エラー監視 (Sentry) | #17 で検討 |

## コマンド

| コマンド | 内容 | 権限 |
|---|---|---|
| `/help` | 使い方と招待 URL を埋め込みで表示 (本人にだけ見える) | – |
| `/create` | 予定の作成。名称 / 開始・終了の年月日時分 (必須)、説明 / 終日 / 色 / 事前通知 4 つまで (任意)。`events` に api と同じ形式で保存するので web のカレンダーにそのまま出る | restricted モードのサーバーでは管理権限 (下記) または編集ロールが必要 |
| `/quick` | 名称・日付・時刻と任意の所要時間（分）を入力し、本人の確認後に予定を保存 | `/create` と同じ |
| メッセージの「予定にする」 | 右クリック（スマホは長押し）→「アプリ」から、本文の日時候補をモーダルで修正して予定を作成。結果は本人だけに表示 | `/create` と同じ |
| `/list [範囲]` | 予定の一覧 (`過去` / `未来` (既定) / `全て` / `今日` / `今週` / `次の予定`)。4 件ずつ「前へ」「次へ」でページ送り、「完了」で消える。web で作った予定も出る | – |
| `/search キーワード [範囲]` | タイトル・説明の部分一致で予定を検索 (範囲は `未来` (既定) / `過去` / `全て`)。5 件ずつページ送りし、選んだ予定の詳細とカレンダーへのリンクを本人にだけ表示 | – |
| `/init [チャンネル]` | 予定の通知先チャンネルを設定 (省略時は実行したチャンネル)。Bot にそのチャンネルでの「チャンネルを見る」「メッセージを送信」「埋め込みリンク」の権限がなければ保存せず理由を返す。`event_settings` に保存し、通知タスク (`tasks/notify.rs`) が読む。web のサーバー設定 (#181) も同じ行を書くので、どちらからでも設定・変更できる | 管理権限が必要 |
| `/invite` | Bot の招待 URL を表示 | – |
| `/settings` | 保存済みの通知先・開始時刻の通知有無・既定の事前通知・日程調整の投稿先と、Bot の現在の投稿権限を診断。本人だけに表示 | 管理権限が必要 |
| `@DisCalendar register` | スラッシュコマンドを Discord に登録・削除するボタンを出す (このサーバーだけ / グローバル)。help には出ない | Bot のオーナー |

「管理権限」は api / web と同じく「管理者」「サーバー管理」「メッセージの管理」「ロールの管理」のいずれか
(ギルドレベルの基本パーミッション。オーナーは常に可)。

`/settings` は設定・権限を変更せず、テスト通知も投稿しません。通知先未設定、削除の可能性（Discord の Unknown Channel）、
参照不能、情報取得失敗を区別し、再設定や権限変更を案内します。Discord から現在のチャンネル・ロール・Bot メンバーを取得し、
`/init` と同じ「チャンネルを見る」「メッセージを送信」「埋め込みリンク」を実効権限で確認します。
スレッドは親の権限上書きと「スレッドでメッセージを送信」で判定します。
権限が揃っていても配信全体の正常性は保証しません。予定ごとの通知、Bot の稼働、スレッドの参加・アーカイブ状態などは別途確認が必要です。
既定の事前通知は Web の新規予定の初期値で、既存の予定や `/create`・`/quick` には自動適用されません。
DB にサーバー設定の行がなければ、サービスの既定値（開始時刻の通知は有効、事前通知は 1 日前・1 時間前）を表示します。

予定の保存形式 (タイムゾーンなしの JST、通知は `[{ "num": 30, "unit": "minutes" }]` の JSONB、
終日予定は開始日 0:00 〜 終了日 0:00) は api (`api/README.md`) と同じで、`models/notifications.rs` が api 側と同じ読み書きを持つ。

`/list range:今日` は JST の当日、`/list range:今週` は月曜から日曜に重なる予定を表示します。
日付をまたぐ予定と終日予定（終了日を含む）も対象です。時刻付き予定は期間開始ちょうどに終了したものを除きます。
`/list range:次の予定` は現在以降で最も開始が近い予定を、同時刻の分も全て表示します。
対象がなければ日本語で案内し、多数あるときは従来のページ送りを使います。

`/search keyword:定例` は実行したサーバーの予定だけを、タイトルと説明の部分一致 (ILIKE。`%` `_` は文字として扱う) で検索します。
範囲の判定は `/list` の `未来` (既定) / `過去` / `全て` と同じで、過去は新しい順、それ以外は開始日時順です。
同名の予定を区別できるよう、候補のメニューに JST の日時を添えます (メニューでは Discord のタイムスタンプが使えないため)。
最大 100 件で、超えた場合は絞り込みを案内します。予定を選ぶと `guild_id` と ID で読み直し、名称・説明・開始終了・場所・通知と、
web のカレンダーでその予定を開くリンク (`/dashboard/<サーバー>?date=...&event=...`) を表示します。選択前に削除された予定は案内して候補から外します。
共有リンクは通知と同じく発行済みの場合だけ「詳細を見る」として案内し、Bot からは発行しません。結果は本人にだけ表示し、10 分操作がなければメニューを外します。

`/quick name:定例 date:明日 time:21:00` で簡単に予定を作成できます。
日付は JST の「今日」「明日」「YYYY-MM-DD」（1970〜2099 年）、時刻は「HH:mm」（00:00〜23:59）です。
任意の `duration` は 1〜10080 分（7 日）で、省略時は 60 分。日付をまたぐ終了日時も確認画面に表示します。
実行した本人が 2 分以内に「作成する」を押すと保存し、キャンセル・時間切れでは保存しません。
名称は 32 文字まで、色は青、事前通知なし（開始時の通知はサーバー設定に従う）で、既存の `/create` と同じです。
保存時に restricted モード・管理権限・編集ロールを確認します。保存した予定は Web にも表示されます。
従来の `/create` では説明・終日・色・事前通知も指定できます。

「予定にする」は `今日`・`明日`・曜日（当日を含む次の該当日）・`YYYY-MM-DD`、`21時`・`21時30分`・`21時半`・`21:00`、
`2時間`・`30分`・`1時間30分` を候補として読み取ります。相対日付は投稿日時ではなくコマンド実行時の JST が基準です。
タイトルは本文の最初の空でない行を 32 文字まで使用し、複数候補や読み取れない項目は空欄にします。
所要時間も必須入力で、モーダルは 5 分、続く `/quick` 共通の確認画面は 2 分で時間切れになります。
説明は元メッセージへのリンクのみです。保存・認可・Webhook の outbox 記録は `/create`・`/quick` と共通です。
コマンド追加後は `@DisCalendar register` で再登録してください。
メッセージコマンドの対象本文は [MESSAGE_CONTENT インテントの例外](https://docs.discord.com/developers/events/gateway#message-content-intent) なので、特権インテントの追加は不要です。

通知先が未設定のサーバーで `/create`・`/quick`・「予定にする」から予定を作ると、作成結果を返した後に、本人だけに見える案内を出します (#540、`commands/create/channel_notice.rs`)。
管理権限があればチャンネルの選択メニューを付け、操作した時点の権限と Bot の投稿権限を確認してから保存します。Bot の権限が足りなければ保存せず、選び直せます。
メニューは選び直しを含めて 5 分で外します。その間にほかの人が通知先を設定していたら、上書きせずにその設定を伝えます (`event_settings::set_if_unset`)。
案内は同じサーバーで 1 人につき 24 時間に 1 回までです。記録は Bot のメモリに持つので、再起動するともう一度出ます。案内やメニューの処理に失敗しても、予定の作成は成功のままです。

## 旧実装からの変更点

| 項目 | 旧 | 新 |
|---|---|---|
| フレームワーク | poise 0.3 / serenity 0.10 (`poise::Event`) | poise 0.6 / serenity 0.12 (`serenity::FullEvent`) |
| ログ | `log` + pretty_env_logger + sentry-log | `tracing` + tracing-subscriber (api と同じ。`RUST_LOG` で制御) |
| 環境変数 | `BOT_TOKEN` / `SENTRY_URL` (必須) / `INVITATION_URL` | `DISCORD_BOT_TOKEN` (api と同名) / `BOT_LOG_CHANNEL_ID` (任意) / `DISCORD_BOT_INVITE_URL` (任意、web と同名。未設定ならアプリケーション ID から組み立てる) |
| プレフィックスコマンド `cal help` など | あり (`prefix: "cal"`) | 廃止。メッセージ本文の取得には MESSAGE_CONTENT 特権インテントが必要で、旧版も実際には届いていなかった。`register` だけは Bot へのメンション (本文が届く) で呼ぶ |
| コマンドの登録 | `cal register [global]` | `@DisCalendar register` → poise のボタン UI (サーバー登録 / サーバー削除 / グローバル登録 / グローバル削除) |
| `/create` の引数の並び | 説明 (任意) が必須の引数より前 | Discord の制約どおり必須 (名称・開始・終了) を先に、任意 (説明・終日・色・通知) を後ろに |
| `/create` の色 | 旧 Bot 独自の 10 色 (白・茶など) | web のカラーピッカーの swatch から 10 色 (赤 / 青 (既定) / 緑 / 黄 / 紫 / 水色 / 橙 / ピンク / 灰 / 黒)。web 側でも同じ色として選べる |
| `/create` の終日予定 | 入力した時刻をそのまま保存 | 時・分を無視して開始日 0:00 〜 終了日 0:00 に正規化 (web と同じ表現) |
| `/create` の検証 | 年月日の範囲チェックのみ | 名称 32 文字 / 説明 1000 文字 (api と同じ上限)、存在しない日付、終了 < 開始、同じ通知の重複を弾く。restricted 判定は api と同じ 4 権限または指定された編集ロール |
| `/list` の「現在」 | UTC の naive 時刻 (JST の予定と 9 時間ずれていた) | JST (api の `now_jst` と同じ) |
| `/list` のページ送り | ボタンは操作がなくても残る | 10 分操作がなければボタンを外す。端のページでは「前へ」「次へ」を無効化 |
| エラー表示 | `Debug` 出力をログに出すだけ (ユーザーには無反応) | 入力・権限の問題は本人にだけ日本語で返す (`BotError::User`)。それ以外はログに出して「予期せぬエラー」とだけ返す |
| `/init` の保存前チェック | なし (Bot が投稿できないチャンネルも保存できた) | Bot 自身のチャンネル内権限 (ロール + 権限上書き、スレッドは親チャンネル) を確認し、足りなければ保存せず足りない権限を返す |
| 初回応答 | 処理が終わってから返信 (3 秒を超えると interaction が失敗扱いになり、`/create` は保存だけ残る) | `/create` (入力検証の後) / `/list` / `/init` は DB や Discord API を呼ぶ前に `defer` で「処理中」を返す。defer 後の返信は公開メッセージになるので、本人にだけ見せたい権限エラーは defer 前 (check 関数・入力検証) で返す |
| 参加時 (`GuildCreate`) | 未登録のときだけ INSERT | 起動時に届く参加済みギルドの分も含めて常に upsert (停止中の名前・アイコン変更を取り戻す) |
| 更新時 (`GuildUpdate`) | キャッシュに旧データがあり、名前かアイコンが変わったときだけ UPDATE | 常に upsert |
| 退出時 (`GuildDelete`) | 常に DELETE | Discord 側の障害 (`unavailable`) のときは消さない |
| 停止中の退出 | 行が残ったまま | `Ready` のたびに `GET /users/@me/guilds` で参加一覧を取り直し、DB にだけ残っている行を消す |
| `locale` | 常に `ja` で上書き | 新規行だけ既定値 `ja`。既存行の値は上書きしない |
| 参加時の案内 (#376) | なし | 新しく参加したときだけ、システムチャンネル (投稿できなければ投稿できる最初のテキストチャンネル) に最初の使い方を送る。言語は保存済みのサーバー言語、無ければ Discord のサーバー言語。同じサーバーには 30 日に 1 回まで (`guild_welcome_messages`、退出では消さない) |
| 参加・退出のログ通知 | コードに埋め込んだチャンネル ID に送信 | `BOT_LOG_CHANNEL_ID` のチャンネルに送信 (未設定なら送らない)。送信失敗は warn ログのみ |
| Gateway インテント | `non_privileged` | `GUILDS` / `GUILD_MESSAGES` / `DIRECT_MESSAGES` だけ (#501)。ギルドイベントとチャンネル・ロールのキャッシュに `GUILDS`、メンションでの `register` に `GUILD_MESSAGES` (DM では `DIRECT_MESSAGES`) を使う。スラッシュコマンド・「予定にする」・ボタンは Interaction で届くのでインテントは要らない。音声状態 (`GUILD_VOICE_STATES`) を受けると serenity のキャッシュにボイスチャンネルに入ったメンバーが溜まり続けるため外した |
| 終了処理 | なし | SIGINT / SIGTERM でシャードを閉じてから終了 (docker stop 向け) |
| 定期タスクの起動 | `CacheReady` (+ `AtomicBool` で二重起動を防止) | 最初の `Ready` (`Data::mark_tasks_started` で二重起動を防止)。全シャードが揃うまで待つ `ShardsReady` だと、いずれか1シャードでも接続障害があると起動できず取りこぼしにつながるため使わない |
| presence の案内文言 | `cal help` / `/help` / サーバー数 / URL を順送り | 廃止済みの `cal help` は出さず、`/help` / サーバー数 / URL の3つを順送り |
| presence の切り替え API | `ctx.set_presence(...).await` (非同期) | serenity 0.12 で同期 API に変更 (`ctx.set_presence(...)`) |
| presence の起動対象 | 単一の Gateway 接続前提 | `Context::set_presence` はそのシャードの接続にしか反映されないため、シャードごとの `Ready` から起動。re-identify を伴う再接続で同じシャードに `Ready` が再送されたときは古いループ (無効な接続を握ったまま) を中断して新しい `Context` のものに置き換える (`Data::replace_presence_task`) |
| アイコン更新の対象サーバー | サポートサーバー ID をコードにハードコード | `BOT_SUPPORT_GUILD_ID` (任意。未設定ならサーバーアイコンの更新をスキップ) |
| アイコン画像の読み込み | 手動で base64 エンコード (`base64` crate) | `serenity::CreateAttachment::path` (base64 化は `EditProfile` / `EditGuild` が内部で行う) |
| アイコン更新のタイミング | tick が JST 0:00 台に来たときだけ更新 (0:01 以降の起動や日付を跨ぐ停止では翌日まで古いまま) | 「最後に更新した日付」を保持し、起動直後や日付が変わった最初の tick で当日分が未反映なら即座に更新 |
| 通知タスクの判定窓 | 固定1分窓 (`[now - 1分, now)`)。1回の実行が60秒を超えると未判定区間が生じ得る | 前回チェック時刻を引き継ぐ可変長の窓 (`[last_checked, now)`) で、実行が遅延しても取りこぼさない |
| 通知の重複排除 | なし | 同じ「num unit 前」が複数保存されていても送信前に一本化 |
| 通知失敗時の安全網 | なし | チャンネル削除・権限剥奪など既知の恒久エラーは即座に処理済み扱い。未知の恒久エラーで送信が失敗し続けても `MAX_SEND_ATTEMPTS` 回で諦め、`last_checked` の凍結による全ギルドの長期停滞を防ぐ |
| DB 障害復旧時の一括送信対策 | なし | 判定窓 `[last_checked, now)` の幅が `MAX_STALE_WINDOW` (1時間、通常の処理時間としてまず考えられない大きさ) を超えたら、DB 障害などによる異常な拡大とみなして `last_checked` を早送りし、それより古い発火時刻は諦める (1回の処理が長引いただけの正当な遅延や、再試行中の通知とは区別する) |
| Bot 停止中に発火した通知 | 取りこぼす (last_checked が起動時刻で初期化される) | 起動直後の last_checked を `STARTUP_LOOKBACK` (5分) だけ遡らせ、通常の再起動・デプロイ中に発火時刻を迎えた通知も拾う。送信済み記録はプロセス内メモリだけなので、この幅の中で停止前に送信済みだった通知は再送され得る (完全に防ぐには永続化が必要で今回のスコープでは見送り、影響を抑えるためこの幅を短くしている)。`STARTUP_LOOKBACK` を超える長期停止分は諦める |
| 祝日判定 | `jpholiday = "0.1"` | `jpholiday = "0.2"` (API 変更: `Date::new(year, month, day)` を使うフリー関数に) |

DB スキーマは api (`api/migrations/`) が正で、Bot はマイグレーションを実行しない。
`guilds` テーブルは web のサーバー選択 (`GET /guilds/joined`) が「Bot 参加済み」の判定に使う。

## 開発

前提: Rust (`rust-toolchain.toml` で固定、rustup が自動で入れる) / ローカルの PostgreSQL /
api を一度起動してマイグレーションが適用済みであること

```sh
cd bot
cp .env.example .env   # DATABASE_URL / DISCORD_BOT_TOKEN は api と同じ値

cargo run              # Discord に接続し、参加中のサーバーを guilds テーブルに反映する
cargo test             # tests/ は #[sqlx::test] が一時 DB を作って api/migrations を適用する (Postgres 必須)
cargo clippy --all-targets -- -D warnings
cargo fmt
```

### サイト URL

| 環境変数 | 既定値 | 用途 |
| --- | --- | --- |
| `SITE_BASE_URL` | `https://discalendar.app` | 通知のタイトルと「カレンダーで開く」(予定の詳細)・「詳細を見る」(共有リンク)、`/create` などの作成結果、`/help` のリンク先。staging では staging のドメインを指定 |

Docker Compose では api と同じ `NEXT_PUBLIC_SITE_URL` を Bot の `SITE_BASE_URL` に渡します。
通知の「詳細を見る」は共有リンクを発行済みの予定だけに表示し、Bot は共有リンクを自動発行しません。
日時は Discord のタイムスタンプで閲覧者の言語・タイムゾーンに合わせて表示します。
終日予定は JST の日付を保つため固定表記です。Discord 外のプッシュ通知などではタイムスタンプがそのまま見える場合があります。

### 動作確認

1. Bot をテスト用サーバーに招待する (Developer Portal > OAuth2 > URL Generator で `bot` + `applications.commands` スコープ。
   `/invite` が出す URL と同じ)。`guilds` に行が入り、サーバー名・アイコンを変えると更新され、Bot を退出させると消える。
   `BOT_LOG_CHANNEL_ID` を設定していれば、参加・退出がそのチャンネルに埋め込みで通知される
2. スラッシュコマンドを登録する: テスト用サーバーで Bot をメンションして `@DisCalendar register` と送り、
   「Register in guild」を押す (Bot のオーナー = Developer Portal のアプリ所有者のみ)。
   サーバー登録は即時に反映される。本番はグローバル登録を使う (反映に最大 1 時間)。
   両方に登録すると同じコマンドが 2 つ並ぶので、確認後は「Delete in guild」でサーバー側を消す
3. `/init` → `/create` → `/list` の順に試す。`/create` で作った予定は web のカレンダーに表示され、
   web で作った予定は `/list` に出る。web のサーバー設定で restricted を ON にすると、
   管理権限のないユーザーの `/create` は拒否される
   `/quick name:定例 date:明日 time:23:30` で翌日にまたがる終了日時を確認して保存し、Web に表示されることを確認する。
   キャンセル・2 分の時間切れでは保存されないこと、restricted モードで一般メンバーは拒否され編集ロールなら保存できることも試す。
   メッセージ「明日23:30から2時間集まろう」の「予定にする」を開き、候補の修正・日付またぎ・元メッセージへのリンク・作成結果のタイトルから予定の詳細が開くことを確認する。
   日時を含まない投稿から全項目を手入力し、空欄の所要時間が必須であること、入力画面のキャンセル・5 分の時間切れで保存されないことも確認する。
   `/search keyword:定例` で同名の予定が日時で区別できること、ページ送り・選択後の詳細・「カレンダーで開く」で該当の予定が開くこと、
   別の端末で予定を削除してから選ぶと案内が出ること、空白だけのキーワードが拒否されることを確認する。
   PC とスマホで入力と修正を試し、返信が本人だけに見えること、restricted の一般メンバーは拒否され、管理者・編集ロールは作成できることを確認する。
   Webhook 設定済みのサーバーでは `event.created` が届くことも確認する。
   `event_settings` に行の無いサーバーで予定を作り、作成結果の後に通知先の案内が本人だけに出ること、管理権限があればメニューで設定でき、
   Bot が投稿できないチャンネルでは足りない権限が出て選び直せること、管理権限が無ければメニューが出ないことを確認する。
   `/list` の今日・今週・次の予定を選び、終日予定・日付またぎ・同時刻の複数予定を確認する。
4. 定期タスク: `/init` の後、数分後に開始する予定を分前通知付きで `/create` すると、通知タイミングで
   `/init` したチャンネルに embed が届く (終日予定・複数通知・前日通知でも試す)。プレゼンスは起動から
   数十秒で「/help」→「N servers」→「discalendar.app」の順に切り替わる。日付入りアイコンは
   Bot 起動直後の最初の tick (当日分が未反映なら) と、JST の日付が変わった直後の tick で更新される。
   `BOT_SUPPORT_GUILD_ID` を設定して Bot を再起動すればすぐに確認できる
5. `/settings`: 管理権限のないメンバーは拒否され、管理権限があれば結果が本人だけに表示されることを確認する。
   通知先未設定、設定済み、Bot の送信・埋め込み権限を外した場合、通知先削除後を試す。
   Web で開始時刻の通知・既定の事前通知を変更した値が反映され、診断による設定変更やチャンネル投稿がないことを確認する。

```sh
psql -d discalendar_dev -c "SELECT guild_id, name, avatar_url, locale FROM guilds"
psql -d discalendar_dev -c "SELECT guild_id, channel_id FROM event_settings"
psql -d discalendar_dev -c "SELECT id, name, notifications, is_all_day, start_at, end_at FROM events ORDER BY id DESC LIMIT 5"
```

### sqlx のコンパイル時チェック

api と同じ仕組み (`api/README.md`)。クエリを追加・変更したら `bot/` で

```sh
cargo sqlx prepare -- --all-targets   # tests/ のクエリも含めて bot/.sqlx/ を更新する
```

を実行してコミットする (CI / Docker は `SQLX_OFFLINE=true` で `bot/.sqlx/` を参照する)。

### Docker

```sh
# リポジトリルートで
docker build -f bot/Dockerfile -t discalendar-bot .
docker run --rm --env-file bot/.env discalendar-bot
```

## 構成

```
src/
  main.rs           エントリポイント (dotenv, tracing, Config)
  lib.rs            run(): DB 接続・poise Framework 構築 (コマンド登録・pre_command)・Gateway 接続・シグナル処理
  config.rs         環境変数
  data.rs           Data (pool / ログチャンネル / 招待 URL / サイト URL / サポートサーバー ID) と Context 型
  datetime.rs       通知・コマンドで共有する Discord 向けの日時表示
  error.rs          BotError (User = 本人に返す入力・権限エラー) と poise の on_error (日本語の返信)
  event.rs          Gateway イベント (Ready / ShardsReady / GuildCreate / GuildUpdate / GuildDelete)
  welcome.rs        新しく参加したサーバーへの最初の案内 (#376)
  checks.rs         管理権限の判定 (api の can_manage_server と同じ)
  paginator.rs      /list のページ送り (ボタン付き埋め込み)
  commands/         スラッシュコマンド (help.txt は /help の本文)
  models/           sqlx クエリ (guilds / events / event_settings / guild_config) と通知設定の読み書き (notifications)。
                    guild_config は web が書く設定 (restricted / 開始時刻に通知するか / 既定の事前通知、#181) を読む
  tasks/            定期タスク (notify = 予定の通知 / presence = ステータス表示 / icon_updater = 日付アイコン /
                    history_cleanup = 180 日を過ぎた予定の変更履歴 (#165) の削除 /
                    trash_cleanup = ゴミ箱 (#159) に入って 30 日を過ぎた予定の完全削除 /
                    user_notification_cleanup = 90 日を過ぎた・1 人 200 件を超えた自分宛てのお知らせ (#526) の削除)
tests/              DB テスト (#[sqlx::test])
assets/             icon_updater が使う日付入りアイコン画像 (01.png 〜 31.png、土曜は _b、日曜・祝日は _r)
```

### プッシュ通知の発火 (#176)

`notify` は Discord 送信と同じ判定結果を `push_outbox` に重複しないよう記録する。Discord のチャンネル未設定や送信失敗とは独立し、購読端末がある場合に記録する。
API が通知範囲と現在の所属を確認して配信するため、Bot は Better Auth のテーブルや VAPID 秘密鍵を扱わない。構成・設定は[プッシュ通知の構成と設定](../docs/push-notifications.md)を参照。

### 通知のメンション (#93)

Web で選んだ予定単位の `events.notification_mentions` を、事前通知と開始時刻通知の本文に含める。
`allowed_mentions` は選択された対象だけを許可し、プレーンテキストへのフォールバックでも予定名・説明中のメンションは無効化する。
メンション権限の最終判定は [Discord](https://docs.discord.com/developers/resources/message#allowed-mentions-object) が行う。Bot に `MENTION_EVERYONE` がなければ @everyone は通知されず、ロールは `mentionable` のものだけが通知される。予定の通知そのものは送信する。
DB の値が壊れている場合もメンションだけを外して通知を継続する。`/create`・`/quick` の予定は既定でメンションなし。

## 今日・今週のまとめ投稿 (#172)

Web のサーバー設定で有効にすると、`tasks/digest.rs` が60秒間隔で通知先 (`event_settings` の先頭行) へ投稿します。
日次は JST の当日、週次は設定曜日から7日間に重なる予定が対象で、繰り返し予定も取得前に展開します。
空の期間を省略した場合もその日の処理済みとして記録します。起動前の過去分は遡りません。稼働中にバッチ処理が日付をまたいだ場合は、前回の検索日以降に到来した期限も次の tick で拾います。
1つの埋め込みに収まる先頭の予定 (最大25件・合計6,000文字) と、残件数・カレンダーへのリンクを表示します。

参加中のギルドのみを対象とし、再試行待ちの途中で退出したギルドも送信前に除外します。
`guild_digest_settings` の行を `FOR UPDATE SKIP LOCKED` で排他し、送信後に同じトランザクションで日次・週次それぞれの投稿済み日付を保存します。ロック競合は完了扱いにせず、対象日時を保持して再試行します。
既知の恒久エラーは通知タスクと同じ判定で処理済みにし、一時エラーは対象日時をメモリに保持し、日付をまたいでも次の tick で同じ期間を再試行します (プロセス再起動では保持しません)。1回の投稿処理は30秒で打ち切り、通常処理用の接続を1本残せる範囲で最大4ギルドを並行処理します。接続上限1では送信待ち中に通常処理も接続待ちになるため、通常運用は2以上にしてください。不正な通知先 ID も恒久エラーとして処理済みにします。
通知先は Web / Bot の変更処理と同じ advisory lock を取得してから読み直します。
送信ごとにギルド・JST 日付・種別から作る固定 nonce と Discord の `enforce_nonce` も使います。
ただし Discord の重複判定は直近数分で、Discord 送信と DB commit は不可分ではありません。
送信成功後・commit 前の障害が長引いた場合の二重投稿までは保証できません。

DB マイグレーションは API が実行します。api / bot は同じリリースで更新してください。
戻す場合は両方を停止し、バックアップ後に `api/rollback/20260928000000_drop_guild_digest_settings.sql` を実行します。

### 日程調整のDiscord投票 (#169・第2段階)

Webで作成した日程調整に、Botが日程調整の投稿先 (`guild_config.poll_channel_id`。無ければ予定の通知先、#478) へ○ / △ / ×ボタン付きの投票メッセージを追加します。
APIによる作成・確定時のリンク付き案内は残します。投票用の投稿は候補ごとに1行（最大5行、各3ボタン）です。
最初のReadyで15秒間隔の同期処理を起動し、Web・Discord双方の回答、候補編集、締切、確定を反映します。
投稿先を変更した場合、初回投稿が未成功の調整は新しい投稿先へ送り、既存の投票メッセージは元のチャンネルで更新します。
投稿先も通知先も未設定なら投稿せず、設定後の次回処理で対象になります。

`InteractionCreate` の component interaction のうち `poll:<poll_id>:<option_id>:<yes|maybe|no>` だけを処理します。
最初に投稿を更新する形のACK (`Acknowledge`) だけを返し、Guild・Member・保存済みのチャンネル/メッセージIDを照合します。
保存に成功したらチャンネルには何も出さず、その場で投稿の集計を更新します (他プロセスが同期中・失敗時は15秒ごとの同期に任せます)。
回答の締切・候補照合・上書きはAPIと共通の `shared/poll_votes.rs` を使い、親行のロック取得後の時刻で締切を確認します。
古い候補や削除済み調整、締切済み調整では回答を保存せず、本人にだけ見えるフォローアップ (ephemeral) で理由を返します。
締切・確定後の同期ではボタン行を外し、状態表示と集計だけを残します。
確定後は、確定してできた予定 (`confirmed_event_id`) の今の日時も表示します (#543)。予定が変更・削除・復元されると、履歴の記録 (`shared/event_history.rs`) が `shared/poll_votes.rs` の `refresh_confirmed` を呼んで `discord_revision` を進め、次の同期で投稿を更新します。ゴミ箱に入った予定や完全に削除された予定の日時は表示しません。

同期には `schedule_poll_posts` と `schedule_polls.discord_revision` を使います。
回答や調整の変更をDBトリガーで記録し、編集用 `version` と分けることで他の人の投票が確定操作を妨げないようにします。
複数Botプロセスの同期は調整単位の専用接続の勧告ロックで排他します。送信中の投票は次回に反映されます。
送信失敗は1分後に再試行します。投稿済みメッセージがDiscord側で削除されていた場合は再投稿しません。
新規投稿は固定nonceで短時間の重複送信を抑えますが、Discord受理後にDB保存だけ失敗して長時間経過した場合は重複の可能性があります。
調整自体を削除した場合、以前のDiscordボタンは保存せず削除済みの案内を返します。

新しいAPIマイグレーションを適用してからこのBotを起動してください。
第2段階だけ戻す場合はBotを旧版へ戻し、`api/rollback/20260929100000_drop_schedule_poll_discord.sql` を使います。
投票メッセージの追跡情報は失われますが、候補・回答・確定済み予定は残ります。

## 案内・投稿の言語 (#316)

- コマンドの案内・選択肢・モーダル・返信・入力／権限エラーは Discord の利用者言語に合わせます。
  `en-US` / `en-GB` を英語にし、その他は日本語です。利用者言語のないメンションコマンドは日本語に戻します。
- 事前／開始通知・日次／週次まとめ・日程調整の投稿と API の作成／確定案内は `guilds.locale` を使います。
  Web のサーバー設定で管理権限を持つ人が変更できます。変更すると既存の投票投稿も通常の同期処理で更新します。
- 予定名・説明・場所・ユーザー名は翻訳しません。時刻付きの日時は引き続き Discord のタイムスタンプを使い、終日の日付は JST のまま言語別に表記します。
- `/quick` の日付は `today` / `tomorrow` でも指定できます。「予定にする」は英語の曜日・日付と `hours` / `minutes` の候補も読み取れます。保存前の確認は従来どおり必須です。
- 翻訳・設定 API の認可・通知時刻・重複排除・プッシュ通知の本人境界は自動テストで確認します。
  実 Discord では日英の利用者、日英のサーバー、未対応言語でヘルプ・入力・権限エラー・通知・まとめ・投票を確認してください。この実装時点では実機確認は未実施です。

デプロイ時は追加マイグレーションを適用し、オーナーの `@DisCalendar register` でコマンドを再登録してください。
日英のコマンドメタデータ（メッセージコマンド「予定にする」/「Create event」を含む）を反映します。
サーバーの投稿言語は `guild_config` に保存し、Bot を退出・再招待しても復元します。
戻す場合は api / bot を停止・バックアップして `api/rollback/20261005000000_persist_guild_locale.sql`、
`api/rollback/20261004000000_notification_locales.sql` の順に実行し、旧版のコマンドを再登録します。
