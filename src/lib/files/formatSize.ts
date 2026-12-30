const FILE_SIZE_UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

/**
 * Format a byte count into a human-readable string (fast arithmetic loop, avoids Math.log).
 */
export function formatFileSize(bytes: unknown): string {
  const n = Number(bytes);
  if (!n || !isFinite(n) || n <= 0) return "—";
  if (n < 1024) return `${n} B`;
  let i = 0;
  let val = n;
  while (val >= 1024 && i < 4) {
    val /= 1024;
    i++;
  }
  return `${val.toFixed(val >= 100 || i === 0 ? 0 : val >= 10 ? 1 : 2)} ${FILE_SIZE_UNITS[i]}`;
}
