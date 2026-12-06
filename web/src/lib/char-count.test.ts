import { describe, expect, it } from "vitest";
import { charLength, firstChar } from "./char-count";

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

describe("firstChar", () => {
  it("絵文字 (サロゲートペア) で始まる名前でも片割れにせず 1 文字取る", () => {
    expect("🎮ゲーム部".slice(0, 1)).not.toBe("🎮");
    expect(firstChar("🎮ゲーム部")).toBe("🎮");
  });

  it("結合した絵文字は見た目の 1 文字として取る", () => {
    expect(firstChar("🇯🇵日本")).toBe("🇯🇵");
    expect(firstChar("👍🏽OK")).toBe("👍🏽");
    expect(firstChar("👨‍👩‍👧家族")).toBe("👨‍👩‍👧");
  });

  it("通常の文字はそのまま先頭の 1 文字", () => {
    expect(firstChar("DisCalendar")).toBe("D");
    expect(firstChar("予定")).toBe("予");
  });

  it("空文字は空文字", () => {
    expect(firstChar("")).toBe("");
  });
});
