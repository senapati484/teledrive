import { logger } from "@/lib/logger";
import {
  getActiveNativeCredentials,
  registerClientTeardownListener,
} from "../telegram/sessionState";
import {
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  listenNativeRemoteUpdates,
  startNativeRealtimeSync,
} from "../telegram/nativeBackend";
import { canonicalChannelId, rawChannelId } from "../telegram/peerId";
import { runSyncTickOnce } from "./remoteSync";
import { useUIStore } from "@/stores/uiStore";

const EVENT_DEBOUNCE_MS = 1_200;
const MIN_TICK_GAP_MS = 2_500;

interface RealtimeState {
  channelId: string | null;
  targetRawId: string | null;
  client: any | null;
  handler: ((update: unknown) => void) | null;
  eventBuilder: any | null;
  teardownUnsub: (() => void) | null;
  nativeUnlisten: (() => void) | null;
  debounceTimer: ReturnType<typeof setTimeout> | null;
  generation: number;
  lastTickAt: number;
  inFlight: boolean;
  pendingFollowUp: boolean;
}

const state: RealtimeState = {
  channelId: null,
  targetRawId: null,
  client: null,
  handler: null,
  eventBuilder: null,
  teardownUnsub: null,
  nativeUnlisten: null,
  debounceTimer: null,
  generation: 0,
  lastTickAt: 0,
  inFlight: false,
  pendingFollowUp: false,
};

function toIdString(value: unknown): string | null {
  if (value === null || value === undefined) return null;
  const text = String(value).trim();
  return /^\d+$/.test(text) ? text : null;
}

/**
 * Extracts the raw positive channel ID if `update` represents a change in a
 * channel's messages (new message, edited message, deleted messages, or gap).
 */
export function extractChannelIdFromUpdate(update: unknown): string | null {
  if (!update || typeof update !== "object") return null;
  const rec = update as {
    className?: string;
    channelId?: unknown;
    message?: { peerId?: { channelId?: unknown } };
  };
  const cls = rec.className;
  if (
    cls === "UpdateNewChannelMessage" ||
    cls === "UpdateEditChannelMessage"
  ) {
    return toIdString(rec.message?.peerId?.channelId);
  }
  if (
    cls === "UpdateDeleteChannelMessages" ||
    cls === "UpdateChannelTooLong"
  ) {
    return toIdString(rec.channelId);
  }
  return null;
}

function scheduleRealtimeTick(): void {
  if (!state.channelId) return;
  if (useUIStore.getState().syncIntervalMs <= 0) return;

  if (state.debounceTimer) {
    clearTimeout(state.debounceTimer);
  }
  const sinceLast = Date.now() - state.lastTickAt;
  const delay = Math.max(EVENT_DEBOUNCE_MS, MIN_TICK_GAP_MS - sinceLast);
  state.debounceTimer = setTimeout(() => {
    state.debounceTimer = null;
    void flushRealtimeTick();
  }, delay);
}

async function flushRealtimeTick(): Promise<void> {
  const channelId = state.channelId;
  if (!channelId) return;
  if (state.inFlight) {
    state.pendingFollowUp = true;
    return;
  }
  state.inFlight = true;
  state.pendingFollowUp = false;
  state.lastTickAt = Date.now();
  try {
    await runSyncTickOnce(channelId);
  } catch (err) {
    logger.debug("[realtimeSync] event tick failed:", err);
  } finally {
    state.inFlight = false;
    if (state.pendingFollowUp && state.channelId === channelId) {
      state.pendingFollowUp = false;
      scheduleRealtimeTick();
    }
  }
}

export function stopRealtimeChannelSync(): void {
  if (state.debounceTimer) {
    clearTimeout(state.debounceTimer);
    state.debounceTimer = null;
  }
  if (state.client && state.handler && state.eventBuilder) {
    try {
      state.client.removeEventHandler(state.handler, state.eventBuilder);
    } catch {
      /* client may already be disconnected */
    }
  }
  if (state.teardownUnsub) {
    state.teardownUnsub();
    state.teardownUnsub = null;
  }
  if (state.nativeUnlisten) {
    state.nativeUnlisten();
    state.nativeUnlisten = null;
  }
  state.channelId = null;
  state.targetRawId = null;
  state.client = null;
  state.handler = null;
  state.eventBuilder = null;
  state.pendingFollowUp = false;
}

/**
 * Subscribes to MTProto channel updates (`NewMessage`, `EditMessage`, deletes,
 * and `UpdateChannelTooLong`) for the bound storage channel and triggers a
 * debounced `runSyncTickOnce`. Polling and wake sync stay active as fallbacks
 * for dropped mobile sockets.
 */
export function startRealtimeChannelSync(channelId: string): void {
  if (!channelId) return;
  const canonical = canonicalChannelId(channelId);
  const rawId = rawChannelId(canonical);
  if (!rawId) return;

  if (state.channelId === canonical && (state.client || state.nativeUnlisten)) {
    return;
  }

  stopRealtimeChannelSync();
  const gen = ++state.generation;

  // Pure native Rust mode: never attach a GramJS handler on the same auth_key.
  if (getMtprotoBackendMode() === "rust") {
    state.channelId = canonical;
    state.targetRawId = rawId;
    state.teardownUnsub = registerClientTeardownListener(() => {
      stopRealtimeChannelSync();
    });
    void (async () => {
      if (!(await isNativeMtprotoAvailable())) return;
      const creds = getActiveNativeCredentials();
      if (!creds || state.generation !== gen || state.channelId !== canonical) return;
      try {
        const unlisten = await listenNativeRemoteUpdates((delta) => {
          if (state.generation === gen && delta.channelId === state.targetRawId) {
            scheduleRealtimeTick();
          }
        });
        if (state.generation !== gen || state.channelId !== canonical) {
          unlisten();
          return;
        }
        state.nativeUnlisten = unlisten;
        await startNativeRealtimeSync(creds);
      } catch (err) {
        logger.debug("[realtimeSync] native Rust update pump unavailable:", err);
      }
    })();
    return;
  }

  state.channelId = canonical;
  state.targetRawId = rawId;
  state.teardownUnsub = registerClientTeardownListener(() => {
    stopRealtimeChannelSync();
  });

  void (async () => {
    try {
      const [{ getClient }, { Api }, { Raw }] = await Promise.all([
        import("../telegram/client"),
        import("telegram"),
        import("telegram/events"),
      ]);
      if (state.generation !== gen || state.channelId !== canonical) return;
      let client: any;
      try {
        client = getClient();
      } catch {
        stopRealtimeChannelSync();
        return;
      }
      if (
        !client ||
        typeof client.addEventHandler !== "function" ||
        typeof client.removeEventHandler !== "function"
      ) {
        stopRealtimeChannelSync();
        return;
      }
      state.client = client;
      const eventBuilder = new Raw({
        types: [
          Api.UpdateNewChannelMessage,
          Api.UpdateEditChannelMessage,
          Api.UpdateDeleteChannelMessages,
          Api.UpdateChannelTooLong,
        ],
      });
      const handler = (update: unknown) => {
        const updatedRawId = extractChannelIdFromUpdate(update);
        if (!updatedRawId || updatedRawId !== state.targetRawId) return;
        scheduleRealtimeTick();
      };
      client.addEventHandler(handler, eventBuilder);
      state.handler = handler;
      state.eventBuilder = eventBuilder;
    } catch (err) {
      logger.warn("[realtimeSync] failed to attach MTProto listener:", err);
    }
  })();
}
