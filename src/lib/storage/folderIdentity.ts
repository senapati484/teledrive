import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";
import { normalizeFolderPath } from "../files/pathUtils";

/**
 * Deterministic folder id from a full virtual path.
 *
 * Same path → same id, every cold start. Replaces the old `healed_<random>`
 * scheme that produced duplicate folder entries on every bootstrap (Bug 1 in
 * the plan). Folders created via `createFolder` keep their original random id
 * for backwards compatibility — the dedupe pass on recovery collapses them
 * to the canonical `folder_<hash>` only if duplicates exist.
 *
 * Canonical path normalization ensures NFD/NFC variants, trailing slashes,
 * and padded segment whitespace resolve to the exact same folder token.
 */
export function folderIdForPath(fullPath: string): string {
  const normalized = normalizeFolderPath(fullPath);
  const digest = bytesToHex(sha256(new TextEncoder().encode(normalized)));
  return `folder_${digest.slice(0, 32)}`;
}
