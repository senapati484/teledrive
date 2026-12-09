import { describe, expect, it } from "vitest";
import {
  formatFileSize,
  formatShortDate,
  formatFullDate,
  compareNames,
  computeNextRenderLimit,
  shouldExpandRenderLimitOnScroll,
  shouldExpandRenderLimitForViewport,
  resolveScrollableContainer,
  computeInitialRenderLimitForScroll,
  shouldAttachPaginationObservers,
} from "../FileBrowser";

describe("Dynamic Loading & High-Performance Helpers", () => {
  describe("formatFileSize", () => {
    it("handles zero, negative, and non-numeric inputs gracefully", () => {
      expect(formatFileSize(0)).toBe("—");
      expect(formatFileSize(-100)).toBe("—");
      expect(formatFileSize(null)).toBe("—");
      expect(formatFileSize(undefined)).toBe("—");
      expect(formatFileSize(NaN)).toBe("—");
    });

    it("formats raw bytes up to 1023 B without decimals", () => {
      expect(formatFileSize(1)).toBe("1 B");
      expect(formatFileSize(512)).toBe("512 B");
      expect(formatFileSize(1023)).toBe("1023 B");
    });

    it("formats KB, MB, GB, TB boundaries with clean decimals", () => {
      expect(formatFileSize(1024)).toBe("1.00 KB");
      expect(formatFileSize(1024 * 1024)).toBe("1.00 MB");
      expect(formatFileSize(5.5 * 1024 * 1024)).toBe("5.50 MB");
      expect(formatFileSize(1024 * 1024 * 1024)).toBe("1.00 GB");
      expect(formatFileSize(2.25 * 1024 * 1024 * 1024)).toBe("2.25 GB");
      expect(formatFileSize(1024 * 1024 * 1024 * 1024)).toBe("1.00 TB");
    });
  });

  describe("Cached Date Formatting", () => {
    const fixedTimestamp = 1715000000000; // May 6, 2024

    it("formats short dates cleanly with cached Intl instance", () => {
      const formatted = formatShortDate(fixedTimestamp, "en-US");
      expect(formatted).toMatch(/May\s+6/);
    });

    it("formats full dates cleanly with cached Intl instance", () => {
      const formatted = formatFullDate(fixedTimestamp, "en-US");
      expect(formatted).toMatch(/5\/6\/2024|2024/);
    });
  });

  describe("compareNames natural sorting", () => {
    it("sorts numbers naturally (e.g. file2 before file10)", () => {
      const names = ["file10.txt", "file2.txt", "file1.txt"];
      names.sort(compareNames);
      expect(names).toEqual(["file1.txt", "file2.txt", "file10.txt"]);
    });

    it("returns 0 for identical strings", () => {
      expect(compareNames("report.pdf", "report.pdf")).toBe(0);
    });

    it("sorts case-sensitively or case-insensitively with base sensitivity", () => {
      expect(compareNames("apple", "banana")).toBeLessThan(0);
      expect(compareNames("banana", "apple")).toBeGreaterThan(0);
    });
  });

  describe("Grid Batch Alignment Verification", () => {
    it("ensures batch size 72 is cleanly divisible by all responsive Tailwind grid column counts", () => {
      const responsiveColCounts = [2, 3, 4, 6, 8];
      const BATCH_SIZE = 72;

      for (const cols of responsiveColCounts) {
        expect(BATCH_SIZE % cols).toBe(0);
      }
    });
  });

  describe("Progressive Scroll & Outer Container Pagination (#198)", () => {
    it("advances render limit across all 306 items without stopping at the initial 72-item batch", () => {
      let limit = 72;
      const seen = [limit];
      while (limit < 306) {
        limit = computeNextRenderLimit(limit, 72, 306);
        seen.push(limit);
      }
      expect(seen).toEqual([72, 144, 216, 288, 306]);
      expect(computeNextRenderLimit(306, 72, 306)).toBe(306);
    });

    it("detects when scroll metrics or viewport sentinel should expand remaining items", () => {
      expect(
        shouldExpandRenderLimitOnScroll(
          { scrollTop: 1500, clientHeight: 800, scrollHeight: 2800 },
          650,
          72,
          306
        )
      ).toBe(true);

      expect(
        shouldExpandRenderLimitOnScroll(
          { scrollTop: 100, clientHeight: 800, scrollHeight: 2800 },
          650,
          72,
          306
        )
      ).toBe(false);

      expect(shouldExpandRenderLimitForViewport(1100, 900, 650, 72, 306)).toBe(true);
      expect(shouldExpandRenderLimitForViewport(2000, 900, 650, 72, 306)).toBe(false);
      expect(shouldExpandRenderLimitForViewport(100, 900, 650, 306, 306)).toBe(false);
    });

    it("resolves outer DriveLayout <main> when inner container expands to content height", () => {
      const outerMain = {
        tagName: "MAIN",
        clientHeight: 820,
        scrollHeight: 4200,
        parentElement: null,
        overflowY: "auto",
      };
      const wrapperOutlet = {
        tagName: "DIV",
        clientHeight: 4200,
        scrollHeight: 4200,
        parentElement: outerMain,
        overflowY: "visible",
      };
      const innerContainer = {
        tagName: "DIV",
        clientHeight: 4200,
        scrollHeight: 4200,
        parentElement: wrapperOutlet,
        overflowY: "auto",
      };

      const resolved = resolveScrollableContainer(innerContainer as any, (el: any) => ({
        overflowY: el.overflowY,
      }));
      expect(resolved).toBe(outerMain);

      // And keeps innerContainer when innerContainer itself genuinely overflows
      const selfScrollingInner = {
        tagName: "DIV",
        clientHeight: 700,
        scrollHeight: 4200,
        parentElement: wrapperOutlet,
        overflowY: "auto",
      };
      const selfResolved = resolveScrollableContainer(
        selfScrollingInner as any,
        (el: any) => ({ overflowY: el.overflowY })
      );
      expect(selfResolved).toBe(selfScrollingInner);
    });

    it("expands initial render limit when restoring a deep scroll offset", () => {
      expect(computeInitialRenderLimitForScroll(0, 72, 306)).toBe(72);
      expect(computeInitialRenderLimitForScroll(6000, 72, 306)).toBeGreaterThan(72);
      expect(computeInitialRenderLimitForScroll(999999, 72, 306)).toBe(306);
    });

    it("ignores intermediate overflow-x:hidden wrappers with tiny subpixel deltas in favor of <main> (#211)", () => {
      const outerMain = {
        tagName: "MAIN",
        clientHeight: 820,
        scrollHeight: 4200,
        parentElement: null,
        overflowY: "auto",
      };
      const fileBrowserRoot = {
        tagName: "DIV",
        clientHeight: 4200,
        scrollHeight: 4202,
        parentElement: outerMain,
        // CSS turns overflow-x:hidden + overflow-y:visible into computed overflow-y:auto
        overflowY: "auto",
      };
      const innerContainer = {
        tagName: "DIV",
        clientHeight: 4200,
        scrollHeight: 4200,
        parentElement: fileBrowserRoot,
        overflowY: "auto",
      };

      const resolved = resolveScrollableContainer(innerContainer as any, (el: any) => ({
        overflowY: el.overflowY,
      }));
      expect(resolved).toBe(outerMain);
    });

    it("defers pagination observer attachment until loading and bootstrap complete (#211)", () => {
      expect(shouldAttachPaginationObservers(72, 306, true, false)).toBe(false);
      expect(shouldAttachPaginationObservers(72, 306, false, false)).toBe(false);
      expect(shouldAttachPaginationObservers(72, 306, true, true)).toBe(false);
      expect(shouldAttachPaginationObservers(72, 306, false, true)).toBe(true);
      expect(shouldAttachPaginationObservers(306, 306, false, true)).toBe(false);
    });
  });
});
