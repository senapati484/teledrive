import type { MTProtoSender } from "telegram/network";
import { logger } from "@/lib/logger";
import * as telegramClient from "./client";
import {
  clampFloodWait,
  isTransportRetryError,
  parseFloodWaitSeconds,
  sleepWithSignal,
} from "./rateLimit";

export const MAX_UPLOAD_WORKER_CONNECTIONS = 4;
export const UPLOAD_WORKER_IDLE_DISCONNECT_MS = 60_000;

export type UploadWorkerSender = Pick<MTProtoSender, "disconnect"> & {
  _disconnected?: boolean;
};

export type UploadWorkerSenderFactory = () => Promise<UploadWorkerSender | null>;

interface WorkerSlot {
  id: number;
  isPrimary: boolean;
  sender: UploadWorkerSender | null;
  inFlight: number;
  cooldownUntilMs: number;
  broken: boolean;
}

export interface InvokePartOptions {
  /** AbortSignal used to cancel waiting during an account-wide FLOOD_WAIT cooldown. */
  signal?: AbortSignal;
  /** Optional ceiling (ms) for waiting out an all-sockets cooldown before failing fast. */
  maxCooldownWaitMs?: number;
  /** RPC timeout applied strictly AFTER any cooldown sleep finishes. */
  timeoutMs?: number;
  /** Label included in timeout errors when `timeoutMs` is set. */
  timeoutLabel?: string;
}

function makeFloodWaitAbortError(waitSec: number): Error {
  const err = new Error(
    `Telegram FLOOD_WAIT_${waitSec}: requested a ${waitSec}s cooldown`
  ) as Error & { code: string; floodSeconds: number; floodWaitSeconds: number };
  err.name = "FloodWaitAbortError";
  err.code = "FLOOD_WAIT_ABORT";
  err.floodSeconds = waitSec;
  err.floodWaitSeconds = waitSec;
  return err;
}

function withRpcTimeout<T>(promise: Promise<T>, timeoutMs: number | undefined, label: string): Promise<T> {
  if (!timeoutMs || timeoutMs <= 0) return promise;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeoutPromise = new Promise<never>((_, reject) => {
    timer = setTimeout(() => {
      reject(new Error(`${label} timed out after ${Math.round(timeoutMs / 1000)}s`));
    }, timeoutMs);
  });
  return Promise.race([promise, timeoutPromise]).finally(() => {
    if (timer !== undefined) clearTimeout(timer);
  });
}

/** Records a FLOOD_WAIT on the shared primary MTProto connection. */
export function recordPrimaryFloodWait(floodSeconds: number): void {
  if (!Number.isFinite(floodSeconds) || floodSeconds <= 0) return;
  primaryCooldownUntilMs = Math.max(
    primaryCooldownUntilMs,
    Date.now() + clampFloodWait(floodSeconds) * 1000
  );
}

/**
 * Waits abortably until the primary connection's FLOOD_WAIT cooldown expires.
 * Fails fast with `FLOOD_WAIT_ABORT` when remaining wait exceeds `maxCooldownWaitMs`.
 */
export async function waitForPrimaryCooldown(options?: Pick<InvokePartOptions, "signal" | "maxCooldownWaitMs">): Promise<void> {
  const waitMs = Math.max(0, primaryCooldownUntilMs - Date.now());
  if (waitMs <= 0) return;
  if (options?.maxCooldownWaitMs !== undefined && waitMs > options.maxCooldownWaitMs) {
    throw makeFloodWaitAbortError(Math.max(1, Math.ceil(waitMs / 1000)));
  }
  await sleepWithSignal(waitMs, options?.signal);
}

export interface UploadWorkerPoolHandle {
  /** Dispatches an upload chunk RPC across the least-loaded healthy MTProto connection. */
  invokePart: <T>(
    primaryClient: any,
    request: any,
    options?: InvokePartOptions
  ) => Promise<T>;
  /** Number of currently healthy connections (including primary). */
  healthyConnectionCount: () => number;
  /** Releases this upload's hold on the pool; idle extra workers disconnect automatically. */
  release: () => void;
}

let nextWorkerId = 1;
let extraWorkers: WorkerSlot[] = [];
let activeUsers = 0;
let idleDisconnectTimer: ReturnType<typeof setTimeout> | null = null;
let spawnPromise: Promise<void> | null = null;
let roundRobinCursor = 0;
let primaryInFlight = 0;
let primaryCooldownUntilMs = 0;
let poolGeneration = 0;

let senderFactoryOverride: UploadWorkerSenderFactory | null = null;
let idleDisconnectMsOverride: number | null = null;
let teardownRegistered = false;

function registerTeardownOnce(): void {
  if (teardownRegistered) return;
  try {
    const fn = (telegramClient as Record<string, unknown>).registerClientTeardownListener;
    if (typeof fn === "function") {
      (fn as (cb: () => void) => () => void)(teardownUploadWorkerPool);
      teardownRegistered = true;
    }
  } catch {
    // Mocked `./client` modules in unit tests may omit teardown hooks.
  }
}

function clearIdleTimer(): void {
  if (idleDisconnectTimer) {
    clearTimeout(idleDisconnectTimer);
    idleDisconnectTimer = null;
  }
}

function getDefaultSenderFactory(): UploadWorkerSenderFactory | null {
  if (senderFactoryOverride) return senderFactoryOverride;
  try {
    const fn = (telegramClient as Record<string, unknown>).createUploadWorkerSender;
    return typeof fn === "function" ? (fn as UploadWorkerSenderFactory) : null;
  } catch {
    return null;
  }
}

function disconnectSlot(slot: WorkerSlot): void {
  const sender = slot.sender;
  slot.sender = null;
  slot.broken = true;
  if (sender && typeof sender.disconnect === "function") {
    void sender.disconnect().catch(() => {});
  }
}

function pruneBrokenWorkers(): void {
  extraWorkers = extraWorkers.filter((slot) => {
    const alive = !slot.broken && slot.sender !== null && !slot.sender._disconnected;
    if (!alive) disconnectSlot(slot);
    return alive;
  });
}

/**
 * Tears down every extra MTProto worker connection immediately and clears any
 * pending idle disconnect timer.
 */
export function teardownUploadWorkerPool(): void {
  clearIdleTimer();
  poolGeneration++;
  const toClose = extraWorkers;
  extraWorkers = [];
  primaryInFlight = 0;
  primaryCooldownUntilMs = 0;
  roundRobinCursor = 0;
  spawnPromise = null;
  for (const slot of toClose) {
    disconnectSlot(slot);
  }
}

/** Test-only hook for injecting fake worker senders and timers. */
export function __configureUploadWorkerPoolForTests(options: {
  senderFactory?: UploadWorkerSenderFactory | null;
  idleDisconnectMs?: number | null;
}): void {
  teardownUploadWorkerPool();
  activeUsers = 0;
  senderFactoryOverride = options.senderFactory ?? null;
  idleDisconnectMsOverride = options.idleDisconnectMs ?? null;
}

function scheduleIdleDisconnect(): void {
  clearIdleTimer();
  if (activeUsers > 0 || extraWorkers.length === 0) return;
  const waitMs = idleDisconnectMsOverride ?? UPLOAD_WORKER_IDLE_DISCONNECT_MS;
  idleDisconnectTimer = setTimeout(() => {
    idleDisconnectTimer = null;
    if (activeUsers === 0) {
      teardownUploadWorkerPool();
    }
  }, waitMs);
}

async function ensureWorkerConnections(targetTotal: number): Promise<void> {
  const clampedTarget = Math.max(
    1,
    Math.min(MAX_UPLOAD_WORKER_CONNECTIONS, Math.round(targetTotal))
  );
  const desiredExtras = clampedTarget - 1;
  if (desiredExtras <= 0) return;

  pruneBrokenWorkers();
  if (extraWorkers.length >= desiredExtras) return;

  const factory = getDefaultSenderFactory();
  if (!factory) return;
  registerTeardownOnce();

  if (spawnPromise) {
    await spawnPromise;
    pruneBrokenWorkers();
    if (extraWorkers.length >= desiredExtras) return;
  }

  const missing = desiredExtras - extraWorkers.length;
  const gen = poolGeneration;
  spawnPromise = (async () => {
    const results = await Promise.allSettled(
      Array.from({ length: missing }, () => factory())
    );
    if (gen !== poolGeneration) {
      // Pool was torn down (logout / account switch) while handshakes were in flight.
      for (const res of results) {
        if (res.status === "fulfilled" && res.value && typeof res.value.disconnect === "function") {
          void res.value.disconnect().catch(() => {});
        }
      }
      return;
    }
    for (const res of results) {
      if (res.status === "fulfilled" && res.value) {
        extraWorkers.push({
          id: nextWorkerId++,
          isPrimary: false,
          sender: res.value,
          inFlight: 0,
          cooldownUntilMs: 0,
          broken: false,
        });
      }
    }
    if (missing > 0) {
      logger.info(
        `[uploadWorkerPool] Active MTProto upload connections: ${extraWorkers.length + 1}/${clampedTarget}`
      );
    }
    if (activeUsers === 0) {
      scheduleIdleDisconnect();
    }
  })().finally(() => {
    if (gen === poolGeneration) {
      spawnPromise = null;
    }
  });

  await spawnPromise;
}

function selectSlotWithCooldown(
  nowMs: number,
  allowExtras: boolean
): { slot: WorkerSlot; waitMs: number } {
  pruneBrokenWorkers();
  const primarySlot: WorkerSlot = {
    id: 0,
    isPrimary: true,
    sender: null,
    inFlight: primaryInFlight,
    cooldownUntilMs: primaryCooldownUntilMs,
    broken: false,
  };

  const candidates: WorkerSlot[] = allowExtras
    ? [primarySlot, ...extraWorkers]
    : [primarySlot];

  const ready = candidates.filter((c) => nowMs >= c.cooldownUntilMs);
  let waitMs = 0;
  let pool: WorkerSlot[];
  if (ready.length > 0) {
    pool = ready;
  } else {
    // Every connection is in FLOOD_WAIT cooldown. Pick the one that unlocks
    // soonest and report the wait so callers pause instead of hammering Telegram.
    let earliest = candidates[0].cooldownUntilMs;
    for (let i = 1; i < candidates.length; i++) {
      if (candidates[i].cooldownUntilMs < earliest) {
        earliest = candidates[i].cooldownUntilMs;
      }
    }
    waitMs = Math.max(0, earliest - nowMs);
    pool = candidates.filter((c) => c.cooldownUntilMs === earliest);
  }

  if (pool.length === 1) return { slot: pool[0], waitMs };

  // Start at round-robin offset so ties spread chunks evenly across sockets.
  const start = roundRobinCursor % pool.length;
  roundRobinCursor = (roundRobinCursor + 1) % 1_000_000;

  let best = pool[start];
  for (let offset = 1; offset < pool.length; offset++) {
    const candidate = pool[(start + offset) % pool.length];
    if (candidate.inFlight < best.inFlight) {
      best = candidate;
    }
  }
  return { slot: best, waitMs };
}

export interface AcquireUploadWorkerPoolOptions {
  /**
   * When true, returns immediately so chunk 0 starts on the already-connected
   * primary client while extra worker sockets warm up in the background.
   */
  nonBlocking?: boolean;
}

/**
 * Acquires a reference-counted handle to the shared MTProto upload worker pool.
 * Safe to call when running under mocked unit test clients that only implement
 * `client.invoke()` (falls back transparently to the primary client).
 */
export async function acquireUploadWorkerPool(
  targetTotalConnections: number,
  options?: AcquireUploadWorkerPoolOptions
): Promise<UploadWorkerPoolHandle> {
  clearIdleTimer();
  activeUsers++;
  const allowExtras = targetTotalConnections > 1;
  if (allowExtras) {
    const warmup = ensureWorkerConnections(targetTotalConnections).catch((err) => {
      logger.warn("[uploadWorkerPool] Extra worker init failed; using primary:", err);
    });
    if (options?.nonBlocking) {
      void warmup;
    } else {
      await warmup;
    }
  }

  let released = false;

  const invokePart = async <T>(
    primaryClient: any,
    request: any,
    options?: InvokePartOptions
  ): Promise<T> => {
    const canUseExtras =
      allowExtras && typeof primaryClient?.invokeWithSender === "function";
    let selection = selectSlotWithCooldown(Date.now(), canUseExtras);

    while (selection.waitMs > 0) {
      if (
        options?.maxCooldownWaitMs !== undefined &&
        selection.waitMs > options.maxCooldownWaitMs
      ) {
        throw makeFloodWaitAbortError(Math.max(1, Math.ceil(selection.waitMs / 1000)));
      }
      await sleepWithSignal(selection.waitMs, options?.signal);
      selection = selectSlotWithCooldown(Date.now(), canUseExtras);
    }

    const slot = selection.slot;
    const timeoutLabel = options?.timeoutLabel ?? "uploadPart";

    if (slot.isPrimary || !slot.sender) {
      primaryInFlight++;
      try {
        return (await withRpcTimeout(
          primaryClient.invoke(request),
          options?.timeoutMs,
          timeoutLabel
        )) as T;
      } catch (err) {
        const floodSec = parseFloodWaitSeconds(err);
        if (floodSec !== null) {
          recordPrimaryFloodWait(floodSec);
        }
        throw err;
      } finally {
        primaryInFlight = Math.max(0, primaryInFlight - 1);
      }
    }

    slot.inFlight++;
    try {
      return (await withRpcTimeout(
        primaryClient.invokeWithSender(request, slot.sender),
        options?.timeoutMs,
        timeoutLabel
      )) as T;
    } catch (err) {
      const floodSec = parseFloodWaitSeconds(err);
      if (floodSec !== null) {
        slot.cooldownUntilMs = Math.max(
          slot.cooldownUntilMs,
          Date.now() + clampFloodWait(floodSec) * 1000
        );
      } else if (isTransportRetryError(err)) {
        logger.warn(
          `[uploadWorkerPool] Worker #${slot.id} hit transport error; retiring socket.`
        );
        disconnectSlot(slot);
        pruneBrokenWorkers();
      }
      throw err;
    } finally {
      slot.inFlight = Math.max(0, slot.inFlight - 1);
    }
  };

  const release = () => {
    if (released) return;
    released = true;
    activeUsers = Math.max(0, activeUsers - 1);
    scheduleIdleDisconnect();
  };

  const healthyConnectionCount = () => {
    pruneBrokenWorkers();
    return 1 + (allowExtras ? extraWorkers.length : 0);
  };

  return { invokePart, healthyConnectionCount, release };
}
