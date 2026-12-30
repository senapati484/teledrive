const shortDateFormatterCache = new Map<string, Intl.DateTimeFormat>();
const fullDateFormatterCache = new Map<string, Intl.DateTimeFormat>();

/**
 * Cached short date formatter (e.g. "Dec 29"). Reusing Intl instances avoids
 * thousands of heavy ICU engine initializations in large grids.
 */
export function formatShortDate(timestamp: number, locale: string): string {
  if (!timestamp || !Number.isFinite(timestamp)) return "—";
  let fmt = shortDateFormatterCache.get(locale);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(locale, { month: "short", day: "numeric" });
    shortDateFormatterCache.set(locale, fmt);
  }
  return fmt.format(timestamp);
}

export function formatFullDate(timestamp: number, locale: string): string {
  if (!timestamp || !Number.isFinite(timestamp)) return "—";
  let fmt = fullDateFormatterCache.get(locale);
  if (!fmt) {
    fmt = new Intl.DateTimeFormat(locale);
    fullDateFormatterCache.set(locale, fmt);
  }
  return fmt.format(timestamp);
}
