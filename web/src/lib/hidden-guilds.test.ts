import { describe, expect, test } from "vitest";
import {
  parseHiddenGuildIds,
  pruneHiddenGuildIds,
  serializeHiddenGuildIds,
} from "@/lib/hidden-guilds";

describe("parseHiddenGuildIds", () => {
  test("保存が無ければ空", () => {
    expect(parseHiddenGuildIds(null)).toEqual([]);
  });

  test("壊れた JSON や配列以外は空として扱う", () => {
    for (const raw of ["", "{", "null", "42", '"123"', '{"0":"123"}']) {
      expect(parseHiddenGuildIds(raw), raw).toEqual([]);
    }
  });

  test("配列のうち空でない文字列だけを重複なしで拾う", () => {
    expect(
      parseHiddenGuildIds(
        JSON.stringify([
          "200000000000000001",
          2,
          null,
          "",
          ["200000000000000003"],
          { id: "200000000000000004" },
          "200000000000000005",
          "200000000000000001",
        ]),
      ),
    ).toEqual(["200000000000000001", "200000000000000005"]);
  });

  test("Snowflake は文字列のまま往復する (number にしない)", () => {
    const ids = ["1152921504606846977", "200000000000000001"];
    expect(parseHiddenGuildIds(serializeHiddenGuildIds(ids))).toEqual(ids);
  });
});

describe("pruneHiddenGuildIds", () => {
  test("現在の一覧に無い ID を捨て、残りは保存の並びのまま返す", () => {
    expect(
      pruneHiddenGuildIds(
        ["200000000000000003", "200000000000000009", "200000000000000001"],
        ["200000000000000001", "200000000000000002", "200000000000000003"],
      ),
    ).toEqual(["200000000000000003", "200000000000000001"]);
  });

  test("一覧が空ならすべて捨てる", () => {
    expect(pruneHiddenGuildIds(["200000000000000001"], [])).toEqual([]);
  });
});
