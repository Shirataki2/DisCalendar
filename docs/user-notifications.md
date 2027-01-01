# 自分宛ての通知 (通知センター) の設計

[README に戻る](../README.md)

**状態: 実装済み (#526)。** [参加受付](event-rsvp.md) (#235) が書き込む `rsvp_*` の種類だけが未実装。
パスは特記がなければリポジトリルートを基準に記載する。

## 目的

Web の上部バーに 🔔 を置き、サーバーをまたいで「自分宛て」のお知らせを読めるようにする。
既存の 2 つとは役割が違うので、置き換えず並べて使う。

| 仕組み | 宛先 | 届く条件 |
|---|---|---|
| お知らせバナー (#502) | 全利用者 | 運営が出したとき |
| 予定のプッシュ通知 (#176) | 範囲 (全サーバー / 自分が作った予定) に合う人 | 予定の通知時刻 |
| **通知センター (これ)** | **特定の 1 人** | 本人に関わる出来事が起きたとき |

## 載せるもの

| 種類 (`kind`) | 宛先 | 実装する PR |
|---|---|---|
| `poll_confirmed` 回答した日程調整の日時が決まった | 回答した人 (確定した本人を除く) | 通知センター (実装済み) |
| `rsvp_promoted` キャンセル待ちから参加になった | 繰り上がった人 | #235 |
| `rsvp_event_rescheduled` 参加予定の日時が変わった | 参加・待機・未定の人 (変更した本人を除く) | #235 |
| `rsvp_event_deleted` 参加予定が削除された | 参加・待機・未定の人 (削除した本人を除く) | #235 |

`poll_confirmed` を最初に載せるのは、既存機能だけで完結し、参加受付を待たずに単独でリリースできるため。
1 回の操作で 1 人に送る知らせは 1 件にまとめる (繰り返し予定の扱いは[参加受付の設計](event-rsvp.md#日時の変更と削除))。
予定の通常の通知は載せない (件数が多く、本人宛ての知らせが埋もれる)。

## データ

```sql
CREATE TABLE user_notifications (
    id BIGSERIAL PRIMARY KEY,
    discord_user_id TEXT NOT NULL,
    guild_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    -- 完全に削除されても「削除された」という知らせは残す
    event_id INTEGER REFERENCES events(id) ON DELETE SET NULL,
    -- 発生時点の予定名・日時など。表示文は web が kind と params から組み立てる (日英対応)
    params JSONB NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at TIMESTAMPTZ
);
CREATE INDEX ON user_notifications (discord_user_id, id DESC);
CREATE INDEX ON user_notifications (discord_user_id) WHERE read_at IS NULL;
-- 予定を消すときの外部キーの更新で全件を走査しない
CREATE INDEX ON user_notifications (event_id) WHERE event_id IS NOT NULL;
```

- **宛先は Better Auth の `user.id` ではなく Discord ユーザー ID**。Discord のボタン (#489) だけで回答し、
  Web に一度もログインしていない人にも書け、初めてログインしたときに読める。
- `params` の形は種類ごとに決め、日時は `events` と同じ JST の文字列 (`YYYY-MM-DDTHH:MM:SS`) で持つ。
  `poll_confirmed` は `{ poll_title, event_name, start_at, end_at, is_all_day }`。
- 書き込みは `shared/user_notifications.rs` に置き、元の操作と**同じトランザクション**で行う (操作が失敗したら知らせも残らない)。
- 作成から 90 日を過ぎたもの、または 1 人 200 件を超えた古いものから Bot の定期タスク
  (`bot/src/tasks/user_notification_cleanup.rs`、1 時間おき) で消す。書き込み時には件数を見ないので、次の掃除までは 200 件を少し超えることがある。
- `"user"` への外部キーが無いので、利用者情報を消しても自動では消えない。
  [削除の請求への対応手順](operations.md#利用者情報の削除の請求への対応)とプライバシーポリシーにこの表を含める。
  運営者は、ほかの表と同じく管理コンソールの SQL から読める。
- 対になる rollback SQL は `api/rollback/20261231090000_drop_user_notifications.sql`。
  プッシュ通知の分 (`20261231093020_drop_user_notification_push.sql`) を先に流す。

## API

すべて `AuthUser` で、対象は常にセッション本人。宛先の ID はリクエストから受け取らない。

| メソッド | パス | 内容 |
|---|---|---|
| GET | `/users/@me/notifications?before=<id>` | 新しい順に 30 件ずつ。続きの有無と、予定の現在の開始日時・開けるか (ゴミ箱・完全削除なら不可) も返す |
| GET | `/users/@me/notifications/unread-count` | 未読数 (100 以上は 99+ と表示) |
| POST | `/users/@me/notifications/read` | `{ids}` (200 件まで) または `{up_to}` を既読にする。どちらか一方だけを指定する |

**退出したサーバーの知らせは返さない。** 予定名を含むため、一覧・未読数とも `member_access` (キャッシュあり) で
現在も所属しているサーバーに絞る。所属を確認できないとき (Discord の障害など) は、そのサーバーの分だけを除き全体は失敗させない。
所属のキャッシュは 60 秒で切れるので、未読数の取得では**未読のあるサーバーだけ**を、横断カレンダーと同じく同時 4 件までで確認する。

`up_to` (画面に出ている最新の ID) を使うのは、「すべて既読」を押した瞬間に届いた、まだ見ていない知らせまで既読にしないため。
**`up_to` にも一覧と同じ所属の絞り込みをかける。** かけないと、Discord の障害で一覧から除かれた知らせまで、見ないまま既読になる。
ID は採番順と確定順が入れ替わることがあり、一覧の取得直後に小さい ID が現れるとその分も既読になるが、まれなので許容する
(一覧には残る)。一覧を取得したときは所属を確認できず、「すべて既読」を押すまでに確認できるようになったサーバーの分も同じ。
`ids` は本人宛てかだけを確かめ、所属は確認しない (一覧で見たものを個別に既読にするので、Discord の障害中でも既読にできる)。

## 画面

- `web/src/components/dashboard-shell.tsx` のヘッダーで `?` の左に置く。未読があれば件数のバッジを出し、
  `aria-label` に未読数を含める。
- 押すと PC はポップオーバー、スマホはシートで一覧を出す。各行はサーバー名・内容・経過時間。
- 行を押すと既読にして、カレンダーで予定の**現在の**開始日を表示し、詳細を開く (`poll_confirmed` も確定してできた予定を開く)。
  ゴミ箱にある・完全に削除された予定はリンクにしない。
- 同じサーバーのカレンダーを開いているときは、URL を変えても詳細が開かない
  (`web/src/components/event-calendar.tsx` は `initialEventId` を初回の表示でだけ読む。日時が変わっていたときの引き直しは `web/src/hooks/use-reveal-event.ts`)。そこで、表示中のカレンダーが予定を開く関数を
  `web/src/hooks/use-open-calendar-event.ts` の context に登録し、🔔 からはそれを呼ぶ (検索結果を選んだときと同じ処理)。
  ほかのページ・ほかのサーバーからは、`?date=...&event=...` のリンクで移動する。
- **開いただけでは既読にしない** (行を押すか「すべて既読」で既読)。端末のプッシュ通知を押して予定を開いたときも、未読のまま残る。
- 未読数は 5 分ごと (お知らせバナーと同じ。画面が裏にある間は止める) と、画面に戻ったときに取り直す。
  回答や既読の mutation の後は、対応するクエリを更新する。

## プッシュ通知

端末を登録している人には、同じ知らせを端末にも送る (`api/src/push/personal.rs`)。既存の `push_outbox` は予定と通知時刻が単位で、
配信直前に「まだその時刻に通知する予定か」を検査するため、特定の人宛てには使えない。配信待ちの表だけを分ける。

```sql
CREATE TABLE user_notification_deliveries (
    notification_id BIGINT NOT NULL REFERENCES user_notifications(id) ON DELETE CASCADE,
    subscription_id INTEGER NOT NULL REFERENCES push_subscriptions(id) ON DELETE CASCADE,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    done BOOLEAN NOT NULL DEFAULT false,
    PRIMARY KEY (notification_id, subscription_id)
);
CREATE INDEX ON user_notification_deliveries (next_attempt_at) WHERE NOT done;
CREATE INDEX ON user_notification_deliveries (subscription_id);
-- 既定値を true で足してから false に変え、既存の行を書き換えずに「展開済み」にする
ALTER TABLE user_notifications ADD COLUMN push_expanded BOOLEAN NOT NULL DEFAULT true;
ALTER TABLE user_notifications ALTER COLUMN push_expanded SET DEFAULT false;
-- 15 秒ごとに未展開の分だけを探す
CREATE INDEX ON user_notifications (id) WHERE NOT push_expanded;
ALTER TABLE user_push_settings ADD COLUMN personal BOOLEAN NOT NULL DEFAULT true;
UPDATE user_push_settings SET personal = false WHERE scope = 'off';
INSERT INTO user_push_settings (user_id, personal)
    SELECT DISTINCT user_id, false FROM push_subscriptions ON CONFLICT (user_id) DO NOTHING;
```

- 暗号化・送信・試行回数 (5 回)・購読の停止は `api/src/push.rs` の処理を共用する。連続して失敗した件数は予定の通知と合わせて数える。
  15 秒ごとに未送信の分を端末ごとに展開して送り、1 時間を過ぎたら送らない。送信の記録は 1 日で消す。
  知らせより後に登録した端末には、予定の通知と同じく送らない。
- 送信直前に所属をキャッシュなしで確認し、既読なら送らない。`poll_confirmed` は、予定が消えていれば (ゴミ箱を含む) 送らない (🔔 には残る)。
  `rsvp_promoted` は、今も参加中で `promoted_at` が一致し、予定がゴミ箱に無いことも確かめる (辞退した後に「参加になりました」を届けない)。
- 文は端末の言語で api が組み立てる (Service Worker は受け取った文を出すだけ)。題名は 🔔 と同じ文、日時とリンク先は予定の**現在の**開始日時にする。
  **種類を足すときは `personal.rs` の `payload` にも文を足す。** 足さないと 🔔 には出るが、端末には送られない。
- 「自分宛てのお知らせ」のオン / オフ (`personal`) を通知範囲とは別に設ける。いま範囲をオフにしている人には、移行後も勝手に送らない。
  範囲を保存せずに端末だけを登録していた人 (設定の行が無い) もオフとみなし、移行時に行を作る。
- 移行後に使い始めた人はオンにする。端末の登録時に、設定の行が無ければ既定値 (`scope = 'off', personal = true`) で作る。
  **`personal` の既定値は `true` にする。** 設定画面では端末の登録より先に「通知する予定」を選ぶことが多く、そのときに行ができる。
  既定値が `false` だと、登録時にはもう行があるので、初めて使う人までオフになってしまう。
- 適用時点より前の知らせは `push_expanded = true` にし、過去分をまとめて送らない。

## PR の分け方

1. 表・共有モジュール・API・🔔 の画面・`poll_confirmed`・掃除・使い方・プライバシーポリシー・更新履歴 (実装済み)
2. プッシュ通知への配信と設定 (実装済み)

## 確認すること

- 他人の知らせを読めない・既読にできない。退出したサーバーの知らせと未読数が出ない
- 日程調整の確定が失敗・ロールバックしたとき、知らせが残らない
- 予定を完全に削除しても `rsvp_event_deleted` が残り、壊れたリンクにならない
- 「すべて既読」と新着が同時に起きても、新着が未読のまま残る
- 既読にした・設定をオフにした・退出した後は、端末に届かない。過去の知らせがまとめて届かない
