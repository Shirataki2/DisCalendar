"use client";

import { useState } from "react";
import { useLanguage } from "@/components/language-provider";
import { Input } from "@/components/ui/input";
import { publicOrigin } from "@/lib/activity/links";
import { cn } from "@/lib/utils";

/**
 * メンバー向けの画面 (予定の詳細・日程調整) のリンクのコピー (#542)。
 * ボタンの見た目と結果の置き場所は画面ごとに違うので、状態と結果の表示だけを共通にする。
 * `path` は今の URL ではなく ID から組み立てたものを渡す (カレンダーの URL は月を移動しても変わらず、
 * Activity では Discord のプロキシの URL になる)
 */
export function useCopyLink(path: string) {
  const [result, setResult] = useState<"copied" | "failed" | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(`${publicOrigin()}${path}`);
      setResult("copied");
    } catch {
      // 権限が無い・iframe の中 (Activity) など。URL を出して手でコピーしてもらう
      setResult("failed");
    }
  };
  return { result, copy };
}

/** コピーの結果。誰が開けるリンクかを `note` で添える */
export function CopyLinkResult({
  path,
  result,
  note,
  className,
}: {
  path: string;
  result: "copied" | "failed" | null;
  note: string;
  className?: string;
}) {
  const { t } = useLanguage();
  return (
    // 結果が無い間も role="status" の要素は置いておく (後から入った文字が読み上げられるように)
    <div className={cn(result && "space-y-1.5 py-2 text-xs", className)}>
      <p role="status">
        {result && (
          <>
            {t(
              result === "copied"
                ? "リンクをコピーしました。"
                : "コピーできませんでした。下の URL を選択してコピーしてください",
            )}
            <span className="block text-muted-foreground">{note}</span>
          </>
        )}
      </p>
      {result === "failed" && (
        <Input
          aria-label={t("リンクの URL")}
          readOnly
          value={`${publicOrigin()}${path}`}
          onFocus={(e) => e.target.select()}
        />
      )}
    </div>
  );
}
