"use client";

import Link from "next/link";
import type { ComponentPropsWithoutRef } from "react";

/**
 * 本文からサイト内 (`/docs/...` や同じページの `#id`) へのリンク。
 * `#id` だけのリンクも素の <a> にしない: Next の管理しない履歴が残り、別のページから「戻る」と URL だけが変わって本文が戻らない
 */
export function ContentLink({
  href,
  ...props
}: Omit<ComponentPropsWithoutRef<"a">, "href"> & { href: string }) {
  return (
    <Link
      href={href}
      onNavigate={() => {
        // Next は URL が変わらない移動ではスクロールしない。同じリンクをもう一度押しても見出しへ動くよう、ここで移動する
        const { pathname, hash } = new URL(href, location.href);
        if (pathname !== location.pathname) return;
        document.getElementById(hash.slice(1))?.scrollIntoView();
      }}
      {...props}
    />
  );
}
