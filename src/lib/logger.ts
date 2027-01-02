/**
 * Lightweight environment-aware logger.
 *
 * In production builds (`import.meta.env.PROD`), `debug`, `log`, `info`, and
 * `warn` are silenced to keep the runtime console clean and avoid unnecessary
 * string formatting/IPC overhead. `error` is always forwarded so crash
 * diagnostics remain visible.
 */

function isDevEnv(): boolean {
  return Boolean(import.meta.env?.DEV);
}

function redactArg(arg: unknown): unknown {
  if (typeof arg === "string") {
    return arg
      .replace(/((?:session|apiHash|api_hash|password|secret|token|e2eeKey)\s*[:=]\s*["']?)[^\s"',&]+/gi, "$1[REDACTED]")
      .replace(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, "Bearer [REDACTED]")
      .replace(/\+\d[\d\-().]{7,16}\d/g, "[REDACTED_PHONE]")
      .replace(/\b[A-Za-z0-9+/=_-]{80,}\b/g, "[REDACTED_TOKEN]");
  }
  if (arg instanceof Error) {
    return `${arg.name}: ${redactArg(arg.message)}`;
  }
  return arg;
}

/* eslint-disable no-console */
export const logger = {
  /** Debug-level output — silenced in production. */
  debug(...args: unknown[]): void {
    if (isDevEnv()) {
      console.debug(...args);
    }
  },
  /** Info-level output — silenced in production. */
  log(...args: unknown[]): void {
    if (isDevEnv()) {
      console.log(...args);
    }
  },
  /** Info-level alias — silenced in production. */
  info(...args: unknown[]): void {
    if (isDevEnv()) {
      console.info(...args);
    }
  },
  /** Warning — silenced in production. */
  warn(...args: unknown[]): void {
    if (isDevEnv()) {
      console.warn(...args);
    }
  },
  /** Error — always forwarded with lightweight secret redaction for crash diagnostics. */
  error(...args: unknown[]): void {
    console.error(...args.map(redactArg));
  },
};
/* eslint-enable no-console */
