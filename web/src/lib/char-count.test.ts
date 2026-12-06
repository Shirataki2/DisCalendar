import { describe, expect, it } from "vitest";
import { charLength } from "./char-count";

describe("charLength", () => {
  it("絵文字 (サロゲートペア) を api の chars().count() と同じく 1 文字と数える", () => {
    expect("😀".length).toBe(2);
    expect(charLength("😀")).toBe(1);
    expect(charLength("😀".repeat(17))).toBe(17);
    expect(charLength("予定😀abc")).toBe(6);
  });

  it("結合した絵文字はコードポイントの数で数える (api と同じ)", () => {
    // 🇯🇵 = 地域指示記号 2 つ、👍🏽 = 絵文字 + 肌の色
    expect(charLength("🇯🇵")).toBe(2);
    expect(charLength("👍🏽")).toBe(2);
  });

  it("空文字・undefined は 0", () => {
    expect(charLength("")).toBe(0);
    expect(charLength(undefined)).toBe(0);
  });
});
