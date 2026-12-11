import { useCallback, useDeferredValue, useEffect, useMemo, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import { api, BookmarkItem, ScanReport, SourceInfo } from "./api";
import { ageRatio, formatAge, formatDate, formatFolder, formatNumber, yearOf } from "./format";
import "./App.css";

type SortKey = "newest" | "oldest" | "title" | "site";

interface Notice {
  kind: "info" | "error";
  text: string;
}

function sourceName(s: SourceInfo, all: SourceInfo[]): string {
  if (s.isFileImport) return s.profile;
  const sameBrowser = all.filter((o) => o.browser === s.browser).length;
  return sameBrowser > 1 ? `${s.browserLabel} · ${s.profile}` : s.browserLabel;
}

function scanSummary(report: ScanReport, sources: SourceInfo[]): Notice {
  const failed = report.sources.filter((r) => r.error);
  const read = report.sources.filter((r) => !r.error);
  const stored = read.reduce((n, r) => n + r.stored, 0);
  let text =
    `Read ${formatNumber(stored)} bookmarks from ${read.length} ` +
    `${read.length === 1 ? "source" : "sources"}` +
    (report.newBookmarks > 0 ? `, ${formatNumber(report.newBookmarks)} new.` : ".");
  if (failed.length > 0) {
    const names = failed
      .map((f) => sources.find((s) => s.id === f.sourceId))
      .filter((s): s is SourceInfo => !!s)
      .map((s) => sourceName(s, sources));
    text += ` Could not read: ${names.join(", ")}.`;
  }
  return { kind: failed.length > 0 ? "error" : "info", text };
}

function compare(sort: SortKey) {
  return (a: BookmarkItem, b: BookmarkItem): number => {
    switch (sort) {
      case "newest":
        return (b.addedAt ?? -Infinity) - (a.addedAt ?? -Infinity);
      case "oldest":
        return (a.addedAt ?? Infinity) - (b.addedAt ?? Infinity);
      case "title":
        return (a.title || a.url).localeCompare(b.title || b.url);
      case "site":
        return a.host.localeCompare(b.host) || (a.title || a.url).localeCompare(b.title || b.url);
    }
  };
}

function App() {
  const [sources, setSources] = useState<SourceInfo[]>([]);
  const [bookmarks, setBookmarks] = useState<BookmarkItem[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("newest");
  const deferredQuery = useDeferredValue(query);

  const reload = useCallback(async () => {
    const [s, b] = await Promise.all([api.listSources(), api.listBookmarks()]);
    setSources(s);
    setBookmarks(b);
  }, []);

  useEffect(() => {
    reload().catch((e) => setNotice({ kind: "error", text: String(e) }));
  }, [reload]);

  async function run(label: string, task: () => Promise<Notice | void>) {
    setBusy(label);
    setNotice(null);
    try {
      const result = await task();
      await reload();
      if (result) setNotice(result);
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    } finally {
      setBusy(null);
    }
  }

  const scan = () =>
    run("Scanning…", async () => {
      const report = await api.scan();
      const fresh = await api.listSources();
      return scanSummary(report, fresh);
    });

  const importFile = async () => {
    const path = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "Exported bookmarks", extensions: ["html", "htm"] }],
    });
    if (typeof path !== "string") return;
    await run("Importing…", async () => {
      const r = await api.importFile(path);
      return {
        kind: "info",
        text: `Imported ${formatNumber(r.stored)} bookmarks from the file.`,
      };
    });
  };

  const toggleSource = (s: SourceInfo) =>
    run("Updating…", () => api.setSourceEnabled(s.id, !s.enabled));

  const removeSource = (s: SourceInfo) =>
    run("Removing…", () => api.removeFileSource(s.id));

  const sourceById = useMemo(() => new Map(sources.map((s) => [s.id, s])), [sources]);

  const visible = useMemo(() => {
    const words = deferredQuery.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (b: BookmarkItem) => {
      if (words.length === 0) return true;
      const haystack = [
        b.title,
        b.url,
        ...b.locations.map((l) => l.folderPath),
        ...b.locations.map((l) => sourceById.get(l.sourceId)?.browserLabel ?? ""),
      ]
        .join(" ")
        .toLowerCase();
      return words.every((w) => haystack.includes(w));
    };
    return bookmarks.filter(matches).sort(compare(sort));
  }, [bookmarks, deferredQuery, sort, sourceById]);

  const stats = useMemo(() => {
    const oldest = bookmarks.reduce<number | null>(
      (min, b) => (b.addedAt !== null && (min === null || b.addedAt < min) ? b.addedAt : min),
      null,
    );
    return {
      total: bookmarks.length,
      inSeveralPlaces: bookmarks.filter((b) => b.locations.length > 1).length,
      oldestYear: oldest !== null ? yearOf(oldest) : null,
    };
  }, [bookmarks]);

  const now = Date.now();

  return (
    <div className="app">
      <header className="topbar">
        <h1 className="brand">BookmarkMap</h1>
        <input
          className="search"
          type="search"
          placeholder="Search titles, links and folders"
          value={query}
          onChange={(e) => setQuery(e.currentTarget.value)}
          disabled={bookmarks.length === 0}
        />
        <button className="primary" onClick={scan} disabled={busy !== null}>
          {busy ?? "Scan"}
        </button>
      </header>

      <div className="layout">
        <aside className="sidebar">
          <h2>Sources</h2>
          {sources.length === 0 && (
            <p className="muted small">No browser bookmarks found on this computer yet.</p>
          )}
          <ul className="sources">
            {sources.map((s) => (
              <li key={s.id} className={s.enabled ? "" : "off"}>
                <label>
                  <input
                    type="checkbox"
                    checked={s.enabled}
                    onChange={() => toggleSource(s)}
                    disabled={busy !== null}
                  />
                  <span className="source-name" title={s.path}>
                    {sourceName(s, sources)}
                  </span>
                  <span className="count">{formatNumber(s.bookmarkCount)}</span>
                </label>
                {s.lastError && <p className="source-error">{s.lastError}</p>}
                {!s.lastScannedAt && !s.lastError && (
                  <p className="muted small">Not scanned yet</p>
                )}
                {s.isFileImport && (
                  <button className="link small" onClick={() => removeSource(s)} disabled={busy !== null}>
                    Remove
                  </button>
                )}
              </li>
            ))}
          </ul>
          <button className="secondary" onClick={importFile} disabled={busy !== null}>
            Import bookmark file…
          </button>
          <p className="muted small hint">
            Use this for browsers BookmarkMap doesn't find by itself: export the bookmarks there as an
            HTML file. Your browsers' bookmarks are only read, never changed.
          </p>
        </aside>

        <main className="main">
          {notice && (
            <div className={`notice ${notice.kind}`} role="status">
              <span>{notice.text}</span>
              <button className="link" onClick={() => setNotice(null)} aria-label="Dismiss">
                ✕
              </button>
            </div>
          )}

          {bookmarks.length === 0 ? (
            <div className="empty">
              <h2>All your bookmarks, in one place</h2>
              <p className="muted">
                Click <strong>Scan</strong> to read the bookmarks from every browser on this computer.
                Duplicates are merged, and you'll see how old each bookmark is.
              </p>
            </div>
          ) : (
            <>
              <div className="summary">
                <span>
                  {deferredQuery
                    ? `${formatNumber(visible.length)} of ${formatNumber(stats.total)} bookmarks`
                    : `${formatNumber(stats.total)} bookmarks`}
                  {stats.inSeveralPlaces > 0 &&
                    ` · ${formatNumber(stats.inSeveralPlaces)} saved in more than one place`}
                  {stats.oldestYear && ` · oldest from ${stats.oldestYear}`}
                </span>
                <label className="sort">
                  Sort
                  <select value={sort} onChange={(e) => setSort(e.currentTarget.value as SortKey)}>
                    <option value="newest">Newest first</option>
                    <option value="oldest">Oldest first</option>
                    <option value="title">Title</option>
                    <option value="site">Website</option>
                  </select>
                </label>
              </div>

              <div className="list" role="list">
                {visible.map((b) => {
                  const first = b.locations[0];
                  const firstSource = first ? sourceById.get(first.sourceId) : undefined;
                  const allPlaces = b.locations
                    .map((l) => {
                      const s = sourceById.get(l.sourceId);
                      return `${s ? sourceName(s, sources) : "?"}: ${formatFolder(l.folderPath)}`;
                    })
                    .join("\n");
                  return (
                    <div className="row" role="listitem" key={b.id}>
                      <div className="cell-title">
                        <button className="title" title={b.url} onClick={() => openUrl(b.url).catch(() => {})}>
                          {b.title || b.url}
                        </button>
                        <span className="host">{b.host}</span>
                      </div>
                      <div className="cell-place" title={allPlaces}>
                        {firstSource && (
                          <>
                            <span className="badge">{sourceName(firstSource, sources)}</span>
                            <span className="folder">{formatFolder(first.folderPath)}</span>
                          </>
                        )}
                        {b.locations.length > 1 && (
                          <span className="more">+{b.locations.length - 1} more</span>
                        )}
                      </div>
                      <div className="cell-age">
                        {b.addedAt !== null ? (
                          <>
                            <span title={formatDate(b.addedAt)}>{formatAge(b.addedAt, now)}</span>
                            <span className="age-bar" aria-hidden>
                              <span style={{ width: `${ageRatio(b.addedAt, now) * 100}%` }} />
                            </span>
                          </>
                        ) : (
                          <span className="muted">date unknown</span>
                        )}
                      </div>
                    </div>
                  );
                })}
                {visible.length === 0 && <p className="muted empty-search">No bookmarks match your search.</p>}
              </div>
            </>
          )}
        </main>
      </div>
    </div>
  );
}

export default App;
