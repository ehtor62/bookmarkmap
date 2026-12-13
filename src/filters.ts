const YEAR = 365.25 * 24 * 60 * 60 * 1000;

/** How the list and the map can be filtered by when a bookmark was saved. */
export type AgeFilter = "any" | "recent" | "1" | "3" | "5" | "10";

export const AGE_FILTERS: { value: AgeFilter; label: string }[] = [
  { value: "any", label: "Any age" },
  { value: "recent", label: "Saved in the last year" },
  { value: "1", label: "Older than 1 year" },
  { value: "3", label: "Older than 3 years" },
  { value: "5", label: "Older than 5 years" },
  { value: "10", label: "Older than 10 years" },
];

/** Bookmarks without a date only match "any age". */
export function matchesAge(addedAt: number | null, filter: AgeFilter, now: number): boolean {
  if (filter === "any") return true;
  if (addedAt === null) return false;
  const age = now - addedAt;
  return filter === "recent" ? age < YEAR : age >= Number(filter) * YEAR;
}
