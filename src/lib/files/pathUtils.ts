/**
 * Normalizes any user-defined virtual folder path:
 * - Empty, undefined, null, or "/" -> "/"
 * - Trims whitespace, applies Unicode NFC normalization, eliminates duplicate
 *   and trailing slashes
 * - Guarantees a single leading slash (e.g. "Dev" -> "/Dev", "/Dev/" -> "/Dev")
 */
export function normalizeFolderPath(path: string | null | undefined): string {
  if (!path || path === "/" || path.trim() === "") return "/";
  const trimmed = path.trim().normalize("NFC");
  const segments = trimmed
    .split("/")
    .map((s) => s.trim().normalize("NFC"))
    .filter(Boolean);
  return segments.length === 0 ? "/" : `/${segments.join("/")}`;
}

/**
 * Computes the canonical virtual path for a folder entry from its parent `folderPath`
 * and `name`, collapsing trailing slashes, surrounding whitespace, and macOS NFD/NFC variants.
 */
export function normalizeFolderFullPath(
  folderPath: string | null | undefined,
  name: string | null | undefined
): string {
  const parent = normalizeFolderPath(folderPath);
  const cleanName = String(name ?? "").trim().normalize("NFC");
  if (!cleanName) return parent;
  return normalizeFolderPath(parent === "/" ? `/${cleanName}` : `${parent}/${cleanName}`);
}

export type FolderNameValidation =
  | { ok: true; name: string }
  | { ok: false; reason: "empty" | "slash" };

/**
 * Validates a user-supplied folder name: rejects blank strings and virtual path
 * separators (`/`), while preserving punctuation such as `?`, `#`, `%`, quotes, etc.
 */
export function validateFolderName(rawName: string): FolderNameValidation {
  const trimmed = String(rawName ?? "").trim().normalize("NFC");
  if (!trimmed) {
    return { ok: false, reason: "empty" };
  }
  if (trimmed.includes("/")) {
    return { ok: false, reason: "slash" };
  }
  return { ok: true, name: trimmed };
}

/**
 * Encodes each segment of a virtual folder path with `encodeURIComponent` so
 * punctuation like `?`, `#`, `%`, spaces, or `+` cannot truncate router URLs.
 * Returns `""` for root `"/"`.
 */
export function encodeFolderRoutePath(fullPath: string): string {
  const normalized = normalizeFolderPath(fullPath);
  if (normalized === "/") return "";
  return (
    "/" +
    normalized
      .slice(1)
      .split("/")
      .map((segment) => encodeURIComponent(segment))
      .join("/")
  );
}

/** Builds a safe React Router path for `/drive/folder/...` or `/drive/my-drive` for root. */
export function buildDriveFolderRoute(fullPath: string): string {
  const encoded = encodeFolderRoutePath(fullPath);
  return encoded ? `/drive/folder${encoded}` : "/drive/my-drive";
}

/** Builds a safe React Router path for `/drive/backups/folder/...` or `/drive/backups` for root. */
export function buildBackupsFolderRoute(relativePath: string): string {
  const encoded = encodeFolderRoutePath(relativePath);
  return encoded ? `/drive/backups/folder${encoded}` : "/drive/backups";
}

/** Safely decodes one URI path segment without throwing `URIError` on malformed `%`. */
export function safeDecodeURIComponent(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

