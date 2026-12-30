import { describe, expect, it } from "vitest";
import {
  clampGalleryColumns,
  resolvePinchColumnStep,
} from "../usePinchGridZoom";

describe("usePinchGridZoom helpers", () => {
  it("clamps column counts strictly within 1..4", () => {
    expect(clampGalleryColumns(0)).toBe(1);
    expect(clampGalleryColumns(-3)).toBe(1);
    expect(clampGalleryColumns(1)).toBe(1);
    expect(clampGalleryColumns(2)).toBe(2);
    expect(clampGalleryColumns(3)).toBe(3);
    expect(clampGalleryColumns(4)).toBe(4);
    expect(clampGalleryColumns(8)).toBe(4);
  });

  it("steps columns down (larger photos) when spreading fingers past threshold", () => {
    expect(resolvePinchColumnStep(3, 1.25)).toBe(2);
    expect(resolvePinchColumnStep(2, 1.3)).toBe(1);
    expect(resolvePinchColumnStep(4, 1.4)).toBe(3);
    expect(resolvePinchColumnStep(1, 1.5)).toBeNull();
  });

  it("steps columns up (more photos) when pinching fingers past threshold", () => {
    expect(resolvePinchColumnStep(1, 0.75)).toBe(2);
    expect(resolvePinchColumnStep(2, 0.7)).toBe(3);
    expect(resolvePinchColumnStep(3, 0.65)).toBe(4);
    expect(resolvePinchColumnStep(4, 0.5)).toBeNull();
  });

  it("ignores subtle jitter inside the hysteresis deadzone", () => {
    expect(resolvePinchColumnStep(3, 1.0)).toBeNull();
    expect(resolvePinchColumnStep(3, 1.15)).toBeNull();
    expect(resolvePinchColumnStep(3, 0.85)).toBeNull();
    expect(resolvePinchColumnStep(3, NaN)).toBeNull();
    expect(resolvePinchColumnStep(3, 0)).toBeNull();
  });
});
