import { describe, expect, it } from "vitest";
import {
  buildConflictFilename,
  EchoSuppressionRegistry,
  isIgnoredSyncEntry,
  normalizeRelativeSyncPath,
} from "../syncFolder";

describe("normalizeRelativeSyncPath", () => {
  it("normalizes POSIX paths inside the sync root", () => {
    expect(
      normalizeRelativeSyncPath("/Users/alex/TeleDrive", "/Users/alex/TeleDrive/docs/report.pdf")
    ).toBe("docs/report.pdf");
    expect(
      normalizeRelativeSyncPath("/Users/alex/TeleDrive/", "/Users/alex/TeleDrive/photo.jpg")
    ).toBe("photo.jpg");
  });

  it("handles Windows paths case-insensitively", () => {
    expect(
      normalizeRelativeSyncPath(
        "C:\\Users\\Alex\\TeleDrive",
        "c:\\users\\alex\\teledrive\\Work\\notes.txt"
      )
    ).toBe("Work/notes.txt");
    expect(
      normalizeRelativeSyncPath(
        "\\\\?\\C:\\Users\\Alex\\TeleDrive",
        "C:\\Users\\Alex\\TeleDrive\\docs\\a.pdf"
      )
    ).toBe("docs/a.pdf");
    expect(
      normalizeRelativeSyncPath(
        "C:\\Users\\Alex\\TeleDrive",
        "\\\\?\\C:\\Users\\Alex\\TeleDrive\\docs\\b.pdf"
      )
    ).toBe("docs/b.pdf");
  });

  it("rejects sibling prefix collisions, root itself, and traversal segments", () => {
    expect(
      normalizeRelativeSyncPath("/Users/alex/TeleDrive", "/Users/alex/TeleDrive2/secret.txt")
    ).toBeNull();
    expect(
      normalizeRelativeSyncPath("/Users/alex/TeleDrive", "/Users/alex/TeleDrive")
    ).toBeNull();
    expect(
      normalizeRelativeSyncPath("/Users/alex/TeleDrive", "/Users/alex/TeleDrive/../etc/passwd")
    ).toBeNull();
    expect(
      normalizeRelativeSyncPath("/Users/alex/TeleDrive", "/tmp/other/file.txt")
    ).toBeNull();
  });
});

describe("isIgnoredSyncEntry", () => {
  it("ignores OS junk, temp downloads, and internal folders", () => {
    expect(isIgnoredSyncEntry(".DS_Store")).toBe(true);
    expect(isIgnoredSyncEntry("Photos/.DS_Store")).toBe(true);
    expect(isIgnoredSyncEntry("Photos/._IMG_001.jpg")).toBe(true);
    expect(isIgnoredSyncEntry("Thumbs.db")).toBe(true);
    expect(isIgnoredSyncEntry("desktop.ini")).toBe(true);
    expect(isIgnoredSyncEntry("movie.mp4.part")).toBe(true);
    expect(isIgnoredSyncEntry("archive.zip.crdownload")).toBe(true);
    expect(isIgnoredSyncEntry("file.teledrive-tmp")).toBe(true);
    expect(isIgnoredSyncEntry(".teledrive-trash/2026-12-30/report.pdf")).toBe(true);
    expect(isIgnoredSyncEntry(".git/config")).toBe(true);
  });

  it("allows normal user files", () => {
    expect(isIgnoredSyncEntry("report.pdf")).toBe(false);
    expect(isIgnoredSyncEntry("Photos/IMG_001.heic")).toBe(false);
    expect(isIgnoredSyncEntry(".env.example")).toBe(false);
  });
});

describe("buildConflictFilename", () => {
  const fixedDate = new Date("2026-12-30T10:00:00Z");

  it("inserts the conflict stamp before the last extension", () => {
    expect(buildConflictFilename("report.pdf", fixedDate)).toBe(
      "report (conflict 2026-12-30).pdf"
    );
    expect(buildConflictFilename("backup.tar.gz", fixedDate)).toBe(
      "backup.tar (conflict 2026-12-30).gz"
    );
  });

  it("appends the conflict stamp for extensionless files and dotfiles", () => {
    expect(buildConflictFilename("README", fixedDate)).toBe(
      "README (conflict 2026-12-30)"
    );
    expect(buildConflictFilename(".gitignore", fixedDate)).toBe(
      ".gitignore (conflict 2026-12-30)"
    );
  });
});

describe("EchoSuppressionRegistry", () => {
  it("suppresses matching paths within the TTL and expires afterward", () => {
    const reg = new EchoSuppressionRegistry(5000);
    reg.markWritten("docs/notes.md", 128, 1000);

    expect(reg.shouldSuppress("docs/notes.md", 128, 3000)).toBe(true);
    expect(reg.shouldSuppress("docs/other.md", 128, 3000)).toBe(false);
    expect(reg.shouldSuppress("docs/notes.md", 128, 7000)).toBe(false);
  });

  it("stops suppressing if the file size changed after the app write", () => {
    const reg = new EchoSuppressionRegistry(5000);
    reg.markWritten("docs/notes.md", 128, 1000);

    expect(reg.shouldSuppress("docs/notes.md", 256, 2000)).toBe(false);
  });

  it("normalizes leading slashes and backslashes", () => {
    const reg = new EchoSuppressionRegistry(5000);
    reg.markWritten("\\docs\\notes.md", undefined, 1000);

    expect(reg.shouldSuppress("docs/notes.md", undefined, 2000)).toBe(true);
  });
});
