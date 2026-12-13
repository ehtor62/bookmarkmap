import { useState } from "react";
import { TopicsOverview } from "./api";
import { formatNumber } from "./format";
import { sameFilter, TopicCounts, TopicFilter } from "./topics";

interface TopicsPanelProps {
  topics: TopicsOverview | null;
  counts: TopicCounts;
  filter: TopicFilter | null;
  onFilter: (filter: TopicFilter | null) => void;
  onRegroup: () => void;
  modelInstalled: boolean;
  disabled: boolean;
}

/** The sidebar list of themes and their topics; clicking one narrows the bookmark list. */
export function TopicsPanel({ topics, counts, filter, onFilter, onRegroup, modelInstalled, disabled }: TopicsPanelProps) {
  const [open, setOpen] = useState<Set<number>>(new Set());
  if (!topics) return null;

  if (topics.themes.length === 0) {
    if (topics.running) return <p className="muted small">Grouping your bookmarks into topics…</p>;
    if (topics.understood < topics.minBookmarks) {
      return (
        <p className="muted small">
          {modelInstalled
            ? `Topics appear once the AI has understood at least ${topics.minBookmarks} bookmarks.`
            : "Download the AI model (under Understanding) to see your bookmarks grouped into topics."}
        </p>
      );
    }
    return (
      <>
        <p className="muted small">
          Group your bookmarks into topics, each named by the words that set it apart.
        </p>
        <button className="secondary" onClick={onRegroup} disabled={disabled}>
          Group into topics
        </button>
      </>
    );
  }

  const toggle = (id: number) => {
    const next = new Set(open);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setOpen(next);
  };
  const pick = (f: TopicFilter) => onFilter(sameFilter(filter, f) ? null : f);
  const byCount = <T extends { id: number }>(items: T[], count: Map<number, number>) =>
    items
      .filter((i) => (count.get(i.id) ?? 0) > 0)
      .sort((a, b) => (count.get(b.id) ?? 0) - (count.get(a.id) ?? 0));
  const totalTopics = topics.themes.reduce((n, t) => n + t.topics.length, 0);

  return (
    <>
      <p className="muted small">
        {formatNumber(totalTopics)} topics in {topics.themes.length} themes. Click one to see its bookmarks.
      </p>
      <ul className="themes">
        {byCount(topics.themes, counts.theme).map((theme) => {
          const holdsFilter = filter?.kind === "topic" && theme.topics.some((t) => t.id === filter.id);
          const expanded = open.has(theme.id) || holdsFilter;
          return (
            <li key={theme.id}>
              <div className="topic-line">
                <button
                  className="disclosure"
                  aria-expanded={expanded}
                  aria-label={expanded ? "Hide topics" : "Show topics"}
                  onClick={() => toggle(theme.id)}
                >
                  {expanded ? "▾" : "▸"}
                </button>
                <button
                  className={`topic-name theme ${sameFilter(filter, { kind: "theme", id: theme.id }) ? "selected" : ""}`}
                  title={theme.keywords.join(", ")}
                  onClick={() => pick({ kind: "theme", id: theme.id })}
                >
                  {theme.name}
                </button>
                <span className="count">{formatNumber(counts.theme.get(theme.id) ?? 0)}</span>
              </div>
              {expanded && (
                <ul className="topics">
                  {byCount(theme.topics, counts.topic).map((topic) => (
                    <li key={topic.id} className="topic-line">
                      <button
                        className={`topic-name ${sameFilter(filter, { kind: "topic", id: topic.id }) ? "selected" : ""}`}
                        title={topic.keywords.join(", ")}
                        onClick={() => pick({ kind: "topic", id: topic.id })}
                      >
                        {topic.name}
                      </button>
                      <span className="count">{formatNumber(counts.topic.get(topic.id) ?? 0)}</span>
                    </li>
                  ))}
                </ul>
              )}
            </li>
          );
        })}
        {counts.none > 0 && (
          <li className="topic-line">
            <span className="disclosure" aria-hidden />
            <button
              className={`topic-name theme unsorted ${sameFilter(filter, { kind: "none" }) ? "selected" : ""}`}
              title="Bookmarks that fit no topic well, or that the AI hasn't understood yet"
              onClick={() => pick({ kind: "none" })}
            >
              Not in a topic
            </button>
            <span className="count">{formatNumber(counts.none)}</span>
          </li>
        )}
      </ul>
      <button className="secondary" onClick={onRegroup} disabled={disabled || topics.running}>
        {topics.running ? "Grouping…" : "Regroup all"}
      </button>
      <p className="muted small hint">
        New bookmarks join the closest topic, so your topics stay put.
        {topics.addedSince > 0 && ` ${formatNumber(topics.addedSince)} were added since the last grouping.`} Regroup
        to find new topics; some topics will change.
      </p>
    </>
  );
}
