import type {
  PollConfirmedParams,
  PollDeadlinePassedParams,
  UserNotification,
} from "@/lib/api/types";
import { describeEventRange } from "@/lib/calendar-events";
import { type Language, translate } from "@/lib/i18n";

// 自分宛てのお知らせ (#526) の表示文。api は発生時点の内容 (params) だけを持ち、文は言語に合わせてここで組み立てる

/** バッジに出す未読数。100 件以上は「99+」にする */
export function unreadBadge(count: number): string {
  return count > 99 ? "99+" : String(count);
}

export interface NotificationText {
  title: string;
  /** 2 行目以降 (予定名・日時・次にすること)。無ければ空 */
  details: string[];
  /** 対象が削除されていて開けないときの文 */
  missing?: string;
}

/** お知らせの内容。知らない種類 (画面を開いたまま新しい種類が増えたとき) は汎用の文にする */
export function describeNotification(
  notification: Pick<UserNotification, "kind" | "params" | "event" | "poll">,
  language: Language,
): NotificationText {
  const { event, poll } = notification;
  switch (notification.kind) {
    case "poll_confirmed": {
      const params = notification.params as unknown as PollConfirmedParams;
      const range = describeEventRange(params, language);
      return {
        title: translate(language, "「{title}」の日時が決まりました", {
          title: params.poll_title,
        }),
        details: [
          // 確定のときに予定名を変えていなければ、同じ名前を繰り返さない
          ...(params.event_name === params.poll_title
            ? []
            : [params.event_name]),
          range,
        ],
        missing: event
          ? undefined
          : translate(language, "この予定は削除されています"),
      };
    }
    case "poll_deadline_passed": {
      const params = notification.params as unknown as PollDeadlinePassedParams;
      return {
        title: translate(language, "「{title}」の回答が締め切られました", {
          title: params.poll_title,
        }),
        // お知らせを読む前に、ほかの人が確定していることもある
        details: poll
          ? [
              translate(
                language,
                poll.confirmed
                  ? "日時は確定済みです"
                  : "日時を確定してください",
              ),
            ]
          : [],
        missing: poll
          ? undefined
          : translate(language, "この日程調整は削除されています"),
      };
    }
    default:
      return {
        title: translate(language, "新しいお知らせがあります"),
        details: [],
      };
  }
}

/** お知らせが指す日程調整を開くパス */
export function notificationPollPath(guildId: string, pollId: number): string {
  return `/dashboard/${guildId}/polls/${pollId}`;
}

/** お知らせが指す予定を開くパス。予定は**現在の**開始日で開く */
export function notificationEventPath(
  guildId: string,
  event: { id: number; start_at: string },
): string {
  return `/dashboard/${guildId}?date=${event.start_at.slice(0, 10)}&event=${event.id}`;
}

const MINUTE = 60;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** 「5 分前」のような経過時間。お知らせは 90 日で消えるので、日数より大きい単位は使わない */
export function formatElapsed(
  createdAt: string,
  now: number,
  language: Language,
): string {
  // 端末の時計が遅れていて未来に見えるときも「たった今」にする
  const seconds = Math.floor((now - Date.parse(createdAt)) / 1000);
  if (seconds < MINUTE) return translate(language, "たった今");
  const [value, unit] =
    seconds < HOUR
      ? ([Math.floor(seconds / MINUTE), "minute"] as const)
      : seconds < DAY
        ? ([Math.floor(seconds / HOUR), "hour"] as const)
        : ([Math.floor(seconds / DAY), "day"] as const);
  return new Intl.RelativeTimeFormat(language).format(-value, unit);
}
