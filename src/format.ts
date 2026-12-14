const DAY = 24 * 60 * 60 * 1000;
const YEAR = 365.25 * DAY;

const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
const dateFormat = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });
const numberFormat = new Intl.NumberFormat();

/** "3 days ago", "5 months ago", "7 years ago". */
export function formatAge(timestamp: number, now = Date.now()): string {
  const diff = now - timestamp;
  if (diff < DAY) return relative.format(0, "day");
  if (diff < 30 * DAY) return relative.format(-Math.floor(diff / DAY), "day");
  if (diff < YEAR) return relative.format(-Math.floor(diff / (30.44 * DAY)), "month");
  return relative.format(-Math.floor(diff / YEAR), "year");
}

export function formatDate(timestamp: number): string {
  return dateFormat.format(timestamp);
}

export function formatNumber(n: number): string {
  return numberFormat.format(n);
}

/** 0 for brand new, 1 for 15 years or older; drives the age bar. */
export function ageRatio(timestamp: number, now = Date.now()): number {
  return Math.min(Math.max((now - timestamp) / (15 * YEAR), 0), 1);
}

export function yearOf(timestamp: number): number {
  return new Date(timestamp).getFullYear();
}

/** "Bookmarks bar/Recipes/Italian" → "Bookmarks bar › Recipes › Italian". */
export function formatFolder(path: string): string {
  return path ? path.split("/").join(" › ") : "(top level)";
}

/** "252 MB", "45 MB". */
export function formatBytes(bytes: number): string {
  if (bytes >= 1_000_000_000) return `${(bytes / 1_000_000_000).toLocaleString(undefined, { maximumFractionDigits: 1 })} GB`;
  return `${numberFormat.format(Math.round(bytes / 1_000_000))} MB`;
}
