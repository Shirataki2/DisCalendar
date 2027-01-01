"use client";

import { TriangleAlertIcon, XIcon } from "lucide-react";
import Link from "next/link";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { useLanguage } from "@/components/language-provider";
import {
  emitStorageChange,
  readStorage,
  subscribeStorage,
  writeStorage,
} from "@/hooks/local-storage-store";
import { useMediaQuery } from "@/hooks/use-media-query";
import {
  channelAlertKey,
  describeChannelAlert,
  dismissedChannelAlertsKey,
  findChannelAlerts,
  parseDismissedChannelAlerts,
} from "@/lib/channel-alerts";
import {
  useGuildChannelsQuery,
  useGuildConfigQuery,
  useMyPermissionsQuery,
} from "@/lib/query/guild";

/** 案内を出している間の一覧の再取得の間隔。api が一覧を 1 分キャッシュするので、それより短くしても早く消えない */
const RECHECK_INTERVAL_MS = 60_000;

/** 理由まで最初から出す画面の大きさ。これより狭い・低い画面 (スマホなど) では折りたたむ */
const ROOMY_QUERY = "(min-width: 40rem) and (min-height: 32rem)";

const ACTION_CLASS =
  "rounded-xs font-medium underline underline-offset-4 outline-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-current";

/**
 * 通知先・日程調整の投稿先に Bot が投稿できないことを、管理権限のある人に知らせる案内 (#541)。
 *
 * 判定と文は lib/channel-alerts.ts。画面に浮かべるとスマホで日付のタップを遮るので、カレンダーの上に置く。
 * その分カレンダーが縮むので、小さい画面では見出しだけを出し、理由は押すと開く。
 * 横向きのスマホはカレンダーの高さがほとんど残らないので出さない (縦向きに戻すと出る)。
 * 閉じると、その端末では同じ内容を出さない。内容が変わったときと、直ってからまた起きたときは出す。
 * Discord で権限を直した場合は、api と web が一覧をそれぞれ 1 分キャッシュしているので、消えるまで最大 2 分ほどかかる
 * (サーバー設定で投稿先を選び直した場合はすぐ消える)
 */
export function ChannelAlertBanner({
  guildId,
  settingsHref,
}: {
  guildId: string;
  /** サーバー設定 (通知先のある「全般」) のページ */
  settingsHref: string;
}) {
  const { t, language } = useLanguage();
  const configQuery = useGuildConfigQuery(guildId);
  const permissionsQuery = useMyPermissionsQuery(guildId);
  // 取り直しに失敗したときは、直前に成功した値で判定し続けない (Bot がサーバーから外れた場合など)
  const config = configQuery.isError ? undefined : configQuery.data;
  const canManage =
    !permissionsQuery.isError &&
    permissionsQuery.data?.can_manage_server === true;
  const enabled =
    canManage &&
    config !== undefined &&
    (config.notification_channel_id !== null ||
      config.poll_channel_id !== null);
  const channelsQuery = useGuildChannelsQuery(guildId, enabled, (channels) =>
    config && channels && findChannelAlerts(config, channels).length > 0
      ? RECHECK_INTERVAL_MS
      : false,
  );
  const channels = channelsQuery.isError ? undefined : channelsQuery.data;

  // 判定できないとき (読み込み中・取得の失敗・権限なし) は undefined。「問題なし」の空の配列とは分ける
  const alerts = useMemo(
    () =>
      enabled && config && channels
        ? findChannelAlerts(config, channels)
        : undefined,
    [enabled, config, channels],
  );

  const storageKey = dismissedChannelAlertsKey(guildId);
  const saved = useSyncExternalStore(
    subscribeStorage,
    () => readStorage(storageKey),
    () => null,
  );
  const dismissed = useMemo(() => parseDismissedChannelAlerts(saved), [saved]);

  // 直った投稿先の記録は捨てる (また投稿できなくなったときに、閉じた扱いのまま気づけなくなるのを防ぐ)
  useEffect(() => {
    if (!alerts) return;
    const active = new Set(alerts.map(channelAlertKey));
    const kept = dismissed.filter((key) => active.has(key));
    if (kept.length === dismissed.length) return;
    writeStorage(storageKey, JSON.stringify(kept));
    emitStorageChange();
  }, [alerts, dismissed, storageKey]);

  const roomy = useMediaQuery(ROOMY_QUERY);
  const [expanded, setExpanded] = useState(false);

  const visible = (alerts ?? []).filter(
    (alert) => !dismissed.includes(channelAlertKey(alert)),
  );
  if (visible.length === 0) return null;

  function dismiss() {
    writeStorage(
      storageKey,
      JSON.stringify([...dismissed, ...visible.map(channelAlertKey)]),
    );
    emitStorageChange();
  }

  return (
    <section
      aria-label={t("投稿先の確認")}
      // 一覧の取得後に出るので、読み上げでも気づけるよう status として扱う (割り込みはしない)
      role="status"
      className="flex shrink-0 items-start gap-2 [@media(max-height:27rem)_and_(pointer:coarse)]:hidden rounded-md border border-amber-200 bg-amber-50 px-3 py-2 text-sm text-amber-950 dark:border-amber-900 dark:bg-amber-950 dark:text-amber-50"
    >
      <TriangleAlertIcon className="mt-0.5 size-4 shrink-0" aria-hidden />
      <div className="min-w-0 flex-1 leading-relaxed [overflow-wrap:anywhere]">
        {visible.map((alert) => {
          const { title, detail } = describeChannelAlert(alert, language);
          return (
            <p key={channelAlertKey(alert)}>
              <span className="font-bold">{title}</span>
              {(roomy || expanded) &&
                (language === "en" ? ` ${detail}` : detail)}
            </p>
          );
        })}
        <div className="flex flex-wrap gap-x-4">
          <Link href={settingsHref} className={ACTION_CLASS}>
            {t("サーバー設定を開く")}
          </Link>
          {!roomy && (
            <button
              type="button"
              aria-expanded={expanded}
              onClick={() => setExpanded((current) => !current)}
              className={ACTION_CLASS}
            >
              {t(expanded ? "理由を隠す" : "理由を見る")}
            </button>
          )}
        </div>
      </div>
      <button
        type="button"
        aria-label={t("投稿先の案内を閉じる")}
        title={t("閉じる")}
        onClick={dismiss}
        className="-my-1 -mr-1 inline-flex size-9 shrink-0 items-center justify-center rounded-md outline-none transition-colors hover:bg-black/5 focus-visible:outline-2 focus-visible:outline-current dark:hover:bg-white/10"
      >
        <XIcon className="size-4" aria-hidden />
      </button>
    </section>
  );
}
