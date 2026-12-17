import type { Metadata } from "next";
import { AdminAnnouncements } from "@/components/admin-announcements";

export const metadata: Metadata = {
  title: "お知らせ | 管理コンソール",
};

/**
 * 利用者向けのお知らせ (#502)。ダッシュボードと LP の上部にバナーで出すお知らせを作成・編集・終了・削除する。
 * 操作の後にその場で一覧を更新したいので、取得と書き込みはクライアント側 (TanStack Query) で行う
 */
export default function AdminAnnouncementsPage() {
  return (
    <main className="flex-1 overflow-y-auto p-8">
      <div className="mb-6">
        <h1 className="text-xl font-bold">お知らせ</h1>
        <p className="mt-1 text-sm text-neutral-400">
          ダッシュボードと LP
          の上部にバナーで表示します。メンテナンスの事前告知や障害の案内に使います。
          閉じた記録は利用者のブラウザに残り、同じお知らせは二度と表示されません
          (編集時に「閉じた人にももう一度表示する」を選んだときを除く)。
          作成・編集・終了・削除は監査ログに記録されます。
        </p>
      </div>
      <AdminAnnouncements />
    </main>
  );
}
