import type { Metadata } from "next";
import Link from "next/link";
import { notFound } from "next/navigation";
import { AddToCalendarMenu } from "@/components/add-to-calendar-menu";
import { EventDescription } from "@/components/event-description";
import { Message } from "@/components/language-provider";
import { LanguageSwitcher } from "@/components/language-switcher";
import { LocalizedEventRange } from "@/components/localized-date";
import { sharedEventIcsPath, sharePagePath } from "@/lib/add-to-calendar";
import { getSharedEvent } from "@/lib/api/public-share";
import { describeEventRange } from "@/lib/calendar-events";
import { locationUrl } from "@/lib/event-location";
import { pageOpenGraph, SITE_URL } from "@/lib/site";

export const dynamic = "force-dynamic";
type Props = { params: Promise<{ token: string }> };

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const { token } = await params;
  const event = await getSharedEvent(token);
  if (!event) notFound();
  const description = `${describeEventRange(event)}${event.is_all_day ? " (終日)" : " (日本時間)"} · ${event.guild_name}`;
  return {
    metadataBase: new URL(SITE_URL),
    title: event.name,
    description,
    robots: { index: false, follow: false },
    referrer: "no-referrer",
    // 画像は同じセグメントの opengraph-image.tsx (予定ごとの画像) を使う
    openGraph: pageOpenGraph({
      title: event.name,
      description,
      url: `/share/${token}`,
      image: false,
    }),
    twitter: { card: "summary_large_image", title: event.name, description },
  };
}

export default async function SharePage({ params }: Props) {
  const { token } = await params;
  const event = await getSharedEvent(token);
  if (!event) notFound();
  return (
    <main className="mx-auto w-full max-w-2xl px-5 py-12 sm:py-20">
      <Link href="/" className="text-sm font-semibold text-muted-foreground">
        DisCalendar
      </Link>
      <LanguageSwitcher />
      <article className="mt-8 space-y-6 rounded-2xl border bg-card p-6 sm:p-10">
        <div className="flex items-center gap-3">
          {event.guild_avatar_url ? (
            // biome-ignore lint/performance/noImgElement: Discord CDN のアイコンは最適化不要
            <img
              src={event.guild_avatar_url}
              alt=""
              width={40}
              height={40}
              referrerPolicy="no-referrer"
              className="size-10 shrink-0 rounded-full object-cover"
            />
          ) : (
            <span
              aria-hidden="true"
              className="flex size-10 shrink-0 items-center justify-center rounded-full bg-foreground/10 font-semibold"
            >
              {Array.from(event.guild_name)[0]}
            </span>
          )}
          <p className="min-w-0 text-sm text-muted-foreground break-words">
            {event.guild_name}
          </p>
        </div>
        <h1 className="text-3xl font-bold break-words">{event.name}</h1>
        <p>
          <LocalizedEventRange
            event={{
              start_at: event.start_at,
              end_at: event.end_at,
              is_all_day: event.is_all_day,
            }}
          />
        </p>
        {event.location && (
          <p className="break-words">
            <span className="font-medium">
              <Message message="場所：" />
            </span>{" "}
            {locationUrl(event.location) ? (
              <a
                href={event.location}
                target="_blank"
                rel="noopener noreferrer"
                className="break-all text-primary underline underline-offset-4"
              >
                {event.location}
              </a>
            ) : (
              event.location
            )}
          </p>
        )}
        {event.description && (
          <EventDescription>{event.description}</EventDescription>
        )}
        {/* 閲覧者は未ログインで、メンバーとは限らない。リンク先はカレンダー画面ではなくこのページにする (#348) */}
        <AddToCalendarMenu
          event={{
            name: event.name,
            description: event.description,
            location: event.location,
            is_all_day: event.is_all_day,
            start_at: event.start_at,
            end_at: event.end_at,
          }}
          eventPath={sharePagePath(token)}
          icsPath={sharedEventIcsPath(token)}
          size="lg"
        />
        <div className="border-t pt-6">
          <Link
            href={`/dashboard/${event.guild_id}`}
            className="text-primary underline underline-offset-4"
          >
            <Message message="サーバーのカレンダーを開く" />
          </Link>
          <p className="mt-2 text-xs text-muted-foreground">
            <Message message="カレンダーの閲覧にはログインとサーバーへの参加が必要です。" />
          </p>
        </div>
      </article>
    </main>
  );
}
