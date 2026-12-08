"use client";

import { useEffect, useState } from "react";
import { useLanguage } from "@/components/language-provider";
import { ADOPTED_SERVER_COUNT } from "@/lib/site";

const MESSAGE = "{count} 以上の Discord サーバーで導入されています";
const DURATION_MS = 1200;

/** 経過の割合 (0〜1) を、終わりにかけてゆっくりになる進み具合に変える (easeOutCubic) */
export function easeOutCubic(progress: number): number {
  const clamped = Math.min(Math.max(progress, 0), 1);
  return 1 - (1 - clamped) ** 3;
}

/**
 * LP のヒーローに出す導入実績。数字は表示時に 0 から短くカウントアップする。
 * 静的生成の HTML と JavaScript が動かない環境では最初から最終値を出し、
 * 視差効果を減らす設定 (prefers-reduced-motion) ではアニメーションしない。
 * 読み上げは途中の数字を拾わないよう、最終値の文を別に用意する
 */
export function AdoptionCount({ className }: { className?: string }) {
  const { t, language } = useLanguage();
  const [count, setCount] = useState(ADOPTED_SERVER_COUNT);

  useEffect(() => {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    let frame = 0;
    let start: number | undefined;
    const step = (now: number) => {
      start ??= now;
      const progress = (now - start) / DURATION_MS;
      setCount(Math.round(ADOPTED_SERVER_COUNT * easeOutCubic(progress)));
      if (progress < 1) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => {
      cancelAnimationFrame(frame);
      setCount(ADOPTED_SERVER_COUNT);
    };
  }, []);

  return (
    <div className={className}>
      <p className="sr-only">{t(MESSAGE, { count: ADOPTED_SERVER_COUNT })}</p>
      <div aria-hidden className="flex flex-col items-center">
        <span className="text-6xl font-extralight tracking-tight text-white tabular-nums sm:text-7xl">
          {new Intl.NumberFormat(language === "en" ? "en-US" : "ja-JP").format(
            count,
          )}
          +
        </span>
        <span className="mt-3 text-xs font-medium tracking-[0.3em] text-neutral-400 uppercase">
          {t("Discord サーバーで導入")}
        </span>
      </div>
    </div>
  );
}
