"use client";

import { CircleHelpIcon, MenuIcon } from "lucide-react";
import Link from "next/link";
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";
import { AnnouncementBanner } from "@/components/announcement-banner";
import { CalendarSettingsDialog } from "@/components/calendar-settings-dialog";
import { DashboardNav } from "@/components/dashboard-nav";
import {
  KeyboardShortcutsDialog,
  OpenKeyboardShortcutsContext,
} from "@/components/keyboard-shortcuts-dialog";
import { useLanguage } from "@/components/language-provider";
import { LanguageSwitcher } from "@/components/language-switcher";
import { Logo } from "@/components/logo";
import { NotificationCenter } from "@/components/notification-center";
import { PushSettingsDialog } from "@/components/push-settings-dialog";
import { Button } from "@/components/ui/button";
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet";
import {
  type CalendarEventOpener,
  CalendarEventOpenerContext,
} from "@/hooks/use-open-calendar-event";
import { SIDEBAR_COOKIE } from "@/lib/dashboard-sidebar";
import { ROUTES } from "@/lib/site";

/** Tailwind の lg ブレークポイント。これ以上なら常設サイドバー、未満ならオーバーレイのドロワー */
const DESKTOP_QUERY = "(min-width: 64rem)";

interface Props {
  /** 管理コンソールへのリンクを出すか */
  admin: boolean;
  /** PC のサイドバーの初期状態 (cookie から。サーバー側で決めてちらつきを防ぐ) */
  defaultSidebarOpen: boolean;
  /** ヘッダ右端のアカウントメニュー (サーバー側で session を読んで作る) */
  user: ReactNode;
  children: ReactNode;
}

/**
 * ダッシュボードのアプリバーとナビゲーションドロワー (旧実装の AppHeader.vue + NavDrawer.vue 相当)。
 * - PC (lg 以上): ハンバーガーで開閉する常設サイドバー。既定は旧版と同じく開いた状態で、開閉は cookie に覚える
 * - それ未満: ハンバーガーで左から出るオーバーレイ (Sheet)。リンクを押すと閉じる
 * フッタは layout 側でこの下に置く (サイドバーより下まで全幅で出すため)
 */
export function DashboardShell({
  admin,
  defaultSidebarOpen,
  user,
  children,
}: Props) {
  const { t } = useLanguage();
  const [sidebarOpen, setSidebarOpen] = useState(defaultSidebarOpen);
  const [drawerOpen, setDrawerOpen] = useState(false);
  // カレンダーの表示設定 (#96)。ダイアログはここに置く (ドロワー (Sheet) の中に置くと、
  // 項目を押してドロワーが閉じたときに一緒にアンマウントされて開けない)
  const [pushSettingsOpen, setPushSettingsOpen] = useState(false);
  const [calendarSettingsOpen, setCalendarSettingsOpen] = useState(false);
  // キーボードショートカットの一覧 (#160) も同じ理由でここに置き、アカウントメニューと
  // カレンダーの "?" キーには context で「開く」だけを渡す
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const openShortcuts = useCallback(() => setShortcutsOpen(true), []);
  // 表示中のカレンダーが、予定を開く関数をここに登録する。ヘッダーの 🔔 (#526) から使う
  const calendarEventOpener = useRef<CalendarEventOpener | null>(null);

  const toggleSidebar = () => {
    const next = !sidebarOpen;
    setSidebarOpen(next);
    // biome-ignore lint/suspicious/noDocumentCookie: Cookie Store API は Safari / Firefox の少し前の版に無いので document.cookie を使う
    document.cookie = `${SIDEBAR_COOKIE}=${next ? "open" : "closed"}; path=/; max-age=31536000; samesite=lax`;
  };

  // ドロワーを開いたまま PC 幅に広げたときは閉じる (サイドバーと二重に出さない)
  useEffect(() => {
    const media = window.matchMedia(DESKTOP_QUERY);
    const onChange = (event: MediaQueryListEvent) => {
      if (event.matches) setDrawerOpen(false);
    };
    media.addEventListener("change", onChange);
    return () => media.removeEventListener("change", onChange);
  }, []);

  return (
    <CalendarEventOpenerContext value={calendarEventOpener}>
      <OpenKeyboardShortcutsContext value={openShortcuts}>
        {/* 狭いスマホでもはみ出さないよう、sm 未満ではボタンの間を詰め、足りなければ言語の選択欄が縮む */}
        <header className="flex h-14 shrink-0 items-center border-b border-border bg-surface/60 px-2 sm:gap-1 sm:px-3">
          {/* 2 つのボタンは CSS で出し分ける (PC はサイドバーの開閉、スマホはドロワーを開く) */}
          <Button
            type="button"
            variant="ghost"
            size="icon-lg"
            aria-label={t("メニュー")}
            aria-expanded={sidebarOpen}
            aria-controls="dashboard-sidebar"
            onClick={toggleSidebar}
            className="hidden lg:inline-flex"
          >
            <MenuIcon className="size-5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon-lg"
            aria-label={t("メニュー")}
            onClick={() => setDrawerOpen(true)}
            className="lg:hidden"
          >
            <MenuIcon className="size-5" />
          </Button>
          <Link
            href={ROUTES.dashboard}
            aria-label={t("サーバー一覧へ")}
            className="ml-1 rounded-sm outline-none focus-visible:outline-2 focus-visible:outline-offset-4 focus-visible:outline-ring sm:ml-2"
          >
            <Logo className="text-base sm:text-xl" />
          </Link>
          <NotificationCenter />
          <Button
            type="button"
            variant="ghost"
            size="icon-lg"
            aria-label={t("キーボードショートカット")}
            title={t("キーボードショートカット (?)")}
            onClick={openShortcuts}
            // 360px 未満では置く幅が無い。一覧はアカウントメニューとドロワーからも開ける
            className="hidden min-[22.5rem]:inline-flex"
          >
            <CircleHelpIcon className="size-5" />
          </Button>
          <LanguageSwitcher className="min-w-14 shrink" />
          <div>{user}</div>
        </header>
        {/* 管理コンソールから出す利用者向けのお知らせ (#502)。無ければ何も出さない */}
        <AnnouncementBanner />
        <div className="flex min-h-0 flex-1">
          <aside
            id="dashboard-sidebar"
            className={sidebarOpen ? "hidden lg:block" : "hidden"}
          >
            <div className="h-full w-64 overflow-y-auto border-r border-border bg-surface">
              <DashboardNav
                admin={admin}
                onOpenCalendarSettings={() => setCalendarSettingsOpen(true)}
                onOpenPushSettings={() => setPushSettingsOpen(true)}
                onOpenKeyboardShortcuts={openShortcuts}
              />
            </div>
          </aside>
          <div className="flex min-h-0 min-w-0 flex-1 flex-col">{children}</div>
        </div>
        <Sheet open={drawerOpen} onOpenChange={setDrawerOpen}>
          <SheetContent side="left" className="gap-0 data-[side=left]:w-64">
            <SheetHeader className="h-14 flex-row items-center border-b border-border px-4 py-0">
              <SheetTitle>
                <Logo className="text-xl" />
              </SheetTitle>
              <SheetDescription className="sr-only">
                {t("サイト内メニュー")}
              </SheetDescription>
            </SheetHeader>
            <DashboardNav
              admin={admin}
              onNavigate={() => setDrawerOpen(false)}
              onOpenCalendarSettings={() => setCalendarSettingsOpen(true)}
              onOpenPushSettings={() => setPushSettingsOpen(true)}
              onOpenKeyboardShortcuts={openShortcuts}
              className="overflow-y-auto"
            />
          </SheetContent>
        </Sheet>
        <PushSettingsDialog
          open={pushSettingsOpen}
          onOpenChange={setPushSettingsOpen}
        />
        <CalendarSettingsDialog
          open={calendarSettingsOpen}
          onOpenChange={setCalendarSettingsOpen}
        />
        <KeyboardShortcutsDialog
          open={shortcutsOpen}
          onOpenChange={setShortcutsOpen}
        />
      </OpenKeyboardShortcutsContext>
    </CalendarEventOpenerContext>
  );
}
