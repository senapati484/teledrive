/**
 * Device backup — source-folder configuration.
 *
 * The user's backup configuration is a list of absolute local paths plus a
 * list of exclude globs. The walker (walker.ts) consumes this shape and
 * produces a flat file list filtered against the excludes.
 *
 * Excludes are simple glob patterns matched against the path RELATIVE to
 * the source folder root, using forward-slash separators regardless of
 * platform (we normalize before matching). Examples:
 *
 *   `node_modules`         → matches a top-level `node_modules` directory
 *                            anywhere in the tree
 *   `*.tmp`                → matches any file ending in `.tmp`
 *   `build/`               → matches a `build/` directory at any depth
 *   `<globstar>/.DS_Store` → matches the macOS metadata file anywhere
 *
 * We deliberately support a SMALL subset of glob syntax to keep the matcher
 * dependency-free: `` `*` `` (any chars except `/`), `` `**` `` (any chars
 * including `/`), and `` `?` `` (any single char). Anything more exotic
 * (regex-style classes, alternation `{a,b}`) is not supported — power
 * users can refine their folder picks instead.
 */

/** Shape returned by `GET /api/user/me` for backup configuration. */
export interface BackupSourceFolders {
  paths: string[];
  excludes: string[];
}

/** Result of matching a relative path against the user's exclude patterns. */
export interface ExcludeMatch {
  /** True if any exclude pattern matched this relative path. */
  matches: boolean;
  /** The pattern that matched (for logging/diagnostics). Undefined on no-match. */
  pattern?: string;
}

/**
 * Normalize a relative path to forward-slash form so cross-platform glob
 * matching works. Strips a leading `./`, collapses `//` to `/`, strips
 * trailing `/` on directory patterns.
 */
export function normalizeRelativePath(p: string): string {
  return p.replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/{2,}/g, "/").replace(/\/$/, "");
}

/**
 * Compile an exclude glob into a RegExp. Returns null if the pattern is
 * invalid (defensive — should never happen since the backend validates
 * lengths and the syntax is small).
 *
 * Supports:
 *   - `*`         → any run of non-slash chars
 *   - `**`        → any run of chars (including `/`)
 *   - `?`         → any single non-slash char
 *   - everything else is a literal (regex-escaped)
 */
export function globToRegex(pattern: string): RegExp | null {
  if (!pattern) return null;
  const normalized = normalizeRelativePath(pattern);
  let regex = "^";
  for (let i = 0; i < normalized.length; i++) {
    const c = normalized[i];
    if (c === "*" && normalized[i + 1] === "*") {
      regex += ".*";
      i++;
      // Eat an optional trailing `/` so `**\/` matches a directory boundary
      // cleanly. `**/foo` matches `foo` at any depth including root.
      if (normalized[i + 1] === "/") i++;
    } else if (c === "*") {
      regex += "[^/]*";
    } else if (c === "?") {
      regex += "[^/]";
    } else if (/[.+^$(){}|[\]\\]/.test(c)) {
      regex += "\\" + c;
    } else {
      regex += c;
    }
  }
  regex += "$";
  try {
    return new RegExp(regex);
  } catch {
    return null;
  }
}

export const DEFAULT_EXCLUDES = [
  ".git",
  ".git/**",
  "**/.git",
  "**/.git/**",
  ".DS_Store",
  "**/.DS_Store",
  "._*",
  "**/._*",
  "node_modules",
  "node_modules/**",
  "**/node_modules",
  "**/node_modules/**",
  "Thumbs.db",
  "**/Thumbs.db",
  "desktop.ini",
  "**/desktop.ini",
  "ehthumbs.db",
  "**/ehthumbs.db",
  ".directory",
  "**/.directory",
  "*.tmp",
  "**/*.tmp",
  "*.bak",
  "**/*.bak",
  "*~",
  "**/*~",
];

/**
 * Test whether a single relative path matches any of the user's exclude
 * patterns or default system excludes. Used by the walker to skip files/directories.
 *
 * @param relPath  Path relative to the source-folder root, with forward slashes.
 *                 Example: `node_modules/foo/index.js` or `Documents/report.pdf`.
 * @param excludes The user's exclude patterns (compiled lazily on first use).
 */
export function pathMatchesExclude(
  relPath: string,
  excludes: string[],
): ExcludeMatch {
  const normalized = normalizeRelativePath(relPath);
  const allPatterns = [...DEFAULT_EXCLUDES, ...(excludes || [])];
  for (const pattern of allPatterns) {
    const re = globToRegex(pattern);
    if (re && re.test(normalized)) {
      return { matches: true, pattern };
    }
  }
  return { matches: false };
}

/**
 * Test whether a directory path (used as the walker descends) should be
 * skipped entirely. Same logic as pathMatchesExclude but intended for
 * directory boundaries — a slightly different call site makes intent
 * clearer in the walker.
 */
export const MAX_BACKUP_FOLDERS = 10;
export const MAX_BACKUP_EXCLUDES = 30;

export type BackupFileFilter = "all" | "media" | "documents";

export interface BackupRules {
  fileFilter: BackupFileFilter;
  wifiOnly: boolean;
  chargingOnly: boolean;
}

export const DEFAULT_BACKUP_RULES: BackupRules = {
  fileFilter: "all",
  wifiOnly: false,
  chargingOnly: false,
};

const MEDIA_EXTENSIONS = new Set([
  "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "avif", "bmp", "tif", "tiff",
  "raw", "dng", "cr2", "nef", "arw", "svg", "mp4", "mkv", "mov", "avi", "webm",
  "m4v", "3gp", "3g2", "mts", "m2ts", "wmv", "flv", "mpg", "mpeg",
]);

const DOCUMENT_EXTENSIONS = new Set([
  "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt", "ods", "odp",
  "rtf", "txt", "md", "csv", "tsv", "json", "xml", "yaml", "yml", "epub",
  "zip", "rar", "7z", "tar", "gz",
]);

function fileExtension(relPath: string): string {
  const normalized = normalizeRelativePath(relPath);
  const slash = normalized.lastIndexOf("/");
  const base = slash >= 0 ? normalized.slice(slash + 1) : normalized;
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(dot + 1).toLowerCase() : "";
}

/**
 * Checks whether a relative path matches the selected backup content rule.
 */
export function matchesBackupFileFilter(
  relPath: string,
  filter: BackupFileFilter,
): boolean {
  if (filter === "all") return true;
  const ext = fileExtension(relPath);
  if (!ext) return false;
  if (filter === "media") return MEDIA_EXTENSIONS.has(ext);
  return DOCUMENT_EXTENSIONS.has(ext);
}

function normalizeRootForOverlap(p: string): string {
  const slash = p.trim().replace(/\\/g, "/").replace(/\/{2,}/g, "/").replace(/\/+$/, "");
  // Windows drive paths are case-insensitive; POSIX paths stay case-sensitive.
  return /^[A-Za-z]:\//.test(slash) || /^[A-Za-z]:$/.test(slash)
    ? slash.toLowerCase()
    : slash;
}

/**
 * Returns the first existing folder that contains or is contained by `candidate`,
 * preventing duplicate backups when users select nested presets (e.g. Download
 * and Download/Telegram).
 */
export function findOverlappingFolder(
  existingPaths: string[],
  candidate: string,
): string | null {
  const next = normalizeRootForOverlap(candidate);
  if (!next) return null;
  for (const existing of existingPaths) {
    const cur = normalizeRootForOverlap(existing);
    if (!cur || cur === next) continue;
    if (next.startsWith(`${cur}/`) || cur.startsWith(`${next}/`)) {
      return existing;
    }
  }
  return null;
}

export function directoryShouldBeExcluded(
  relDirPath: string,
  excludes: string[],
): boolean {
  // Empty path means we're at the source root — never skip the root.
  if (!relDirPath) return false;
  return pathMatchesExclude(relDirPath, excludes).matches;
}