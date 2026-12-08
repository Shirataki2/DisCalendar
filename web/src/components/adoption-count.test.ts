import { describe, expect, it } from "vitest";
import { easeOutCubic } from "./adoption-count";

describe("easeOutCubic", () => {
  it("始点と終点はそのまま、範囲外は丸める", () => {
    expect(easeOutCubic(0)).toBe(0);
    expect(easeOutCubic(1)).toBe(1);
    expect(easeOutCubic(-0.5)).toBe(0);
    expect(easeOutCubic(1.5)).toBe(1);
  });

  it("前半で速く進む", () => {
    expect(easeOutCubic(0.5)).toBeCloseTo(0.875);
  });
});
