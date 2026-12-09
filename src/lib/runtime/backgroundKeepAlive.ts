/**
 * Prevents Chromium/WebView background throttling & intensive timer clamping
 * while uploads, downloads, or backups are running. Uses two standard, zero-audio
 * browser primitives:
 *   1. An active Web Lock (`navigator.locks.request`), which signals Chromium not
 *      to freeze or intensely throttle the renderer while hidden.
 *   2. An unthrottled Dedicated Web Worker tick (`250ms` heartbeat), since Chromium
 *      exempts Dedicated Workers from hidden-page 1Hz/60s timer clamping and IPC
 *      worker messages wake the main renderer event loop cleanly.
 */

const WORKER_SCRIPT =
  "let t = null; self.onmessage = (e) => { if (e.data === 'start') { if (t) clearInterval(t); t = setInterval(() => self.postMessage(1), 250); } else if (e.data === 'stop') { if (t) { clearInterval(t); t = null; } } };";

let keepAliveActive = false;
let lockReleaseResolver: (() => void) | null = null;
let heartbeatWorker: Worker | null = null;
let workerBlobUrl: string | null = null;

function releaseWebLock(): void {
  if (lockReleaseResolver) {
    try {
      lockReleaseResolver();
    } catch {
      // ignore
    } finally {
      lockReleaseResolver = null;
    }
  }
}

function acquireWebLock(): void {
  if (lockReleaseResolver) return;
  if (
    typeof navigator === "undefined" ||
    !(navigator as any).locks ||
    typeof (navigator as any).locks.request !== "function"
  ) {
    return;
  }

  try {
    void (navigator as any).locks
      .request("teledrive_background_transfer", () => {
        if (!keepAliveActive) return Promise.resolve();
        return new Promise<void>((resolve) => {
          lockReleaseResolver = resolve;
        });
      })
      .catch(() => {
        lockReleaseResolver = null;
      });
  } catch {
    lockReleaseResolver = null;
  }
}

function startHeartbeatWorker(): void {
  if (heartbeatWorker) return;
  if (
    typeof Worker === "undefined" ||
    typeof Blob === "undefined" ||
    typeof URL === "undefined" ||
    typeof URL.createObjectURL !== "function"
  ) {
    return;
  }

  try {
    const blob = new Blob([WORKER_SCRIPT], { type: "application/javascript" });
    workerBlobUrl = URL.createObjectURL(blob);
    heartbeatWorker = new Worker(workerBlobUrl);
    heartbeatWorker.onmessage = () => {
      // Receiving lightweight worker ticks prevents Chromium renderer parking
    };
    heartbeatWorker.postMessage("start");
  } catch {
    stopHeartbeatWorker();
  }
}

function stopHeartbeatWorker(): void {
  if (heartbeatWorker) {
    try {
      heartbeatWorker.postMessage("stop");
      heartbeatWorker.terminate();
    } catch {
      // ignore
    } finally {
      heartbeatWorker = null;
    }
  }
  if (workerBlobUrl && typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
    try {
      URL.revokeObjectURL(workerBlobUrl);
    } catch {
      // ignore
    } finally {
      workerBlobUrl = null;
    }
  }
}

export function startBackgroundKeepAlive(): void {
  if (keepAliveActive) return;
  keepAliveActive = true;
  acquireWebLock();
  startHeartbeatWorker();
}

export function stopBackgroundKeepAlive(): void {
  if (!keepAliveActive && !lockReleaseResolver && !heartbeatWorker) return;
  keepAliveActive = false;
  releaseWebLock();
  stopHeartbeatWorker();
}

export function isBackgroundKeepAliveActive(): boolean {
  return keepAliveActive;
}
