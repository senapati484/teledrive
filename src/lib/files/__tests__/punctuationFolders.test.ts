import { describe, expect, it } from "vitest";
import { createMemoryRouter } from "react-router-dom";
import type { TeleFile } from "../../types";
import {
  buildBackupsFolderRoute,
  buildDriveFolderRoute,
  encodeFolderRoutePath,
  normalizeFolderFullPath,
  normalizeFolderPath,
  safeDecodeURIComponent,
  validateFolderName,
} from "../pathUtils";
import { folderIdForPath } from "../../storage/folderIdentity";
import {
  collapseDuplicateFolders,
  findFoldersByPath,
  reconstructMissingFolders,
} from "../../storage/metadataStore";

describe("punctuation folder routing helpers", () => {
  it("encodes ?, #, %, spaces, and quotes without losing suffix segments to query/hash in react-router", () => {
    const folder = "/Work #1/Fotos? (50% Off)!";
    const route = buildDriveFolderRoute(folder);
    expect(route).toBe("/drive/folder/Work%20%231/Fotos%3F%20(50%25%20Off)!");

    const router = createMemoryRouter(
      [
        { path: "/drive/folder/*", element: null },
        { path: "/drive/backups/folder/*", element: null },
      ],
      { initialEntries: [route] }
    );

    expect(router.state.location.search).toBe("");
    expect(router.state.location.hash).toBe("");
    const wildcard = router.state.matches[0]?.params["*"];
    expect(wildcard).toBe("Work #1/Fotos? (50% Off)!");
    expect(normalizeFolderPath(wildcard)).toBe(folder);

    const backupRoute = buildBackupsFolderRoute("/Mac (M3)/Docs? #2/100%");
    const backupRouter = createMemoryRouter(
      [{ path: "/drive/backups/folder/*", element: null }],
      { initialEntries: [backupRoute] }
    );
    expect(backupRouter.state.location.search).toBe("");
    expect(backupRouter.state.location.hash).toBe("");
    expect(backupRouter.state.matches[0]?.params["*"]).toBe(
      "Mac (M3)/Docs? #2/100%"
    );
  });

  it("safely decodes percent-encoded segments and tolerates malformed sequences without throwing URIError", () => {
    expect(safeDecodeURIComponent("100%25%20Done")).toBe("100% Done");
    expect(safeDecodeURIComponent("50%")).toBe("50%");
    expect(encodeFolderRoutePath("/")).toBe("");
  });
});

describe("validateFolderName", () => {
  it("rejects empty names and forward slashes while allowing punctuation marks", () => {
    expect(validateFolderName("")).toMatchObject({ ok: false, reason: "empty" });
    expect(validateFolderName("   ")).toMatchObject({ ok: false, reason: "empty" });
    expect(validateFolderName("Work/Docs")).toMatchObject({ ok: false, reason: "slash" });
    expect(validateFolderName("Fotos/")).toMatchObject({ ok: false, reason: "slash" });

    for (const valid of [
      "Fotos?",
      "Project #1",
      "50% Off!",
      "Work: Notes (2026)",
      "Café & Chá — São Paulo!",
      "__Draft__ **Final** `v1`",
      "Wait... What?!",
    ]) {
      expect(validateFolderName(valid)).toEqual({ ok: true, name: valid });
    }
  });
});

describe("canonical folder normalization & deduplication across punctuation and NFC/NFD", () => {
  it("treats macOS NFD and keyboard NFC accented punctuation folders as identical", () => {
    const nfc = "/Ação! (2026)";
    const nfd = "/Ac\u0327a\u0303o! (2026)";

    expect(normalizeFolderPath(nfd)).toBe(nfc);
    expect(folderIdForPath(nfd)).toBe(folderIdForPath(nfc));

    const folderNfc: TeleFile = {
      id: folderIdForPath(nfc),
      name: "Ação! (2026)",
      size: 0,
      mime: "inode/directory",
      folderPath: "/",
      messageId: 0,
      channelId: "-1001",
      uploadedAt: 1000,
    };
    const fileNfd: TeleFile = {
      id: "file-nfd",
      name: "relatorio.pdf",
      size: 512,
      mime: "application/pdf",
      folderPath: nfd,
      messageId: 42,
      channelId: "-1001",
      uploadedAt: 2000,
    };

    const { healedFiles } = reconstructMissingFolders([folderNfc, fileNfd], "-1001");
    expect(healedFiles.filter((f) => f.mime === "inode/directory")).toHaveLength(1);
    expect(findFoldersByPath(healedFiles, nfc)).toHaveLength(1);
    expect(findFoldersByPath(healedFiles, nfd)).toHaveLength(1);
  });

  it("collapses legacy trailing-slash or padded-whitespace duplicate folders instead of keeping two folders", () => {
    const legacySlashFolder: TeleFile = {
      id: "legacy-slash",
      name: "Notas/",
      size: 0,
      mime: "inode/directory",
      folderPath: "/",
      messageId: 0,
      channelId: "-1001",
      uploadedAt: 1000,
    };
    const canonicalFolder: TeleFile = {
      id: folderIdForPath("/Notas"),
      name: "Notas",
      size: 0,
      mime: "inode/directory",
      folderPath: "/",
      messageId: 0,
      channelId: "-1001",
      uploadedAt: 1001,
    };
    const childFile: TeleFile = {
      id: "doc-1",
      name: "a.txt",
      size: 10,
      mime: "text/plain",
      folderPath: "/Notas",
      messageId: 50,
      channelId: "-1001",
      uploadedAt: 1002,
    };

    expect(normalizeFolderFullPath("/", "Notas/")).toBe("/Notas");
    const collapsed = collapseDuplicateFolders([
      legacySlashFolder,
      canonicalFolder,
      childFile,
    ]);
    expect(collapsed.filter((f) => f.mime === "inode/directory")).toHaveLength(1);

    // Must not spawn a second folder on reconstructMissingFolders either
    const { healedFiles } = reconstructMissingFolders(
      [legacySlashFolder, childFile],
      "-1001"
    );
    expect(healedFiles.filter((f) => f.mime === "inode/directory")).toHaveLength(1);
  });

  it("keeps 'Fotos' and 'Fotos?' isolated so deleting one never affects the other", () => {
    const fPlain: TeleFile = {
      id: folderIdForPath("/Fotos"),
      name: "Fotos",
      size: 0,
      mime: "inode/directory",
      folderPath: "/",
      messageId: 0,
      channelId: "-1001",
      uploadedAt: 1000,
    };
    const fPunct: TeleFile = {
      id: folderIdForPath("/Fotos?"),
      name: "Fotos?",
      size: 0,
      mime: "inode/directory",
      folderPath: "/",
      messageId: 0,
      channelId: "-1001",
      uploadedAt: 1001,
    };
    const fileInPunct: TeleFile = {
      id: "img-1",
      name: "vacation.jpg",
      size: 1024,
      mime: "image/jpeg",
      folderPath: "/Fotos?",
      messageId: 80,
      channelId: "-1001",
      uploadedAt: 1002,
    };

    const { healedFiles } = reconstructMissingFolders(
      [fPlain, fPunct, fileInPunct],
      "-1001"
    );
    expect(healedFiles.filter((f) => f.mime === "inode/directory")).toHaveLength(2);
    expect(findFoldersByPath(healedFiles, "/Fotos")).toHaveLength(1);
    expect(findFoldersByPath(healedFiles, "/Fotos?")).toHaveLength(1);
  });
});
