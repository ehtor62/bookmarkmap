import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  api,
  BookmarkItem,
  CheckFinished,
  CheckTally,
  onCheckFinished,
  onCheckProgress,
  ScanReport,
  Settings,
  SourceInfo,
} from "./api";
import { ageRatio, formatAge, formatDate, formatFolder, formatNumber, yearOf } from "./format";
import { HEALTH_FILTERS, HealthFilter, matchesHealth, STATUS_LABEL, STATUS_TONE } from "./health";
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

function checkSummary(f: CheckFinished): Notice {
  const t = f.tally;
  const parts = [
    `${formatNumber(t.ok)} work`,
    t.redirected && `${formatNumber(t.redirected)} moved`,
    t.gone && `${formatNumber(t.gone)} probably gone`,
    t.dead && `${formatNumber(t.dead)} dead`,
    t.unknown && `${formatNumber(t.unknown)} couldn't be checked`,
  ].filter(Boolean);
  const head = f.cancelled
    ? `Stopped after ${formatNumber(t.done)} of ${formatNumber(t.total)} links`
    : `Checked ${formatNumber(t.done)} links`;
  let text = t.done > 0 ? `${head}: ${parts.join(", ")}.` : `${head}.`;
  if (t.rescued > 0) text += ` Found a replacement for ${formatNumber(t.rescued)} of the broken ones.`;
  if (f.error) text = `${f.error} ${t.done > 0 ? text : ""}`.trim();
  return { kind: f.error ? "error" : "info", text };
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

const openLink = (url: string) => openUrl(url).catch(() => {});

function App() {
  const [sources, setSources] = useState<SourceInfo[]>([]);
  const [bookmarks, setBookmarks] = useState<BookmarkItem[]>([]);
  const [settings, setSettings] = useState<Settings>({ archiveLookup: false });
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("newest");
  const [healthFilter, setHealthFilter] = useState<HealthFilter>("all");
  const [checking, setChecking] = useState(false);
  const [progress, setProgress] = useState<CheckTally | null>(null);
  const deferredQuery = useDeferredValue(query);
  const lastReload = useRef(0);

  const reload = useCallback(async () => {
    lastReload.current = Date.now();
    const [s, b] = await Promise.all([api.listSources(), api.listBookmarks()]);
    setSources(s);
    setBookmarks(b);
  }, []);

  useEffect(() => {
    reload().catch((e) => setNotice({ kind: "error", text: String(e) }));
    api.getSettings().then(setSettings).catch(() => {});
    api.linkCheckRunning().then(setChecking).catch(() => {});
  }, [reload]);

  // Live updates from a running link check.
  useEffect(() => {
    const progressSub = onCheckProgress((t) => {
      setChecking(true);
      setProgress(t);
      // Show results as they come in, without reloading on every event.
      if (Date.now() - lastReload.current > 5000) reload().catch(() => {});
    });
    const finishedSub = onCheckFinished((f) => {
      setChecking(false);
      setProgress(null);
      setNotice(checkSummary(f));
      reload().catch(() => {});
    });
    return () => {
      progressSub.then((un) => un());
      finishedSub.then((un) => un());
    };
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

  const startCheck = async (recheckAll: boolean) => {
    setNotice(null);
    try {
      const total = await api.startLinkCheck(recheckAll);
      if (total === 0) {
        setNotice({
          kind: "info",
          text:
            bookmarks.length === 0
              ? "There are no bookmarks to check yet. Click Scan first."
              : "Every link was checked in the last 30 days. Use “Check all links again” to check them anyway.",
        });
        return;
      }
      setChecking(true);
      setProgress({ done: 0, total, ok: 0, redirected: 0, gone: 0, dead: 0, unknown: 0, rescued: 0 });
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  };

  const importFile = async () => {
    const path = await open({
      multiple: false,
      directory: false,
      filters: [{ name: "Exported bookmarks", extensions: ["html", "htm"] }],
    });
    if (typeof path !== "string") return;
    await run("Importing…", async () => {
      const r = await api.importFile(path);
      return { kind: "info", text: `Imported ${formatNumber(r.stored)} bookmarks from the file.` };
    });
  };

  const toggleArchive = async () => {
    const next = !settings.archiveLookup;
    setSettings({ archiveLookup: next });
    await api.setArchiveLookup(next).catch((e) => setNotice({ kind: "error", text: String(e) }));
  };

  const sourceById = useMemo(() => new Map(sources.map((s) => [s.id, s])), [sources]);

  const visible = useMemo(() => {
    const words = deferredQuery.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (b: BookmarkItem) => {
      if (!matchesHealth(b.health, healthFilter)) return false;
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
  }, [bookmarks, deferredQuery, sort, sourceById, healthFilter]);

  const stats = useMemo(() => {
    const oldest = bookmarks.reduce<number | null>(
      (min, b) => (b.addedAt !== null && (min === null || b.addedAt < min) ? b.addedAt : min),
      null,
    );
    return {
      total: bookmarks.length,
      inSeveralPlaces: bookmarks.filter((b) => b.locations.length > 1).length,
      oldestYear: oldest !== null ? yearOf(oldest) : null,
      problems: bookmarks.filter((b) => matchesHealth(b.health, "problems")).length,
      checked: bookmarks.filter((b) => b.health !== null).length,
    };
  }, [bookmarks]);

  const now = Date.now();
  const filtered = deferredQuery !== "" || healthFilter !== "all";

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
        <button className="secondary compact" onClick={() => startCheck(false)} disabled={busy !== null || checking}>
          Check links
        </button>
        <button className="primary" onClick={scan} disabled={busy !== null || checking}>
          {busy ?? "Scan"}
        </button>
      </header>

      {checking && (
        <div className="progress" role="status">
          <div className="progress-text">
            {progress
              ? `Checking links… ${formatNumber(progress.done)} of ${formatNumber(progress.total)}` +
                (progress.dead + progress.gone > 0
                  ? ` · ${formatNumber(progress.dead + progress.gone)} broken so far`
                  : "")
              : "Checking links…"}
          </div>
          <div className="progress-track" aria-hidden>
            <div
              className="progress-fill"
              style={{ width: progress && progress.total ? `${(progress.done / progress.total) * 100}%` : "0%" }}
            />
          </div>
          <button className="link" onClick={() => api.cancelLinkCheck()}>
            Stop
          </button>
        </div>
      )}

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
                    onChange={() => run("Updating…", () => api.setSourceEnabled(s.id, !s.enabled))}
                    disabled={busy !== null}
                  />
                  <span className="source-name" title={s.path}>
                    {sourceName(s, sources)}
                  </span>
                  <span className="count">{formatNumber(s.bookmarkCount)}</span>
                </label>
                {s.lastError && <p className="source-error">{s.lastError}</p>}
                {!s.lastScannedAt && !s.lastError && <p className="muted small">Not scanned yet</p>}
                {s.isFileImport && (
                  <button
                    className="link small"
                    onClick={() => run("Removing…", () => api.removeFileSource(s.id))}
                    disabled={busy !== null}
                  >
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

          <h2 className="section">Link check</h2>
          <label className="setting">
            <input type="checkbox" checked={settings.archiveLookup} onChange={toggleArchive} />
            <span>
              Look for archived copies of broken links
              <span className="muted small block">
                Asks archive.org (the Wayback Machine) about each broken link, which sends those links
                to archive.org.
              </span>
            </span>
          </label>
          <button
            className="secondary"
            onClick={() => startCheck(true)}
            disabled={busy !== null || checking || bookmarks.length === 0}
          >
            Check all links again
          </button>
          <p className="muted small hint">
            “Check links” only checks links that are new or weren't checked in the last 30 days.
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
                  {filtered
                    ? `${formatNumber(visible.length)} of ${formatNumber(stats.total)} bookmarks`
                    : `${formatNumber(stats.total)} bookmarks`}
                  {stats.inSeveralPlaces > 0 &&
                    ` · ${formatNumber(stats.inSeveralPlaces)} saved in more than one place`}
                  {stats.oldestYear && ` · oldest from ${stats.oldestYear}`}
                  {stats.checked > 0 && ` · ${formatNumber(stats.problems)} broken`}
                </span>
                <div className="controls">
                  <select
                    aria-label="Filter by link health"
                    value={healthFilter}
                    onChange={(e) => setHealthFilter(e.currentTarget.value as HealthFilter)}
                  >
                    {HEALTH_FILTERS.map((f) => (
                      <option key={f.value} value={f.value}>
                        {f.label}
                      </option>
                    ))}
                  </select>
                  <select
                    aria-label="Sort"
                    value={sort}
                    onChange={(e) => setSort(e.currentTarget.value as SortKey)}
                  >
                    <option value="newest">Newest first</option>
                    <option value="oldest">Oldest first</option>
                    <option value="title">Title</option>
                    <option value="site">Website</option>
                  </select>
                </div>
              </div>

              <div className="list" role="list">
                {visible.map((b) => (
                  <Row key={b.id} bookmark={b} sources={sources} sourceById={sourceById} now={now} />
                ))}
                {visible.length === 0 && <p className="muted empty-search">No bookmarks match.</p>}
              </div>
            </>
          )}
        </main>
      </div>
    </div>
  );
}

interface RowProps {
  bookmark: BookmarkItem;
  sources: SourceInfo[];
  sourceById: Map<number, SourceInfo>;
  now: number;
}

function Row({ bookmark: b, sources, sourceById, now }: RowProps) {
  const first = b.locations[0];
  const firstSource = first ? sourceById.get(first.sourceId) : undefined;
  const allPlaces = b.locations
    .map((l) => {
      const s = sourceById.get(l.sourceId);
      return `${s ? sourceName(s, sources) : "?"}: ${formatFolder(l.folderPath)}`;
    })
    .join("\n");
  const h = b.health;

  return (
    <div className="row" role="listitem">
      <div className="cell-title">
        <button className="title" title={b.url} onClick={() => openLink(b.url)}>
          {b.title || b.url}
        </button>
        <span className="host">
          {b.host}
          {h?.status === "redirected" && h.finalUrl && (
            <>
              {" · "}
              <button className="link" title={h.finalUrl} onClick={() => openLink(h.finalUrl!)}>
                open new address
              </button>
            </>
          )}
          {h?.rescuedUrl && (
            <>
              {" · "}
              <button className="link" title={h.rescuedUrl} onClick={() => openLink(h.rescuedUrl!)}>
                try shorter link
              </button>
            </>
          )}
          {h?.archiveUrl && (
            <>
              {" · "}
              <button className="link" title={h.archiveUrl} onClick={() => openLink(h.archiveUrl!)}>
                archived copy
              </button>
            </>
          )}
        </span>
      </div>
      <div className="cell-place" title={allPlaces}>
        {firstSource && (
          <>
            <span className="badge">{sourceName(firstSource, sources)}</span>
            <span className="folder">{formatFolder(first.folderPath)}</span>
          </>
        )}
        {b.locations.length > 1 && <span className="more">+{b.locations.length - 1} more</span>}
      </div>
      <div className="cell-health">
        {h ? (
          <span
            className={`health ${STATUS_TONE[h.status]}`}
            title={`${h.reason ?? STATUS_LABEL[h.status]}\nChecked ${formatDate(h.checkedAt)}`}
          >
            {STATUS_LABEL[h.status]}
          </span>
        ) : (
          <span className="muted small">Not checked</span>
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
}

export default App;
