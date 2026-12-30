import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  __configureUploadWorkerPoolForTests,
  acquireUploadWorkerPool,
  recordPrimaryFloodWait,
  teardownUploadWorkerPool,
  waitForPrimaryCooldown,
  type UploadWorkerSender,
} from "../uploadWorkerPool";

function makeFakeSender(id: string) {
  return {
    id,
    _disconnected: false,
    disconnect: vi.fn(async function (this: { _disconnected: boolean }) {
      this._disconnected = true;
    }),
  } as UploadWorkerSender & { id: string };
}

beforeEach(() => {
  vi.useRealTimers();
  __configureUploadWorkerPoolForTests({ senderFactory: null, idleDisconnectMs: null });
});

afterEach(() => {
  teardownUploadWorkerPool();
  vi.useRealTimers();
});

describe("uploadWorkerPool (#4b)", () => {
  it("stays on the primary client when target connections is 1", async () => {
    const factory = vi.fn(async () => makeFakeSender("extra"));
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const primaryInvoke = vi.fn(async () => true);
    const primaryInvokeWithSender = vi.fn(async () => true);
    const client = { invoke: primaryInvoke, invokeWithSender: primaryInvokeWithSender };

    const pool = await acquireUploadWorkerPool(1);
    expect(factory).not.toHaveBeenCalled();
    expect(pool.healthyConnectionCount()).toBe(1);

    await pool.invokePart(client, { filePart: 0 });
    await pool.invokePart(client, { filePart: 1 });
    expect(primaryInvoke).toHaveBeenCalledTimes(2);
    expect(primaryInvokeWithSender).not.toHaveBeenCalled();
    pool.release();
  });

  it("distributes upload chunks across primary and extra MTProto worker senders", async () => {
    const workers = [makeFakeSender("w1"), makeFakeSender("w2"), makeFakeSender("w3")];
    let idx = 0;
    const factory = vi.fn(async () => workers[idx++]);
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const seenTargets: string[] = [];
    const client = {
      invoke: vi.fn(async (req: any) => {
        seenTargets.push(`primary:${req.filePart}`);
        return true;
      }),
      invokeWithSender: vi.fn(async (req: any, sender: any) => {
        seenTargets.push(`${sender.id}:${req.filePart}`);
        return true;
      }),
    };

    const pool = await acquireUploadWorkerPool(4);
    expect(factory).toHaveBeenCalledTimes(3);
    expect(pool.healthyConnectionCount()).toBe(4);

    await Promise.all([
      pool.invokePart(client, { filePart: 0 }),
      pool.invokePart(client, { filePart: 1 }),
      pool.invokePart(client, { filePart: 2 }),
      pool.invokePart(client, { filePart: 3 }),
    ]);

    const usedConnections = new Set(seenTargets.map((entry) => entry.split(":")[0]));
    expect(usedConnections).toEqual(new Set(["primary", "w1", "w2", "w3"]));
    pool.release();
  });

  it("falls back cleanly to primary when extra workers fail to connect", async () => {
    const factory = vi.fn(async () => null);
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const client = {
      invoke: vi.fn(async () => true),
      invokeWithSender: vi.fn(async () => true),
    };

    const pool = await acquireUploadWorkerPool(3);
    expect(pool.healthyConnectionCount()).toBe(1);
    await pool.invokePart(client, { filePart: 0 });
    expect(client.invoke).toHaveBeenCalledTimes(1);
    expect(client.invokeWithSender).not.toHaveBeenCalled();
    pool.release();
  });

  it("retires a worker socket that throws a transport error and steers future chunks elsewhere", async () => {
    const badWorker = makeFakeSender("bad");
    const factory = vi.fn(async () => badWorker);
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const client = {
      invoke: vi.fn(async () => "primary-ok"),
      invokeWithSender: vi.fn(async () => {
        throw new Error("socket disconnected");
      }),
    };

    const pool = await acquireUploadWorkerPool(2);
    expect(pool.healthyConnectionCount()).toBe(2);

    // Exhaust until badWorker is picked once
    let sawError = false;
    for (let i = 0; i < 4; i++) {
      try {
        await pool.invokePart(client, { filePart: i });
      } catch {
        sawError = true;
        break;
      }
    }
    expect(sawError).toBe(true);
    expect(badWorker.disconnect).toHaveBeenCalledTimes(1);
    expect(pool.healthyConnectionCount()).toBe(1);

    const res = await pool.invokePart(client, { filePart: 99 });
    expect(res).toBe("primary-ok");
    pool.release();
  });

  it("steers subsequent chunks away from a worker in FLOOD_WAIT cooldown", async () => {
    const floodWorker = makeFakeSender("flood");
    const factory = vi.fn(async () => floodWorker);
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const client = {
      invoke: vi.fn(async () => "primary-ok"),
      invokeWithSender: vi.fn(async () => {
        throw new Error("FLOOD_WAIT_30");
      }),
    };

    const pool = await acquireUploadWorkerPool(2);
    let flooded = false;
    for (let i = 0; i < 4; i++) {
      try {
        await pool.invokePart(client, { filePart: i });
      } catch {
        flooded = true;
        break;
      }
    }
    expect(flooded).toBe(true);
    const invokeCountAfterFlood = client.invokeWithSender.mock.calls.length;

    // During cooldown, traffic stays on primary instead of hitting the flooded worker.
    await pool.invokePart(client, { filePart: 10 });
    await pool.invokePart(client, { filePart: 11 });
    expect(client.invokeWithSender).toHaveBeenCalledTimes(invokeCountAfterFlood);
    pool.release();
  });

  it("disconnects idle extra workers after the idle timeout", async () => {
    vi.useFakeTimers();
    const worker = makeFakeSender("idle-w1");
    const factory = vi.fn(async () => worker);
    __configureUploadWorkerPoolForTests({
      senderFactory: factory,
      idleDisconnectMs: 5_000,
    });

    const pool = await acquireUploadWorkerPool(2);
    expect(pool.healthyConnectionCount()).toBe(2);
    pool.release();

    await vi.advanceTimersByTimeAsync(4_999);
    expect(worker.disconnect).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(2);
    expect(worker.disconnect).toHaveBeenCalledTimes(1);
  });

  it("falls back to client.invoke when invokeWithSender is absent (mock compatibility)", async () => {
    const worker = makeFakeSender("unused");
    const factory = vi.fn(async () => worker);
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const client = { invoke: vi.fn(async () => "mock-ok") };
    const pool = await acquireUploadWorkerPool(2);
    expect(await pool.invokePart(client, { filePart: 0 })).toBe("mock-ok");
    expect(client.invoke).toHaveBeenCalledTimes(1);
    pool.release();
  });

  it("returns immediately in nonBlocking mode and picks up extra workers once connected", async () => {
    let resolveWorker!: (s: UploadWorkerSender) => void;
    const extraWorker = makeFakeSender("delayed-w1");
    const factory = vi.fn(
      () =>
        new Promise<UploadWorkerSender>((resolve) => {
          resolveWorker = resolve;
        })
    );
    __configureUploadWorkerPoolForTests({ senderFactory: factory });

    const client = {
      invoke: vi.fn(async () => "primary"),
      invokeWithSender: vi.fn(async () => "worker"),
    };

    const pool = await acquireUploadWorkerPool(2, { nonBlocking: true });
    expect(pool.healthyConnectionCount()).toBe(1);
    expect(await pool.invokePart(client, { filePart: 0 })).toBe("primary");
    expect(client.invoke).toHaveBeenCalledTimes(1);

    resolveWorker(extraWorker);
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();

    expect(pool.healthyConnectionCount()).toBe(2);
    pool.release();
  });

  it("waits out cooldown when all connections are rate-limited instead of hammering", async () => {
    vi.useFakeTimers();
    const client = {
      invoke: vi
        .fn()
        .mockRejectedValueOnce(new Error("FLOOD_WAIT_10"))
        .mockResolvedValueOnce("recovered"),
    };

    const pool = await acquireUploadWorkerPool(1);
    await expect(pool.invokePart(client, { filePart: 0 })).rejects.toThrow("FLOOD_WAIT_10");
    expect(client.invoke).toHaveBeenCalledTimes(1);

    let resolved = false;
    const second = pool.invokePart(client, { filePart: 1 }).then((v) => {
      resolved = true;
      return v;
    });

    await vi.advanceTimersByTimeAsync(9_000);
    expect(resolved).toBe(false);
    expect(client.invoke).toHaveBeenCalledTimes(1);

    await vi.advanceTimersByTimeAsync(1_500);
    expect(await second).toBe("recovered");
    expect(client.invoke).toHaveBeenCalledTimes(2);
    pool.release();
  });

  it("fails fast with FLOOD_WAIT_ABORT when cooldown exceeds maxCooldownWaitMs", async () => {
    const client = {
      invoke: vi.fn().mockRejectedValueOnce(new Error("FLOOD_WAIT_60")),
    };

    const pool = await acquireUploadWorkerPool(1);
    await expect(pool.invokePart(client, { filePart: 0 })).rejects.toThrow("FLOOD_WAIT_60");

    await expect(
      pool.invokePart(client, { filePart: 1 }, { maxCooldownWaitMs: 5_000 })
    ).rejects.toMatchObject({
      name: "FloodWaitAbortError",
      code: "FLOOD_WAIT_ABORT",
    });
    expect(client.invoke).toHaveBeenCalledTimes(1);
    pool.release();
  });

  it("aborts cooldown wait immediately when signal fires", async () => {
    vi.useFakeTimers();
    const client = {
      invoke: vi.fn().mockRejectedValueOnce(new Error("FLOOD_WAIT_60")),
    };
    const pool = await acquireUploadWorkerPool(1);
    await expect(pool.invokePart(client, { filePart: 0 })).rejects.toThrow("FLOOD_WAIT_60");

    const controller = new AbortController();
    const pending = pool.invokePart(client, { filePart: 1 }, { signal: controller.signal });
    controller.abort(new Error("cancelled"));
    await expect(pending).rejects.toThrow("cancelled");
    expect(client.invoke).toHaveBeenCalledTimes(1);
    pool.release();
  });

  it("does not expire timeoutMs while waiting out a FLOOD_WAIT cooldown", async () => {
    vi.useFakeTimers();
    const client = {
      invoke: vi
        .fn()
        .mockRejectedValueOnce(new Error("FLOOD_WAIT_90"))
        .mockResolvedValueOnce("ok-after-cooldown"),
    };

    const pool = await acquireUploadWorkerPool(1);
    await expect(pool.invokePart(client, { filePart: 0 })).rejects.toThrow("FLOOD_WAIT_90");

    const promise = pool.invokePart(
      client,
      { filePart: 1 },
      { timeoutMs: 60_000, timeoutLabel: "SaveBigFilePart(1/2)" }
    );

    // Advance past timeoutMs (60s) while still inside the 90s cooldown: must NOT time out.
    await vi.advanceTimersByTimeAsync(70_000);
    expect(client.invoke).toHaveBeenCalledTimes(1);

    // Advance past the remaining 20s cooldown: RPC now executes and succeeds.
    await vi.advanceTimersByTimeAsync(25_000);
    expect(await promise).toBe("ok-after-cooldown");
    expect(client.invoke).toHaveBeenCalledTimes(2);
    pool.release();
  });

  it("shares primary cooldown gate across single-socket callers", async () => {
    vi.useFakeTimers();
    recordPrimaryFloodWait(25);

    await expect(
      waitForPrimaryCooldown({ maxCooldownWaitMs: 5_000 })
    ).rejects.toMatchObject({
      name: "FloodWaitAbortError",
      code: "FLOOD_WAIT_ABORT",
      floodWaitSeconds: 25,
    });

    let done = false;
    const waitPromise = waitForPrimaryCooldown().then(() => {
      done = true;
    });
    await vi.advanceTimersByTimeAsync(24_000);
    expect(done).toBe(false);
    await vi.advanceTimersByTimeAsync(1_500);
    await waitPromise;
    expect(done).toBe(true);
  });
});
