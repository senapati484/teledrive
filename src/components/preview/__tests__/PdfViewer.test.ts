import { describe, expect, it } from "vitest";
import { buildSeededPageEntries, patchMeasuredPageEntry } from "../PdfViewer";
import { findRepoRoot, readRepoFile } from "../../../lib/__tests__/repoRoot";

const REPO_ROOT = findRepoRoot(import.meta.url);

describe("PdfViewer lazy page measurement", () => {
  it("seeds all pages from page 1 dimensions without measuring every page upfront", () => {
    const entries = buildSeededPageEntries(400, 612, 792);
    expect(entries).toHaveLength(400);
    expect(entries[0]).toEqual({ pageNum: 1, width: 612, height: 792 });
    expect(entries[399]).toEqual({ pageNum: 400, width: 612, height: 792 });
  });

  it("falls back to A4 dimensions when page 1 dimensions are invalid", () => {
    const entries = buildSeededPageEntries(3, Number.NaN, -10);
    expect(entries).toEqual([
      { pageNum: 1, width: 595, height: 842 },
      { pageNum: 2, width: 595, height: 842 },
      { pageNum: 3, width: 595, height: 842 },
    ]);
  });

  it("patches only pages whose measured size differs by more than 1 px", () => {
    const seeded = buildSeededPageEntries(3, 595, 842);
    // Within 1 px tolerance -> returns identical array reference (no re-render)
    expect(patchMeasuredPageEntry(seeded, 2, 595.4, 842.2)).toBe(seeded);

    // Landscape page 2 -> returns updated copy without mutating others
    const updated = patchMeasuredPageEntry(seeded, 2, 842, 595);
    expect(updated).not.toBe(seeded);
    expect(updated[0]).toEqual({ pageNum: 1, width: 595, height: 842 });
    expect(updated[1]).toEqual({ pageNum: 2, width: 842, height: 595 });
    expect(updated[2]).toEqual({ pageNum: 3, width: 595, height: 842 });

    // Out-of-range page numbers are safely ignored
    expect(patchMeasuredPageEntry(updated, 0, 100, 100)).toBe(updated);
    expect(patchMeasuredPageEntry(updated, 9, 100, 100)).toBe(updated);
  });

  it("routes Tauri PDF previews through loopback HTTP 206 streaming", () => {
    const src = readRepoFile(REPO_ROOT, "src/components/preview/FilePreviewModal.tsx");
    expect(src).toContain('startLoopbackMediaStream(file, "application/pdf")');
  });
});
