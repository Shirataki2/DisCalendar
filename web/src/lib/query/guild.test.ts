import { expect, test } from "vitest";
import type { MyPermissions } from "@/lib/api/types";
import {
  createEntry,
  editableGuilds,
  summarizeJoinedPermissions,
} from "./guild";

function permissions(can_edit_events: boolean): MyPermissions {
  return {
    user_id: "100000000000000001",
    permissions: "1024",
    administrator: false,
    manage_guild: false,
    manage_messages: false,
    manage_roles: false,
    can_manage_server: false,
    can_edit_events,
    create_events: false,
    bot_create_events: false,
  };
}

const guilds = [
  { id: "200000000000000001", name: "編集できる" },
  { id: "200000000000000002", name: "編集できない" },
  { id: "200000000000000003", name: "確認中" },
  { id: "200000000000000004", name: "失敗" },
];

test("取得できていない・失敗したサーバーの権限は、未取得として閲覧のみに倒す", () => {
  const editable = permissions(true);
  const summary = summarizeJoinedPermissions([
    { data: editable, isError: false, isPending: false },
    { data: permissions(false), isError: false, isPending: false },
    { data: undefined, isError: false, isPending: true },
    // 取り直しに失敗したときは、直前に成功した「編集できる」が残っていても使わない
    { data: editable, isError: true, isPending: false },
  ]);
  expect(summary.permissions).toEqual([
    editable,
    permissions(false),
    undefined,
    undefined,
  ]);
  expect(summary.isChecking).toBe(true);
  expect(editableGuilds(guilds, summary.permissions)).toEqual([guilds[0]]);
});

test("すべての結果が出たら確認中ではなくなる (失敗も結果に数える)", () => {
  const summary = summarizeJoinedPermissions([
    { data: permissions(false), isError: false, isPending: false },
    { data: undefined, isError: true, isPending: false },
  ]);
  expect(summary.isChecking).toBe(false);
});

test("作成できるサーバーは一覧の並びのまま返す", () => {
  expect(
    editableGuilds(guilds, [
      permissions(true),
      permissions(false),
      permissions(true),
      undefined,
    ]),
  ).toEqual([guilds[0], guilds[2]]);
  expect(editableGuilds(guilds, [])).toEqual([]);
});

test("作成の導線は、作成できるサーバーが分かった時点で出し、1 つも無ければ出さない", () => {
  // 一部のサーバーが確認中・失敗でも、分かった分から作成できる
  expect(createEntry(1, true)).toBe("available");
  expect(createEntry(2, false)).toBe("available");
  // まだ 1 つも分からない間は確認中
  expect(createEntry(0, true)).toBe("checking");
  // すべて編集できない (または取得に失敗した) なら導線を出さない
  expect(createEntry(0, false)).toBe("unavailable");
});
