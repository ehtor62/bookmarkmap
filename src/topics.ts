import { BookmarkItem, ThemeInfo, TopicInfo, TopicsOverview } from "./api";

/** What the bookmark list is narrowed to: a topic, a whole theme, or bookmarks in no topic. */
export type TopicFilter = { kind: "topic"; id: number } | { kind: "theme"; id: number } | { kind: "none" };

export type TopicIndex = Map<number, { topic: TopicInfo; theme: ThemeInfo }>;

export interface TopicCounts {
  topic: Map<number, number>;
  theme: Map<number, number>;
  /** Bookmarks in no topic: unsorted, or not understood by the AI yet. */
  none: number;
}

export function indexTopics(overview: TopicsOverview | null): TopicIndex {
  const index: TopicIndex = new Map();
  for (const theme of overview?.themes ?? []) {
    for (const topic of theme.topics) index.set(topic.id, { topic, theme });
  }
  return index;
}

export function countTopics(bookmarks: BookmarkItem[], index: TopicIndex): TopicCounts {
  const counts: TopicCounts = { topic: new Map(), theme: new Map(), none: 0 };
  for (const b of bookmarks) {
    const found = b.topicId !== null ? index.get(b.topicId) : undefined;
    if (!found) {
      counts.none += 1;
      continue;
    }
    counts.topic.set(found.topic.id, (counts.topic.get(found.topic.id) ?? 0) + 1);
    counts.theme.set(found.theme.id, (counts.theme.get(found.theme.id) ?? 0) + 1);
  }
  return counts;
}

export function matchesTopic(b: BookmarkItem, filter: TopicFilter | null, index: TopicIndex): boolean {
  if (filter === null) return true;
  const found = b.topicId !== null ? index.get(b.topicId) : undefined;
  switch (filter.kind) {
    case "none":
      return !found;
    case "topic":
      return found?.topic.id === filter.id;
    case "theme":
      return found?.theme.id === filter.id;
  }
}

export function sameFilter(a: TopicFilter | null, b: TopicFilter | null): boolean {
  if (a === null || b === null) return a === b;
  if (a.kind === "none" || b.kind === "none") return a.kind === b.kind;
  return a.kind === b.kind && a.id === b.id;
}

export function filterLabel(filter: TopicFilter, index: TopicIndex, overview: TopicsOverview | null): string {
  switch (filter.kind) {
    case "none":
      return "Not in a topic";
    case "topic":
      return `Topic: ${index.get(filter.id)?.topic.name ?? "?"}`;
    case "theme":
      return `Theme: ${overview?.themes.find((t) => t.id === filter.id)?.name ?? "?"}`;
  }
}
