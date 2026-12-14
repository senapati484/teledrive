import { afterEach, describe, expect, it, vi } from "vitest";
import type { TeleFile } from "../../types";
import { createWebdavHandler, type WebdavHandlerDeps } from "../handler";
import { LockManager } from "../locks";
import { parseBridgeRequest } from "../types";

function folderEntry(name: string, folderPath: string): TeleFile {
  return {
    id: `folder-${name}`,
    name,
    size: 0,
    mime: "inode/directory",
    folderPath,
    messageId: 0,
    channelId: "chan",
    uploadedAt: 1,
  };
}

function fileEntry(name: string, folderPath: string, overrides: Partial<TeleFile> = {}): TeleFile {
  return {
    id: `file-${name}`,
    name,
    size: 10,
    mime: "text/plain",
    folderPath,
    messageId: 5,
    channelId: "chan",
    uploadedAt: 1000,
    ...overrides,
  };
}

function conflictError(transient = false): Error {
  return Object.assign(new Error("Another device changed the drive; refreshed - retry."), {
    name: "IndexConflictError",
    code: "INDEX_CONFLICT",
    transient,
  });
}

function isConflict(err: unknown): { transient: boolean; message: string } | null {
  if (
    err instanceof Error &&
    "code" in err &&
    err.code === "INDEX_CONFLICT"
  ) {
    return {
      transient: Boolean((err as { transient?: unknown }).transient),
      message: err.message,
    };
  }
  return null;
}

function makeDeps(initial: TeleFile[]) {
  const state = {
    files: [...initial],
    deleted: [] as number[],
    tombstones: [] as number[],
    downloads: [] as { start: number; end: number; target: string }[],
    uploads: [] as Array<Record<string, unknown>>,
    cloned: [] as string[],
    saveError: null as Error | null,
    saveCalls: 0,
    idCounter: 0,
    prepareError: null as Error | null,
    prepareCalls: 0,
    clearedTombstones: [] as number[],
    indexBackoffMs: 0,
    backgroundStates: [] as TeleFile[][],
    warnings: [] as string[],
    saveDeferred: null as {
      promise: Promise<void>;
      resolve: () => void;
      reject: (err: unknown) => void;
    } | null,
  };

  const deps: WebdavHandlerDeps = {
    now: () => 5000,
    newId: () => `new-${++state.idCounter}`,
    getFiles: () => state.files,
    setFiles: (files) => {
      state.files = files;
    },
    isAuthenticated: () => true,
    isIndexReady: () => true,
    isBootstrapComplete: () => true,
    getChannelId: async () => "chan",
    saveIndex: async () => {
      state.saveCalls += 1;
      if (state.saveError) throw state.saveError;
      if (state.saveDeferred) await state.saveDeferred.promise;
    },
    saveIndexBackground: async (_channelId, files) => {
      state.saveCalls += 1;
      state.backgroundStates.push(files);
      if (state.saveError) throw state.saveError;
      if (state.saveDeferred) await state.saveDeferred.promise;
    },
    warn: (message) => {
      state.warnings.push(message);
    },
    isDeferredError: () => false,
    uploadFile: async (args) => {
      state.uploads.push(args as unknown as Record<string, unknown>);
      return { message: { id: 99 }, hash: "hash-99" };
    },
    cloneFile: async (_channelId, existing) => {
      state.cloned.push(existing.id);
      return { message: { id: 77 } };
    },
    deleteMessages: async (_channelId, ids) => {
      state.deleted.push(...ids);
    },
    downloadRange: async (_channelId, _file, start, end, target) => {
      state.downloads.push({ start, end, target });
      return end - start + 1;
    },
    encryption: () => ({
      configured: false,
      encryptNewUploads: false,
      masterKey: null,
      saltB64: null,
    }),
    checkpoint: { load: () => null, clear: () => {} },
    mimeForName: () => "text/plain",
    prepareWrite: async () => {
      state.prepareCalls += 1;
      if (state.prepareError) throw state.prepareError;
    },
    getIndexBackoffMs: () => state.indexBackoffMs,
    metadataCommitDeadlineMs: 25,
    floodWaitAbortSeconds: 10,
    describeConflict: isConflict,
    validateSize: async (size) =>
      size > 1000
        ? { ok: false, message: "File exceeds Telegram limits" }
        : { ok: true },
    reconstructMissingFolders: (files) => ({ healedFiles: files }),
    recordDeletedMessages: (_channelId, ids) => {
      state.tombstones.push(...ids);
    },
    clearDeletedMessages: (_channelId, ids) => {
      state.clearedTombstones.push(...ids);
    },
    locks: new LockManager(),
    log: () => {},
  };

  return { deps, state };
}

function request(payload: Record<string, unknown>) {
  return parseBridgeRequest(payload);
}

const baseFiles = () => [
  folderEntry("Docs", "/"),
  fileEntry("a.txt", "/Docs"),
  folderEntry("Nested", "/Docs"),
  fileEntry("b.txt", "/Docs/Nested", { messageId: 6 }),
];

afterEach(() => {
  vi.useRealTimers();
});

describe("WebDAV handler", () => {
  it("returns 503 until TeleDrive is signed in and indexed", async () => {
    const { deps } = makeDeps(baseFiles());
    deps.isAuthenticated = () => false;
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(request({ id: 1, method: "PROPFIND", path: "/" }));
    expect(response.status).toBe(503);
  });

  it("serves PROPFIND depth 0 and depth 1", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);

    const root = await handler.handle(request({ id: 1, method: "PROPFIND", path: "/", depth: "0" }));
    expect(root.status).toBe(207);
    expect(root.body).toContain("<D:href>/</D:href>");
    expect(root.body).not.toContain("Docs/</D:href>");

    const depth1 = await handler.handle(
      request({ id: 2, method: "PROPFIND", path: "/", depth: "1" })
    );
    expect(depth1.status).toBe(207);
    expect(depth1.body).toContain("<D:href>/Docs/</D:href>");
    expect(depth1.body).not.toContain("a.txt");
  });

  it("returns 404 for unknown PROPFIND targets and 400 for invalid depth", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    expect(
      (await handler.handle(request({ id: 1, method: "PROPFIND", path: "/missing" }))).status
    ).toBe(404);
    expect(
      (await handler.handle(request({ id: 2, method: "PROPFIND", path: "/", depth: "2" }))).status
    ).toBe(400);
  });

  it("serves GET ranges through the downloader and HEAD without a download", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);

    const ranged = await handler.handle(
      request({
        id: 1,
        method: "GET",
        path: "/Docs/a.txt",
        range: "bytes=2-5",
        outputPath: "C:/tmp/out.bin",
      })
    );
    expect(ranged.status).toBe(206);
    expect(ranged.bodyPath).toBe("C:/tmp/out.bin");
    expect(ranged.headers?.["Content-Range"]).toBe("bytes 2-5/10");
    expect(state.downloads).toEqual([{ start: 2, end: 5, target: "C:/tmp/out.bin" }]);

    const full = await handler.handle(
      request({
        id: 4,
        method: "GET",
        path: "/Docs/a.txt",
        outputPath: "C:/tmp/full.bin",
      })
    );
    expect(full.status).toBe(200);
    expect(full.headers?.["Content-Range"]).toBeUndefined();
    expect(state.downloads).toHaveLength(2);

    const head = await handler.handle(
      request({ id: 2, method: "HEAD", path: "/Docs/a.txt" })
    );
    expect(head.status).toBe(200);
    expect(head.headers?.["Content-Length"]).toBe("10");
    expect(state.downloads).toHaveLength(2);

    const unsatisfiable = await handler.handle(
      request({ id: 3, method: "GET", path: "/Docs/a.txt", range: "bytes=99-100" })
    );
    expect(unsatisfiable.status).toBe(416);
    expect(unsatisfiable.headers?.["Content-Range"]).toBe("bytes */10");
  });

  it("rejects GET on a collection", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(request({ id: 1, method: "GET", path: "/Docs" }));
    expect(response.status).toBe(405);
  });

  it("creates files with PUT and replaces existing names", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);

    const created = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/new.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 12,
        contentType: "text/plain",
      })
    );
    expect(created.status).toBe(201);
    expect(state.uploads).toHaveLength(1);
    expect(state.files.some((entry) => entry.name === "new.txt" && entry.folderPath === "/Docs")).toBe(
      true
    );

    const replaced = await handler.handle(
      request({
        id: 2,
        method: "PUT",
        path: "/Docs/a.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 12,
      })
    );
    expect(replaced.status).toBe(204);
    expect(state.files.filter((entry) => entry.name === "a.txt")).toHaveLength(1);
    expect(state.deleted).toContain(5);
  });

  it("maps PUT conflicts and size limits to WebDAV statuses", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);

    expect(
      (
        await handler.handle(
          request({
            id: 1,
            method: "PUT",
            path: "/Missing/x.txt",
            bodyPath: "C:/tmp/body.bin",
            contentLength: 1,
          })
        )
      ).status
    ).toBe(409);
    expect(
      (
        await handler.handle(
          request({
            id: 2,
            method: "PUT",
            path: "/Docs/empty.txt",
            bodyPath: "C:/tmp/body.bin",
            contentLength: 0,
          })
        )
      ).status
    ).toBe(507);
    expect(
      (
        await handler.handle(
          request({
            id: 3,
            method: "PUT",
            path: "/Docs/big.bin",
            bodyPath: "C:/tmp/body.bin",
            contentLength: 5000,
          })
        )
      ).status
    ).toBe(507);
    expect(
      (
        await handler.handle(
          request({
            id: 4,
            method: "PUT",
            path: "/Docs",
            bodyPath: "C:/tmp/body.bin",
            contentLength: 10,
          })
        )
      ).status
    ).toBe(409);
  });

  it("deletes the uploaded message when the catalog commit fails", async () => {
    const { deps, state } = makeDeps(baseFiles());
    state.saveError = new Error("hard failure");
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/rollback.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(500);
    expect(state.deleted).toContain(99);
    expect(state.files.some((entry) => entry.name === "rollback.txt")).toBe(false);
  });

  it("refuses plaintext writes when encryption is enabled but locked", async () => {
    const { deps } = makeDeps(baseFiles());
    deps.encryption = () => ({
      configured: true,
      encryptNewUploads: true,
      masterKey: null,
      saltB64: "salt",
    });
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/secret.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(403);
  });

  it("creates and rejects MKCOL correctly", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    expect(
      (await handler.handle(request({ id: 1, method: "MKCOL", path: "/Docs/New" }))).status
    ).toBe(201);
    expect(state.files.some((entry) => entry.name === "New" && entry.folderPath === "/Docs")).toBe(
      true
    );
    expect(
      (await handler.handle(request({ id: 2, method: "MKCOL", path: "/Docs" }))).status
    ).toBe(405);
    expect(
      (await handler.handle(request({ id: 3, method: "MKCOL", path: "/Nope/Child" }))).status
    ).toBe(409);
  });

  it("deletes collections recursively with tombstones", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(request({ id: 1, method: "DELETE", path: "/Docs" }));
    expect(response.status).toBe(204);
    expect(state.files.map((entry) => entry.name).sort()).toEqual([]);
    expect(state.tombstones.sort()).toEqual([5, 6]);
    expect(state.deleted.sort()).toEqual([5, 6]);
    expect(
      (await handler.handle(request({ id: 2, method: "DELETE", path: "/" }))).status
    ).toBe(403);
    expect(
      (await handler.handle(request({ id: 3, method: "DELETE", path: "/missing" }))).status
    ).toBe(404);
  });

  it("moves resources and honours Overwrite: F", async () => {
    const { deps, state } = makeDeps([
      ...baseFiles(),
      fileEntry("occupied.txt", "/Docs"),
    ]);
    const handler = createWebdavHandler(deps);
    const moved = await handler.handle(
      request({ id: 1, method: "MOVE", path: "/Docs/a.txt", destination: "/Docs/renamed.txt" })
    );
    expect(moved.status).toBe(201);
    expect(state.files.some((entry) => entry.name === "renamed.txt")).toBe(true);
    expect(state.files.some((entry) => entry.name === "a.txt")).toBe(false);

    const blocked = await handler.handle(
      request({
        id: 2,
        method: "MOVE",
        path: "/Docs/renamed.txt",
        destination: "/Docs/occupied.txt",
        overwrite: "F",
      })
    );
    expect(blocked.status).toBe(412);
  });

  it("copies files with clone semantics", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({ id: 1, method: "COPY", path: "/Docs/a.txt", destination: "/Docs/copy.txt" })
    );
    expect(response.status).toBe(201);
    expect(state.cloned).toEqual(["file-a.txt"]);
    const copied = state.files.find((entry) => entry.name === "copy.txt");
    expect(copied?.messageId).toBe(77);
  });

  it("enforces LOCK/UNLOCK around writes", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const locked = await handler.handle(
      request({ id: 1, method: "LOCK", path: "/Docs/a.txt", timeout: "Second-120" })
    );
    expect(locked.status).toBe(200);
    const token = locked.headers?.["Lock-Token"];
    expect(token?.startsWith("<opaquelocktoken:")).toBe(true);

    const blocked = await handler.handle(
      request({
        id: 2,
        method: "PUT",
        path: "/Docs/a.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(blocked.status).toBe(423);

    const allowed = await handler.handle(
      request({
        id: 3,
        method: "PUT",
        path: "/Docs/a.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
        ifHeader: `(${token})`,
      })
    );
    expect(allowed.status).toBe(204);
    expect(state.uploads).toHaveLength(1);

    const wrongUnlock = await handler.handle(
      request({ id: 4, method: "UNLOCK", path: "/Docs/a.txt", lockToken: "<opaquelocktoken:nope>" })
    );
    expect(wrongUnlock.status).toBe(409);

    const unlocked = await handler.handle(
      request({ id: 5, method: "UNLOCK", path: "/Docs/a.txt", lockToken: token })
    );
    expect(unlocked.status).toBe(204);
  });


  it("fails a stale PUT before uploading any bytes", async () => {
    const { deps, state } = makeDeps(baseFiles());
    state.prepareError = conflictError(false);
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/stale.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(409);
    expect(state.uploads).toHaveLength(0);
    expect(state.deleted).toHaveLength(0);
    expect(state.prepareCalls).toBe(1);
  });

  it("maps a transient pre-check failure to 503 with Retry-After", async () => {
    const { deps, state } = makeDeps(baseFiles());
    state.prepareError = conflictError(true);
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/retry.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(503);
    expect(response.headers?.["Retry-After"]).toBe("2");
    expect(state.uploads).toHaveLength(0);
  });

  it("cleans up uploaded messages on an unresolved commit conflict, then retries", async () => {
    const { deps, state } = makeDeps(baseFiles());
    state.saveError = conflictError(false);
    const handler = createWebdavHandler(deps);

    const conflicted = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/contended.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(conflicted.status).toBe(409);
    expect(state.uploads).toHaveLength(1);
    expect(state.deleted).toContain(99);
    expect(state.files.some((entry) => entry.name === "contended.txt")).toBe(false);

    state.saveError = null;
    const retried = await handler.handle(
      request({
        id: 2,
        method: "PUT",
        path: "/Docs/contended.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(retried.status).toBe(201);
    expect(state.files.some((entry) => entry.name === "contended.txt")).toBe(true);
  });

  it("acknowledges metadata immediately and persists it in the background", async () => {
    const { deps, state } = makeDeps(baseFiles());
    let resolveSave!: () => void;
    let rejectSave!: (err: unknown) => void;
    state.saveDeferred = {
      promise: new Promise<void>((resolve, reject) => {
        resolveSave = resolve;
        rejectSave = reject;
      }),
      resolve: () => resolveSave(),
      reject: (err) => rejectSave(err),
    };
    const handler = createWebdavHandler(deps);

    const [a, b, deleted] = await Promise.all([
      handler.handle(request({ id: 1, method: "MKCOL", path: "/Docs/LocalA" })),
      handler.handle(request({ id: 2, method: "MKCOL", path: "/Docs/LocalB" })),
      handler.handle(request({ id: 3, method: "DELETE", path: "/Docs/a.txt" })),
    ]);

    // Responses do not wait for Telegram.
    expect([a.status, b.status, deleted.status]).toEqual([201, 201, 204]);
    expect(state.files.some((entry) => entry.name === "LocalA")).toBe(true);
    expect(state.files.some((entry) => entry.name === "LocalB")).toBe(true);
    expect(state.files.some((entry) => entry.name === "a.txt")).toBe(false);
    expect(state.tombstones).toContain(5);
    expect(state.deleted).not.toContain(5);
    expect(state.backgroundStates.length).toBe(3);

    resolveSave();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.deleted).toContain(5);
  });

  it("keeps local metadata and warns when the background commit fails", async () => {
    const { deps, state } = makeDeps(baseFiles());
    state.saveError = new Error("permanent background failure");
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({ id: 1, method: "MKCOL", path: "/Docs/Survives" })
    );
    expect(response.status).toBe(201);
    expect(state.files.some((entry) => entry.name === "Survives")).toBe(true);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.warnings.length).toBeGreaterThan(0);
  });

  it("keeps metadata local-ack during a queue cooldown but caps PUT Retry-After", async () => {
    const { deps, state } = makeDeps(baseFiles());
    state.indexBackoffMs = 60_000;
    const handler = createWebdavHandler(deps);

    const put = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/backoff.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(put.status).toBe(503);
    expect(Number(put.headers?.["Retry-After"])).toBeLessThanOrEqual(10);
    expect(state.uploads).toHaveLength(0);
    expect(state.saveCalls).toBe(0);

    const mkcol = await handler.handle(
      request({ id: 2, method: "MKCOL", path: "/Docs/Backoff" })
    );
    expect(mkcol.status).toBe(201);
    expect(state.files.some((entry) => entry.name === "Backoff")).toBe(true);
    expect(state.backgroundStates.length).toBe(1);
  });

  it("returns 503 when a catalog commit exceeds the deadline and cleans up later", async () => {
    const { deps, state } = makeDeps(baseFiles());
    let resolveSave!: () => void;
    let rejectSave!: (err: unknown) => void;
    const promise = new Promise<void>((resolve, reject) => {
      resolveSave = resolve;
      rejectSave = reject;
    });
    state.saveDeferred = { promise, resolve: resolveSave, reject: rejectSave };
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/pending.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(503);
    expect(response.headers?.["Retry-After"]).toBe("3");
    expect(state.uploads).toHaveLength(1);
    expect(state.deleted).not.toContain(99);

    rejectSave(new Error("late hard failure"));
    await promise.catch(() => {});
    await Promise.resolve();
    await Promise.resolve();
    expect(state.deleted).toContain(99);
  });

  it("commits 8 parallel PUTs and 8 MKCOLs exactly once", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);

    const puts = await Promise.all(
      Array.from({ length: 8 }, (_, index) =>
        handler.handle(
          request({
            id: 100 + index,
            method: "PUT",
            path: `/Docs/parallel-${index}.bin`,
            bodyPath: "C:/tmp/body.bin",
            contentLength: 10,
          })
        )
      )
    );
    expect(puts.every((response) => response.status === 201)).toBe(true);
    expect(state.uploads).toHaveLength(8);

    const mkcols = await Promise.all(
      Array.from({ length: 8 }, (_, index) =>
        handler.handle(
          request({ id: 200 + index, method: "MKCOL", path: `/Docs/Coll-${index}` })
        )
      )
    );
    expect(mkcols.every((response) => response.status === 201)).toBe(true);

    for (let index = 0; index < 8; index++) {
      expect(
        state.files.filter((entry) => entry.name === `parallel-${index}.bin`)
      ).toHaveLength(1);
      expect(
        state.files.filter(
          (entry) => entry.name === `Coll-${index}` && entry.mime === "inode/directory"
        )
      ).toHaveLength(1);
    }
  });

  it("aborts a long FLOOD_WAIT with 503 + Retry-After", async () => {
    const { deps, state } = makeDeps(baseFiles());
    deps.uploadFile = async () => {
      throw Object.assign(new Error("Telegram FLOOD_WAIT_137"), {
        name: "FloodWaitAbortError",
        code: "FLOOD_WAIT_ABORT",
        floodWaitSeconds: 137,
      });
    };
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/flood.bin",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 512,
      })
    );
    expect(response.status).toBe(503);
    expect(Number(response.headers?.["Retry-After"])).toBeLessThanOrEqual(10);
    expect(state.deleted).toHaveLength(0);
    expect(state.files.some((entry) => entry.name === "flood.bin")).toBe(false);
  });

  it("returns opt-in Server-Timing phases for PUT", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/timed.bin",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
        debugTiming: true,
      })
    );
    expect(response.status).toBe(201);
    const timing = response.headers?.["Server-Timing"] ?? "";
    for (const phase of ["prepare;dur=", "upload;dur=", "commit;dur=", "total;dur="]) {
      expect(timing).toContain(phase);
    }
  });

  it("adds total Server-Timing to metadata responses when requested", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "MKCOL",
        path: "/Docs/Timed",
        debugTiming: true,
      })
    );
    expect(response.status).toBe(201);
    expect(response.headers?.["Server-Timing"]).toContain("total;dur=");
  });

  it("keeps duplicate-name MKCOL validation outside the background save", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const [a, b] = await Promise.all([
      handler.handle(request({ id: 1, method: "MKCOL", path: "/Docs/Same" })),
      handler.handle(request({ id: 2, method: "MKCOL", path: "/Docs/Same" })),
    ]);
    expect([a.status, b.status].sort()).toEqual([201, 405]);
  });

  it("acks 15 metadata operations over 10 s immediately", async () => {
    vi.useFakeTimers();
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);

    const promises: Array<Promise<{ status: number }>> = [];
    for (let index = 0; index < 15; index++) {
      promises.push(
        handler.handle(
          request({ id: 100 + index, method: "MKCOL", path: `/Docs/Burst-${index}` })
        )
      );
      await vi.advanceTimersByTimeAsync(500);
    }
    const responses = await Promise.all(promises);
    expect(responses.every((response) => response.status === 201)).toBe(true);
    expect(state.backgroundStates).toHaveLength(15);
    for (let index = 0; index < 15; index++) {
      expect(
        state.files.filter((entry) => entry.name === `Burst-${index}`)
      ).toHaveLength(1);
    }
  });

  it("acks 3 and 5 parallel MKCOL immediately", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const three = await Promise.all(
      Array.from({ length: 3 }, (_, index) =>
        handler.handle(
          request({ id: 1 + index, method: "MKCOL", path: `/Docs/Three-${index}` })
        )
      )
    );
    const five = await Promise.all(
      Array.from({ length: 5 }, (_, index) =>
        handler.handle(
          request({ id: 10 + index, method: "MKCOL", path: `/Docs/Five-${index}` })
        )
      )
    );
    expect(three.every((response) => response.status === 201)).toBe(true);
    expect(five.every((response) => response.status === 201)).toBe(true);
    expect(state.files.filter((entry) => entry.name.startsWith("Three-"))).toHaveLength(3);
    expect(state.files.filter((entry) => entry.name.startsWith("Five-"))).toHaveLength(5);
  });

  it("answers PROPPATCH with 207 containing a 403 propstat", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({ id: 1, method: "PROPPATCH", path: "/Docs/a.txt" })
    );
    expect(response.status).toBe(207);
    expect(response.body).toContain("HTTP/1.1 403 Forbidden");
    expect(response.body).toContain("<D:href>/Docs/a.txt</D:href>");
  });

  it("rejects MOVE and COPY onto an ancestor path without deleting or cloning (M1)", async () => {
    const { deps, state } = makeDeps([
      folderEntry("A", "/"),
      folderEntry("B", "/A"),
      fileEntry("f.txt", "/A/B", { messageId: 42 }),
    ]);
    const handler = createWebdavHandler(deps);

    const moveFileToAncestor = await handler.handle(
      request({ id: 1, method: "MOVE", path: "/A/B/f.txt", destination: "/A" })
    );
    expect(moveFileToAncestor.status).toBe(409);

    const moveFolderToAncestor = await handler.handle(
      request({ id: 2, method: "MOVE", path: "/A/B", destination: "/A" })
    );
    expect(moveFolderToAncestor.status).toBe(409);

    const copyToAncestor = await handler.handle(
      request({ id: 3, method: "COPY", path: "/A/B/f.txt", destination: "/A" })
    );
    expect(copyToAncestor.status).toBe(409);

    expect(state.deleted).toEqual([]);
    expect(state.cloned).toEqual([]);
    expect(state.files.map((f) => `${f.folderPath}|${f.name}`)).toEqual([
      "/|A",
      "/A|B",
      "/A/B|f.txt",
    ]);
  });

  it("copies a single file into a different folder with the destination folder and name (M2)", async () => {
    const { deps, state } = makeDeps([
      ...baseFiles(),
      folderEntry("Other", "/"),
    ]);
    const cloneCalls: Array<{ folder: string; name: string }> = [];
    const origClone = deps.cloneFile;
    deps.cloneFile = async (channelId, existing, destinationFolder, fileName) => {
      cloneCalls.push({ folder: destinationFolder, name: fileName });
      return origClone(channelId, existing, destinationFolder, fileName);
    };
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({ id: 1, method: "COPY", path: "/Docs/a.txt", destination: "/Other/copied.txt" })
    );
    expect(response.status).toBe(201);
    expect(cloneCalls).toEqual([{ folder: "/Other", name: "copied.txt" }]);
    const copied = state.files.find((entry) => entry.name === "copied.txt");
    expect(copied?.folderPath).toBe("/Other");
    expect(
      state.files.some((entry) => entry.folderPath === "/Docs" && entry.name === "copied.txt")
    ).toBe(false);
    expect(state.files.some((entry) => entry.folderPath === "/Docs" && entry.name === "a.txt")).toBe(
      true
    );
  });

  it("keeps optimistic state on deferred-commit PUT for a new file (M3/m16)", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const deferredErr = Object.assign(new Error("IndexRetryExhaustedError"), {
      name: "IndexRetryExhaustedError",
    });
    deps.isDeferredError = (err) => err === deferredErr;
    state.saveError = deferredErr;
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/deferred.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(201);
    expect(state.deleted).toEqual([]);
    expect(
      state.files.some((entry) => entry.folderPath === "/Docs" && entry.name === "deferred.txt")
    ).toBe(true);
  });

  it("does not delete old Telegram messages on PUT replace when commit is deferred (M3/m16)", async () => {
    const { deps, state } = makeDeps([
      folderEntry("Docs", "/"),
      fileEntry("target.txt", "/Docs", { messageId: 42 }),
    ]);
    const deferredErr = Object.assign(new Error("IndexRetryExhaustedError"), {
      name: "IndexRetryExhaustedError",
    });
    deps.isDeferredError = (err) => err === deferredErr;
    state.saveError = deferredErr;
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/target.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(204);
    expect(state.deleted).toEqual([]);
    const current = state.files.find(
      (entry) => entry.folderPath === "/Docs" && entry.name === "target.txt"
    );
    expect(current?.messageId).toBe(99);
  });

  it("keeps both old and new messages if a deadline-exceeded PUT later parks as deferred (M3)", async () => {
    const { deps, state } = makeDeps([
      folderEntry("Docs", "/"),
      fileEntry("target.txt", "/Docs", { messageId: 42 }),
    ]);
    const deferredErr = Object.assign(new Error("IndexRetryExhaustedError"), {
      name: "IndexRetryExhaustedError",
    });
    deps.isDeferredError = (err) => err === deferredErr;
    let rejectSave!: (err: unknown) => void;
    const promise = new Promise<void>((_resolve, reject) => {
      rejectSave = reject;
    });
    state.saveDeferred = { promise, resolve: () => {}, reject: rejectSave };
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/target.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(response.status).toBe(503);

    rejectSave(deferredErr);
    await promise.catch(() => {});
    await Promise.resolve();
    await Promise.resolve();
    expect(state.deleted).toEqual([]);
  });

  it("deletes overwritten destination messages on COPY and respects index cooldown (m7)", async () => {
    const { deps, state } = makeDeps([
      folderEntry("Docs", "/"),
      fileEntry("src.txt", "/Docs", { messageId: 10 }),
      fileEntry("dst.txt", "/Docs", { messageId: 20 }),
    ]);
    const handler = createWebdavHandler(deps);

    const response = await handler.handle(
      request({ id: 1, method: "COPY", path: "/Docs/src.txt", destination: "/Docs/dst.txt" })
    );
    expect(response.status).toBe(204);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.deleted).toContain(20);

    state.indexBackoffMs = 5_000;
    const cooled = await handler.handle(
      request({ id: 2, method: "COPY", path: "/Docs/src.txt", destination: "/Docs/cooled.txt" })
    );
    expect(cooled.status).toBe(503);
  });

  it("checks locks across the entire subtree on MOVE (m8)", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const locked = await handler.handle(
      request({ id: 1, method: "LOCK", path: "/Docs/Nested/b.txt", timeout: "Second-120" })
    );
    expect(locked.status).toBe(200);

    const blocked = await handler.handle(
      request({ id: 2, method: "MOVE", path: "/Docs", destination: "/DocsMoved" })
    );
    expect(blocked.status).toBe(423);
  });

  it("returns 404 when MOVE source equals destination for a missing path (m9)", async () => {
    const { deps } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const missing = await handler.handle(
      request({ id: 1, method: "MOVE", path: "/Docs/missing.txt", destination: "/Docs/missing.txt" })
    );
    expect(missing.status).toBe(404);

    const existing = await handler.handle(
      request({ id: 2, method: "MOVE", path: "/Docs/a.txt", destination: "/Docs/a.txt" })
    );
    expect(existing.status).toBe(204);
  });

  it("rejects MKCOL with a non-empty request body with 415 (m10)", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({ id: 1, method: "MKCOL", path: "/Docs/WithBody", contentLength: 12 })
    );
    expect(response.status).toBe(415);
    expect(state.files.some((entry) => entry.name === "WithBody")).toBe(false);
  });

  it("honours Depth: 0 on collection COPY by copying only the folder (m11)", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({ id: 1, method: "COPY", path: "/Docs", destination: "/DocsShallow", depth: "0" })
    );
    expect(response.status).toBe(201);
    expect(state.cloned).toEqual([]);
    expect(
      state.files.some((entry) => entry.folderPath === "/" && entry.name === "DocsShallow")
    ).toBe(true);
    expect(state.files.some((entry) => entry.folderPath.startsWith("/DocsShallow"))).toBe(false);
  });

  it("returns 502 if downloadRange writes fewer bytes than requested (m13)", async () => {
    const { deps } = makeDeps(baseFiles());
    deps.downloadRange = async () => 2;
    const handler = createWebdavHandler(deps);
    const response = await handler.handle(
      request({
        id: 1,
        method: "GET",
        path: "/Docs/a.txt",
        range: "bytes=0-4",
        outputPath: "C:/tmp/short.bin",
      })
    );
    expect(response.status).toBe(502);
  });

  it("splits >2GB (3GB) PUT uploads into segments, reassembles GET/Range, and deletes all parts", async () => {
    const PART_1_9_GIB = 1900 * 1024 * 1024;
    const THREE_GIB = 3 * 1024 * 1024 * 1024;
    const PART_2_SIZE = THREE_GIB - PART_1_9_GIB;
    const { deps, state } = makeDeps(baseFiles());
    deps.validateSize = async () => ({ ok: true });

    const downloadCalls: Array<{
      segments: Array<{ messageId: number; size: number }> | undefined;
      start: number;
      end: number;
    }> = [];

    deps.uploadFile = async (args) => {
      state.uploads.push({ name: args.name, size: args.size, folderPath: args.folderPath });
      return {
        message: { id: 1001 },
        hash: "split-sha256",
        segments: [
          { messageId: 1001, size: PART_1_9_GIB },
          { messageId: 1002, size: PART_2_SIZE },
        ],
      };
    };
    deps.downloadRange = async (_channelId, file, start, end) => {
      downloadCalls.push({ segments: file.segments, start, end });
      return end - start + 1;
    };

    const handler = createWebdavHandler(deps);

    // 1. PUT 3GB file -> stored with 2 segments
    const putResp = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/movie-3gb.mkv",
        bodyPath: "C:/tmp/movie-3gb.mkv",
        contentLength: THREE_GIB,
      })
    );
    expect(putResp.status).toBe(201);
    const stored = state.files.find((f) => f.name === "movie-3gb.mkv");
    expect(stored?.size).toBe(THREE_GIB);
    expect(stored?.segments).toEqual([
      { messageId: 1001, size: PART_1_9_GIB },
      { messageId: 1002, size: PART_2_SIZE },
    ]);

    // 2. HEAD reports full 3GB Content-Length
    const headResp = await handler.handle(
      request({ id: 2, method: "HEAD", path: "/Docs/movie-3gb.mkv" })
    );
    expect(headResp.status).toBe(200);
    expect(headResp.headers?.["Content-Length"]).toBe(String(THREE_GIB));

    // 3. PROPFIND reports full 3GB getcontentlength
    const propResp = await handler.handle(
      request({ id: 3, method: "PROPFIND", path: "/Docs/movie-3gb.mkv", depth: "0" })
    );
    expect(propResp.status).toBe(207);
    expect(propResp.body).toContain(`<D:getcontentlength>${THREE_GIB}</D:getcontentlength>`);

    // 4. Range GET across the 1.9GB boundary passes both segments
    const rangeStart = PART_1_9_GIB - 10;
    const rangeEnd = PART_1_9_GIB + 9;
    const rangeResp = await handler.handle(
      request({
        id: 4,
        method: "GET",
        path: "/Docs/movie-3gb.mkv",
        range: `bytes=${rangeStart}-${rangeEnd}`,
        outputPath: "C:/tmp/slice.bin",
      })
    );
    expect(rangeResp.status).toBe(206);
    expect(rangeResp.headers?.["Content-Range"]).toBe(
      `bytes ${rangeStart}-${rangeEnd}/${THREE_GIB}`
    );
    expect(downloadCalls).toHaveLength(1);
    expect(downloadCalls[0].segments).toHaveLength(2);

    // 5. Full GET streams full 3GB
    const fullResp = await handler.handle(
      request({
        id: 5,
        method: "GET",
        path: "/Docs/movie-3gb.mkv",
        outputPath: "C:/tmp/full.bin",
      })
    );
    expect(fullResp.status).toBe(200);
    expect(downloadCalls[1].start).toBe(0);
    expect(downloadCalls[1].end).toBe(THREE_GIB - 1);

    // 6. DELETE removes all segment message IDs
    const delResp = await handler.handle(
      request({ id: 6, method: "DELETE", path: "/Docs/movie-3gb.mkv" })
    );
    expect(delResp.status).toBe(204);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.deleted).toEqual(expect.arrayContaining([1001, 1002]));
  });

  it("encrypts PUT uploads and decrypts GET reads when encryption is enabled and unlocked", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const fakeKey = { type: "secret" } as CryptoKey;
    let seenUploadKey: CryptoKey | null = null;
    let seenAnonName: string | undefined;
    let seenDownloadKey: CryptoKey | null = null;

    deps.encryption = () => ({
      configured: true,
      encryptNewUploads: true,
      masterKey: fakeKey,
      saltB64: "salt-123",
    });
    deps.uploadFile = async (args) => {
      seenUploadKey = args.encryptionKey;
      seenAnonName = args.anonymizedFileName;
      return {
        message: { id: 888 },
        hash: "enc-hash",
        enc: { v: 1, s: "salt-123", plainSize: args.size },
      };
    };
    deps.downloadRange = async (_channelId, _file, start, end, _target, encryptionKey) => {
      seenDownloadKey = encryptionKey;
      return end - start + 1;
    };

    const handler = createWebdavHandler(deps);
    const putResp = await handler.handle(
      request({
        id: 1,
        method: "PUT",
        path: "/Docs/private.txt",
        bodyPath: "C:/tmp/private.txt",
        contentLength: 42,
      })
    );
    expect(putResp.status).toBe(201);
    expect(seenUploadKey).toBe(fakeKey);
    expect(seenAnonName).toMatch(/\.tde$/);

    const saved = state.files.find((f) => f.name === "private.txt");
    expect(saved?.enc).toEqual({ v: 1, s: "salt-123", plainSize: 42 });

    const getResp = await handler.handle(
      request({
        id: 2,
        method: "GET",
        path: "/Docs/private.txt",
        outputPath: "C:/tmp/out.txt",
      })
    );
    expect(getResp.status).toBe(200);
    expect(seenDownloadKey).toBe(fakeKey);
  });

  it("performs index-only MOVE and RENAME without Telegram upload/clone/delete calls", async () => {
    const splitEncFile: TeleFile = {
      id: "split-enc-id",
      name: "archive.bin",
      size: 5000,
      mime: "application/octet-stream",
      folderPath: "/Docs",
      messageId: 301,
      channelId: "chan",
      uploadedAt: 1000,
      hash: "abc-hash",
      segments: [
        { messageId: 301, size: 3000 },
        { messageId: 302, size: 2000 },
      ],
      enc: { v: 1, s: "salt", plainSize: 5000 },
      starred: false,
      trashed: false,
    };
    const { deps, state } = makeDeps([
      ...baseFiles(),
      folderEntry("Archive", "/"),
      splitEncFile,
    ]);
    const handler = createWebdavHandler(deps);

    // Same-folder RENAME succeeds without any Telegram upload/clone/delete
    const renamed = await handler.handle(
      request({
        id: 1,
        method: "RENAME",
        path: "/Docs/archive.bin",
        destination: "/Docs/archive-v2.bin",
      })
    );
    expect(renamed.status).toBe(201);

    // Cross-directory RENAME is rejected with 400
    const badRename = await handler.handle(
      request({
        id: 2,
        method: "RENAME",
        path: "/Docs/archive-v2.bin",
        destination: "/Archive/archive-v2.bin",
      })
    );
    expect(badRename.status).toBe(400);

    // Cross-folder MOVE is index-only and preserves messageId, segments, enc, hash
    const moved = await handler.handle(
      request({
        id: 3,
        method: "MOVE",
        path: "/Docs/archive-v2.bin",
        destination: "/Archive/archive-final.bin",
      })
    );
    expect(moved.status).toBe(201);
    expect(state.uploads).toHaveLength(0);
    expect(state.cloned).toHaveLength(0);
    expect(state.deleted).toHaveLength(0);

    const movedEntry = state.files.find((f) => f.id === "split-enc-id");
    expect(movedEntry?.folderPath).toBe("/Archive");
    expect(movedEntry?.name).toBe("archive-final.bin");
    expect(movedEntry?.messageId).toBe(301);
    expect(movedEntry?.segments).toEqual([
      { messageId: 301, size: 3000 },
      { messageId: 302, size: 2000 },
    ]);
    expect(movedEntry?.enc).toEqual({ v: 1, s: "salt", plainSize: 5000 });
  });

  it("keeps copy working after deleting original and avoids deleting shared messageIds", async () => {
    const { deps, state } = makeDeps(baseFiles());
    const downloadedMsgIds: number[] = [];
    deps.downloadRange = async (_channelId, file, start, end) => {
      downloadedMsgIds.push(file.messageId);
      return end - start + 1;
    };
    const handler = createWebdavHandler(deps);

    // Copy original -> clone gets messageId 77, then delete original (messageId 5)
    const copied = await handler.handle(
      request({ id: 1, method: "COPY", path: "/Docs/a.txt", destination: "/Docs/copy.txt" })
    );
    expect(copied.status).toBe(201);

    const deletedOrig = await handler.handle(
      request({ id: 2, method: "DELETE", path: "/Docs/a.txt" })
    );
    expect(deletedOrig.status).toBe(204);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.deleted).toEqual([5]);

    const getCopy = await handler.handle(
      request({ id: 3, method: "GET", path: "/Docs/copy.txt", outputPath: "C:/tmp/copy.txt" })
    );
    expect(getCopy.status).toBe(200);
    expect(downloadedMsgIds).toEqual([77]);

    // If two index entries share a messageId, deleting one must NOT delete the Telegram message
    state.deleted.length = 0;
    state.tombstones.length = 0;
    state.files.push({
      ...fileEntry("shared-b.txt", "/Docs", { id: "shared-b", messageId: 77 }),
    });
    const delShared = await handler.handle(
      request({ id: 4, method: "DELETE", path: "/Docs/copy.txt" })
    );
    expect(delShared.status).toBe(204);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.tombstones).not.toContain(77);
    expect(state.deleted).not.toContain(77);
    expect(state.files.some((f) => f.id === "shared-b")).toBe(true);

    // Deferred COPY rejection (retry exhaustion keeps created entry) must NOT delete cloned messages
    state.deleted.length = 0;
    deps.isDeferredError = () => true;
    state.saveError = new Error("retry exhausted");
    const deferredCopy = await handler.handle(
      request({ id: 5, method: "COPY", path: "/Docs/shared-b.txt", destination: "/Docs/copy-deferred.txt" })
    );
    expect(deferredCopy.status).toBe(201);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(state.deleted).toEqual([]);
    expect(state.files.some((f) => f.name === "copy-deferred.txt")).toBe(true);
  });

  it("serves repeated GETs from disk cache, rejects locked encrypted cache hits, and invalidates on PUT/MOVE/DELETE", async () => {
    const { deps } = makeDeps(baseFiles());
    const stored = new Map<string, { etag: string; len: number }>();
    const invalidated: string[] = [];
    let downloadCalls = 0;

    deps.downloadRange = async (_channelId, _file, start, end) => {
      downloadCalls += 1;
      return end - start + 1;
    };
    deps.cache = {
      lookupRange: async ({ path, etag, start, end }) => {
        const hit = stored.get(path);
        if (!hit || hit.etag !== etag) return null;
        return end - start + 1;
      },
      storeFromRange: async ({ path, etag, start, end }) => {
        stored.set(path, { etag, len: end - start + 1 });
      },
      invalidate: async (path) => {
        invalidated.push(path);
        stored.delete(path);
      },
    };

    const handler = createWebdavHandler(deps);

    // 1. First GET misses cache and downloads from Telegram
    const get1 = await handler.handle(
      request({ id: 1, method: "GET", path: "/Docs/a.txt", outputPath: "C:/tmp/out1.bin" })
    );
    expect(get1.status).toBe(200);
    expect(downloadCalls).toBe(1);
    expect(stored.has("/Docs/a.txt")).toBe(true);

    // 2. Second GET hits cache and avoids Telegram download
    const get2 = await handler.handle(
      request({ id: 2, method: "GET", path: "/Docs/a.txt", outputPath: "C:/tmp/out2.bin" })
    );
    expect(get2.status).toBe(200);
    expect(downloadCalls).toBe(1);

    // 3. MOVE invalidates both source and destination
    const moved = await handler.handle(
      request({ id: 3, method: "MOVE", path: "/Docs/a.txt", destination: "/Docs/a-moved.txt" })
    );
    expect(moved.status).toBe(201);
    expect(invalidated).toEqual(["/Docs/a.txt", "/Docs/a-moved.txt"]);
    expect(stored.has("/Docs/a.txt")).toBe(false);

    // 4. Encrypted file when vault is locked returns 403, and unlocked encrypted files bypass plaintext disk cache
    deps.getFiles().push({
      ...fileEntry("locked.txt", "/Docs", {
        id: "locked-id",
        messageId: 700,
        enc: { v: 1, s: "salt", plainSize: 100 },
      }),
    });
    stored.set("/Docs/locked.txt", { etag: "any", len: 100 });
    deps.encryption = () => ({
      configured: true,
      encryptNewUploads: true,
      masterKey: null,
      saltB64: "salt",
    });
    const lockedGet = await handler.handle(
      request({ id: 4, method: "GET", path: "/Docs/locked.txt", outputPath: "C:/tmp/locked.bin" })
    );
    expect(lockedGet.status).toBe(403);
    expect(downloadCalls).toBe(1);

    const fakeKey = { type: "secret" } as CryptoKey;
    deps.encryption = () => ({
      configured: true,
      encryptNewUploads: true,
      masterKey: fakeKey,
      saltB64: "salt",
    });
    stored.delete("/Docs/locked.txt");
    const unlockedEncGet = await handler.handle(
      request({ id: 40, method: "GET", path: "/Docs/locked.txt", outputPath: "C:/tmp/unlocked.bin" })
    );
    expect(unlockedEncGet.status).toBe(200);
    expect(downloadCalls).toBe(2);
    expect(stored.has("/Docs/locked.txt")).toBe(false);

    // 5. PUT and DELETE invalidate cache entries
    deps.encryption = () => ({
      configured: false,
      encryptNewUploads: false,
      masterKey: null,
      saltB64: null,
    });
    const putResp = await handler.handle(
      request({
        id: 5,
        method: "PUT",
        path: "/Docs/a-moved.txt",
        bodyPath: "C:/tmp/body.bin",
        contentLength: 10,
      })
    );
    expect(putResp.status).toBe(204);
    expect(invalidated).toContain("/Docs/a-moved.txt");

    const delResp = await handler.handle(
      request({ id: 6, method: "DELETE", path: "/Docs/a-moved.txt" })
    );
    expect(delResp.status).toBe(204);
    expect(invalidated.filter((p) => p === "/Docs/a-moved.txt").length).toBeGreaterThanOrEqual(3);

    // 6. COPY invalidates destination path
    const copyResp = await handler.handle(
      request({ id: 7, method: "COPY", path: "/Docs/Nested/b.txt", destination: "/Docs/copy-dest.txt" })
    );
    expect(copyResp.status).toBe(201);
    expect(invalidated).toContain("/Docs/copy-dest.txt");
  });
});
