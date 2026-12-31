"use client";

import {
  BellIcon,
  CalendarCogIcon,
  CalendarDaysIcon,
  ChevronDownIcon,
  KeyboardIcon,
  LayoutGridIcon,
  LogOutIcon,
  PlugIcon,
} from "lucide-react";
import Link from "next/link";
import { useState } from "react";
import { CalendarSettingsDialog } from "@/components/calendar-settings-dialog";
import { useOpenKeyboardShortcuts } from "@/components/keyboard-shortcuts-dialog";
import { useLanguage } from "@/components/language-provider";
import { PushSettingsDialog } from "@/components/push-settings-dialog";
import { ThemeToggleContent, useThemeToggle } from "@/components/theme-toggle";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useSignOut } from "@/hooks/use-sign-out";
import { firstChar } from "@/lib/char-count";
import { ROUTES } from "@/lib/site";

interface Props {
  name: string;
  image: string | null;
}

/**
 * ヘッダ右端のアカウントメニュー (旧実装の AccountMenu.vue 相当)。
 * アバターを押すとドロップダウンで「サーバー一覧」「すべての予定」「カレンダーの表示設定」「テーマ切替」「ログアウト」を出す
 */
export function UserMenu({ name, image }: Props) {
  const { t } = useLanguage();
  const signOut = useSignOut();
  const toggleTheme = useThemeToggle();
  // ダイアログはメニューが閉じても残るよう、メニューの外に置いて開閉だけここで持つ
  const [pushSettingsOpen, setPushSettingsOpen] = useState(false);
  const [calendarSettingsOpen, setCalendarSettingsOpen] = useState(false);
  // ショートカット一覧 (#160) のダイアログは DashboardShell が持つ (context 経由で開く)
  const openKeyboardShortcuts = useOpenKeyboardShortcuts();

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger
          render={
            <Button
              type="button"
              variant="ghost"
              size="lg"
              aria-label={t("アカウントメニュー")}
              className="rounded-full px-1.5 sm:pr-2"
            />
          }
        >
          {image ? (
            // biome-ignore lint/performance/noImgElement: Discord CDN のアバターは最適化不要
            <img src={image} alt="" className="size-7 rounded-full" />
          ) : (
            <span className="flex size-7 items-center justify-center rounded-full bg-foreground/10 text-xs font-bold">
              {firstChar(name)}
            </span>
          )}
          <span className="hidden max-w-40 truncate text-sm font-medium sm:inline">
            {name}
          </span>
          <ChevronDownIcon
            className="hidden size-4 text-muted-foreground sm:block"
            aria-hidden
          />
        </DropdownMenuTrigger>
        {/* 幅は「ライトテーマに切り替え」が 1 行に収まるように取る */}
        <DropdownMenuContent align="end" className="min-w-56">
          {/* ヘッダに名前を出さないスマホ幅ではメニューの先頭に出す */}
          <DropdownMenuGroup className="sm:hidden">
            <DropdownMenuLabel className="truncate">{name}</DropdownMenuLabel>
          </DropdownMenuGroup>
          <DropdownMenuSeparator className="sm:hidden" />
          <DropdownMenuItem render={<Link href={ROUTES.dashboard} />}>
            <LayoutGridIcon aria-hidden />

            {t("サーバー一覧")}
          </DropdownMenuItem>
          <DropdownMenuItem render={<Link href={ROUTES.dashboardAll} />}>
            <CalendarDaysIcon aria-hidden />

            {t("すべての予定")}
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => setCalendarSettingsOpen(true)}>
            <CalendarCogIcon aria-hidden />

            {t("カレンダーの表示設定")}
          </DropdownMenuItem>
          <DropdownMenuItem onClick={() => setPushSettingsOpen(true)}>
            <BellIcon aria-hidden />

            {t("プッシュ通知")}
          </DropdownMenuItem>
          <DropdownMenuItem onClick={toggleTheme}>
            <ThemeToggleContent />
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem render={<Link href="/mcp/connections" />}>
            <PlugIcon aria-hidden />

            {t("MCP 接続管理")}
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          {openKeyboardShortcuts && (
            <DropdownMenuItem onClick={openKeyboardShortcuts}>
              <KeyboardIcon aria-hidden />

              {t("キーボードショートカット")}
            </DropdownMenuItem>
          )}
          <DropdownMenuItem onClick={() => void signOut()}>
            <LogOutIcon aria-hidden />

            {t("ログアウト")}
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>
      {/* メニューを閉じてもダイアログが残るよう、メニューの外に置く */}
      <PushSettingsDialog
        open={pushSettingsOpen}
        onOpenChange={setPushSettingsOpen}
      />
      <CalendarSettingsDialog
        open={calendarSettingsOpen}
        onOpenChange={setCalendarSettingsOpen}
      />
    </>
  );
}
