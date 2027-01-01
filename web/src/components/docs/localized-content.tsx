"use client";

import { type ReactNode, useLayoutEffect, useRef } from "react";
import { useLanguage, useLanguageLoaded } from "@/components/language-provider";

/** 両言語の本文はサーバーで描画し、選択した言語だけを表示・読み上げする。 */
export function LocalizedContent({
  ja,
  en,
}: {
  ja: ReactNode;
  en?: ReactNode;
}) {
  const { language } = useLanguage();
  const loaded = useLanguageLoaded();
  const showsEnglish = language === "en" && !!en;
  const settled = useRef(loaded);

  // URL の #id への移動は、ブラウザが最初の日本語の本文で済ませてしまう。読み込み直後に英語へ
  // 切り替わると見出しの位置が変わるので、そのときに 1 度だけ移動し直す。利用者が後から言語を切り替えたときや、
  // 再読み込み・戻る操作でブラウザが元の位置に戻すときは動かさない
  useLayoutEffect(() => {
    if (settled.current || !loaded) return;
    settled.current = true;
    if (!showsEnglish) return;
    const [navigation] = performance.getEntriesByType(
      "navigation",
    ) as PerformanceNavigationTiming[];
    if (navigation?.type !== "navigate") return;
    document.getElementById(location.hash.slice(1))?.scrollIntoView();
  }, [loaded, showsEnglish]);

  return <div lang={showsEnglish ? "en" : "ja"}>{showsEnglish ? en : ja}</div>;
}
