import { describe, expect, it } from "vitest";
import {
  computeFixedRange,
  computeGridColumns,
  computeOffsetRange,
} from "../useVirtualWindow";

describe("useVirtualWindow pure math", () => {
  it("computes fixed uniform-row windows and spacers accurately", () => {
    const empty = computeFixedRange(0, 800, 0, 50, 4);
    expect(empty).toEqual({ start: 0, end: 0, topSpacer: 0, bottomSpacer: 0 });

    const top = computeFixedRange(0, 500, 1000, 50, 4);
    expect(top.start).toBe(0);
    expect(top.end).toBe(14); // 10 visible + 4 overscan
    expect(top.topSpacer).toBe(0);
    expect(top.bottomSpacer).toBe((1000 - 14) * 50);

    const mid = computeFixedRange(2500, 500, 1000, 50, 4);
    expect(mid.start).toBe(46); // 50 - 4
    expect(mid.end).toBe(64); // 50 + 10 + 4
    expect(mid.topSpacer).toBe(46 * 50);
    expect(mid.bottomSpacer).toBe((1000 - 64) * 50);
  });

  it("computes variable-height offset windows via binary search", () => {
    const heights = [40, 200, 200, 40, 200, 200];
    const offsets: number[] = [];
    let y = 0;
    for (const h of heights) {
      offsets.push(y);
      y += h;
    }

    const r = computeOffsetRange(250, 250, offsets, heights, y, 0);
    expect(r.start).toBe(2); // row 2 covers 240..440
    expect(r.end).toBe(5); // rows 2, 3, 4 cover 240..680 (bottomY = 500)
    expect(r.topSpacer).toBe(240);
    expect(r.bottomSpacer).toBe(200);
  });

  it("computes CSS auto-fill grid columns identically", () => {
    expect(computeGridColumns(200, 210, 14)).toBe(1);
    expect(computeGridColumns(434, 210, 14)).toBe(2);
    expect(computeGridColumns(1000, 210, 14)).toBe(4);
    expect(computeGridColumns(0, 210, 14)).toBe(2);
  });
});
