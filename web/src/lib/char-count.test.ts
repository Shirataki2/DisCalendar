import { describe, expect, it } from "vitest";
import { charLength, clampInputChars, truncateChars } from "./char-count";

describe("charLength", () => {
  it("絵文字 (サロゲートペア) を 1 文字と数える", () => {
    expect("😀".length).toBe(2);
    expect(charLength("😀")).toBe(1);
    expect(charLength("😀".repeat(17))).toBe(17);
    expect(charLength("予定😀abc")).toBe(6);
  });

  it("空文字・undefined は 0", () => {
    expect(charLength("")).toBe(0);
    expect(charLength(undefined)).toBe(0);
  });
});

describe("truncateChars", () => {
  it("上限以内ならそのまま返す", () => {
    expect(truncateChars("abc", 3)).toBe("abc");
    expect(truncateChars("😀".repeat(32), 32)).toBe("😀".repeat(32));
  });

  it("コードポイント単位で切り詰め、サロゲートペアを途中で切らない", () => {
    expect(truncateChars("😀".repeat(33), 32)).toBe("😀".repeat(32));
    expect(truncateChars("a😀b", 2)).toBe("a😀");
  });
});

describe("clampInputChars", () => {
  const event = (value: string, isComposing: boolean) => ({
    target: { value },
    nativeEvent: Object.assign(new Event("input"), { isComposing }),
  });

  it("確定済みの入力は上限で切り詰める", () => {
    expect(clampInputChars(event("😀".repeat(81), false), 80)).toBe(
      "😀".repeat(80),
    );
  });

  it("IME 変換中は切り詰めない", () => {
    expect(clampInputChars(event("あ".repeat(81), true), 80)).toBe(
      "あ".repeat(81),
    );
  });
});
