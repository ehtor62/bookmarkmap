import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  api,
  BookmarkItem,
  CheckFinished,
  CheckTally,
  MapData,
  onCheckFinished,
  onCheckProgress,
  onTopicsUpdated,
  onUnderstandFinished,
  onWriterFinished,
  onBackgroundCheck,
  BackgroundStatus,
  onUpdateAvailable,
  onUpdateProgress,
  UpdateInfo,
  UpdateProgress,
  onWriterProgress,
  WriterProgress,
  WriterStatus,
  onBookmarksChanged,
  onUnderstandProgress,
  ScanReport,
  Settings,
  SourceInfo,
  TopicsOverview,
  UnderstandFinished,
  UnderstandProgress,
  UnderstandStatus,
} from "./api";
import { ageRatio, formatAge, formatBytes, formatDate, formatFolder, formatNumber, yearOf } from "./format";
import { HEALTH_FILTERS, HealthFilter, healthReason, isGone, matchesHealth, STATUS_LABEL, STATUS_TONE } from "./health";
import { AGE_FILTERS, AgeFilter, matchesAge } from "./filters";
import { ExportDialog } from "./ExportDialog";
import { FoldersView } from "./FoldersView";
import { SettingsDialog } from "./SettingsDialog";
import { countTopics, filterLabel, indexTopics, matchesTopic, TopicFilter, TopicIndex } from "./topics";
import { TopicsPanel } from "./TopicsPanel";
import { MapView } from "./MapView";
import "./App.css";

type SortKey = "newest" | "oldest" | "title" | "site";

interface Notice {
  kind: "info" | "error";
  text: string;
  /** A button next to the text. */
  action?: { label: string; run: () => void };
  /** Runs when the notice is closed with ✕. */
  onDismiss?: () => void;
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

function understandSummary(f: UnderstandFinished): Notice | null {
  if (f.error) return { kind: "error", text: f.error };
  if (f.phase === "download") {
    return f.cancelled ? { kind: "info", text: "The AI model download was stopped." } : null;
  }
  if (f.cancelled) {
    return {
      kind: "info",
      text: `Stopped after ${formatNumber(f.done)} of ${formatNumber(f.total)} bookmarks. The rest will be done next time.`,
    };
  }
  return f.done > 0
    ? { kind: "info", text: `Worked out what ${formatNumber(f.done)} bookmarks are about. You can now search by meaning.` }
    : null;
}

function writerProgressText(p: WriterProgress | null): string {
  if (!p) return "Starting the writing AI…";
  if (p.phase === "download") {
    return `Downloading the writing AI… ${formatBytes(p.done)} of ${formatBytes(p.total)}`;
  }
  return `Writing names for your topics… ${formatNumber(p.done)} of ${formatNumber(p.total)}`;
}

function understandProgressText(p: UnderstandProgress | null): string {
  if (!p) return "Starting the AI…";
  if (p.phase === "download") {
    return `Downloading the AI model… ${formatBytes(p.done)} of ${formatBytes(p.total)}`;
  }
  return `Working out what bookmarks are about… ${formatNumber(p.done)} of ${formatNumber(p.total)}`;
}

/** How many of the closest bookmarks a search by meaning shows. */
const MEANING_RESULTS = 100;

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

/** The website answers, even though this page is gone. */
const siteStillWorks = (b: BookmarkItem) => !!b.health?.rescuedUrl || b.health?.status === "soft_dead";

/** The bookmark's title, or readable words from the end of its link. */
function searchWords(b: BookmarkItem): string {
  const title = b.title.trim();
  if (title && !/^https?:\/\//i.test(title)) return title;
  try {
    const last = new URL(b.url).pathname.split("/").filter(Boolean).pop() ?? "";
    return decodeURIComponent(last).replace(/\.[a-z0-9]{2,5}$/i, "").replace(/[-_+.]+/g, " ").trim() || b.host;
  } catch {
    return b.host;
  }
}

/**
 * A web search for a broken bookmark: on its own website if that still works
 * (pages often move when a site is reorganised), otherwise anywhere.
 * Only opened when the user clicks, in their own browser.
 */
function searchUrl(b: BookmarkItem): string {
  const words = searchWords(b);
  const query = siteStillWorks(b) ? `site:${b.host} ${words}` : words;
  return `https://duckduckgo.com/?q=${encodeURIComponent(query)}`;
}

function App() {
  const [sources, setSources] = useState<SourceInfo[]>([]);
  const [bookmarks, setBookmarks] = useState<BookmarkItem[]>([]);
  const [settings, setSettings] = useState<Settings>({
    archiveLookup: false,
    watchBrowsers: true,
    recheckDays: 30,
    backgroundChecks: true,
    keepInTray: false,
    checkUpdates: true,
  });
  // Installing a newer version of BookmarkMap.
  const [updating, setUpdating] = useState<UpdateProgress | "starting" | null>(null);
  // Rechecking links quietly in the background.
  const [background, setBackground] = useState<BackgroundStatus | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("newest");
  const [healthFilter, setHealthFilter] = useState<HealthFilter>("all");
  const [ageFilter, setAgeFilter] = useState<AgeFilter>("any");
  /** The export dialog, opened for the new folders ("plan") or in general. */
  const [exportOpen, setExportOpen] = useState<false | "general" | "plan">(false);
  const [folderExports, setFolderExports] = useState(0);
  // Only bookmarks saved in this browser profile or file (its source id).
  const [sourceFilter, setSourceFilter] = useState<number | null>(null);
  const [checking, setChecking] = useState(false);
  const [progress, setProgress] = useState<CheckTally | null>(null);
  const [ai, setAi] = useState<UnderstandStatus | null>(null);
  const [aiRunning, setAiRunning] = useState(false);
  const [aiProgress, setAiProgress] = useState<UnderstandProgress | null>(null);
  // The optional writing AI (topic names, summaries).
  const [writer, setWriter] = useState<WriterStatus | null>(null);
  const [writerProgress, setWriterProgress] = useState<WriterProgress | null>(null);
  /** Goes up whenever topics change, names included, so the map reloads. */
  const [topicsVersion, setTopicsVersion] = useState(0);
  const [byMeaning, setByMeaning] = useState(false);
  const [meaning, setMeaning] = useState<{ query: string; scores: Map<number, number> } | null>(null);
  const [meaningBusy, setMeaningBusy] = useState(false);
  const [topics, setTopics] = useState<TopicsOverview | null>(null);
  const [topicFilter, setTopicFilter] = useState<TopicFilter | null>(null);
  const [view, setView] = useState<"list" | "map" | "folders">("list");
  const [mapData, setMapData] = useState<MapData | null>(null);
  const deferredQuery = useDeferredValue(query);
  const lastReload = useRef(0);
  /** Runs started by the app itself only report problems, not success. */
  const quietAiRun = useRef(false);
  /** New bookmarks arrived while the AI was working, too late for that run. */
  const aiMissedSome = useRef(false);

  const reload = useCallback(async () => {
    lastReload.current = Date.now();
    const [s, b] = await Promise.all([api.listSources(), api.listBookmarks()]);
    setSources(s);
    setBookmarks(b);
  }, []);

  /** Downloads and installs a newer version; BookmarkMap then restarts. */
  const installUpdate = useCallback(async () => {
    setUpdating("starting");
    setNotice(null);
    try {
      await api.installUpdate();
    } catch (e) {
      setUpdating(null);
      setNotice({ kind: "error", text: String(e) });
    }
  }, []);

  /** Offers a newer version found by the daily check. */
  const offerUpdate = useCallback(
    (u: UpdateInfo) => {
      setNotice({
        kind: "info",
        text: `BookmarkMap ${u.version} is available (you have ${u.currentVersion}). Settings shows what's new.`,
        action: { label: "Install and restart", run: () => installUpdate() },
      });
    },
    [installUpdate],
  );

  const refreshBackground = useCallback(async () => {
    const status = await api.backgroundCheckStatus();
    setBackground(status);
    return status;
  }, []);

  /** Offers to show the links that stopped working since the user last looked. */
  const showBroken = useCallback(
    (count: number) => {
      const seen = () => {
        api.markBrokenSeen().then(refreshBackground).catch(() => {});
      };
      setNotice({
        kind: "info",
        text:
          count === 1
            ? "A link that used to work has stopped working."
            : `${formatNumber(count)} links that used to work have stopped working.`,
        action: {
          label: count === 1 ? "Show it" : "Show them",
          run: () => {
            setHealthFilter("broke");
            setView("list");
            seen();
          },
        },
        onDismiss: seen,
      });
    },
    [refreshBackground],
  );

  /** The user corrects a check that calls a working link broken, or takes that back. */
  const setLinkWorks = useCallback(
    async (b: BookmarkItem, works: boolean) => {
      try {
        await api.setLinkWorks(b.id, works);
        setBookmarks(await api.listBookmarks());
        refreshBackground().catch(() => {});
        // The link may leave the filtered list, so undoing is offered here too.
        setNotice(
          works
            ? {
                kind: "info",
                text: `“${b.title || b.url}” now counts as working. Later checks won't change that.`,
                action: { label: "Undo", run: () => setLinkWorks(b, false) },
              }
            : null,
        );
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    },
    [refreshBackground],
  );

  const refreshWriter = useCallback(async () => {
    const status = await api.writerStatus();
    setWriter(status);
    return status;
  }, []);

  const startWriter = async (download: boolean) => {
    try {
      setWriterProgress(null);
      await api.startWriter(download);
      setWriter((w) => (w ? { ...w, running: true } : w));
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  };

  const removeWriter = async () => {
    try {
      await api.removeWriter();
      await refreshWriter();
      setNotice({ kind: "info", text: "The writing AI was removed. Topics show their keyword names again." });
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  };

  const refreshAi = useCallback(async () => {
    const status = await api.understandingStatus();
    setAi(status);
    setAiRunning(status.running);
    return status;
  }, []);

  const refreshTopics = useCallback(async () => {
    const overview = await api.topicsOverview();
    setTopics(overview);
    return overview;
  }, []);

  const startUnderstanding = useCallback(
    async (quiet: boolean) => {
      try {
        const status = await refreshAi();
        if (status.running || (status.modelInstalled && status.pending === 0)) return;
        quietAiRun.current = quiet;
        await api.startUnderstanding();
        setAiRunning(true);
        setAiProgress(null);
      } catch (e) {
        setNotice({ kind: "error", text: String(e) });
      }
    },
    [refreshAi],
  );

  /** After new bookmarks or page texts arrive: let the AI catch up, if it is set up. */
  const understandIfReady = useCallback(async () => {
    const status = await refreshAi().catch(() => null);
    if (status?.running) aiMissedSome.current = true;
    if (status?.modelInstalled && status.pending > 0 && !status.running) {
      await startUnderstanding(true);
    }
  }, [refreshAi, startUnderstanding]);

  useEffect(() => {
    reload().catch((e) => setNotice({ kind: "error", text: String(e) }));
    api.getSettings().then(setSettings).catch(() => {});
    api.linkCheckRunning().then(setChecking).catch(() => {});
    refreshAi().catch(() => {});
    refreshTopics().catch(() => {});
  }, [reload, refreshAi, refreshTopics]);

  // On start, let the AI catch up on anything new or changed (if it is set up).
  // If it has nothing to do but the bookmarks were never grouped (or the
  // topics were cleared by an update), group them now.
  useEffect(() => {
    (async () => {
      const status = await refreshAi();
      if (!status.modelInstalled || status.running) return;
      if (status.pending > 0) {
        await startUnderstanding(true);
        return;
      }
      const overview = await refreshTopics();
      if (!overview.running && overview.groupedAt === null && overview.understood >= overview.minBookmarks) {
        await api.regroupTopics();
        await refreshTopics();
      }
    })().catch(() => {});
  }, [refreshAi, refreshTopics, startUnderstanding]);

  // The map is loaded when shown, and again whenever the topics change.
  useEffect(() => {
    if (view !== "map") return;
    let current = true;
    api
      .topicMap()
      .then((m) => current && setMapData(m))
      .catch((e) => setNotice({ kind: "error", text: String(e) }));
    return () => {
      current = false;
    };
  }, [view, topics?.groupedAt, topics?.addedSince, topicsVersion]);

  // The writing AI: download progress, then naming topics in the background.
  useEffect(() => {
    refreshWriter().catch(() => {});
    const progressSub = onWriterProgress((p) => {
      setWriterProgress(p);
      setWriter((w) => (w ? { ...w, running: true } : w));
    });
    const finishedSub = onWriterFinished((f) => {
      setWriterProgress(null);
      refreshWriter().catch(() => {});
      if (f.error) setNotice({ kind: "error", text: f.error });
      else if (f.phase === "download" && !f.cancelled) {
        setNotice({ kind: "info", text: "The writing AI is ready." });
      }
    });
    return () => {
      progressSub.then((un) => un());
      finishedSub.then((un) => un());
    };
  }, [refreshWriter]);

  // Topics are worked out in the background after the AI has understood new bookmarks.
  useEffect(() => {
    const sub = onTopicsUpdated((u) => {
      if (u.error) setNotice({ kind: "error", text: u.error });
      setTopicsVersion((v) => v + 1);
      if (u.what === "named") refreshWriter().catch(() => {});
      refreshTopics()
        .then((overview) => {
          if (u.what !== "nothing") reload().catch(() => {});
          if (u.what === "grouped") {
            setTopicFilter(null);
            const count = overview.themes.reduce((n, t) => n + t.topics.length, 0);
            setNotice({
              kind: "info",
              text: `Your bookmarks are grouped into ${formatNumber(count)} topics in ${overview.themes.length} themes. See them under Topics, or as a map (Map, at the top).`,
            });
          }
        })
        .catch(() => {});
    });
    return () => {
      sub.then((un) => un());
    };
  }, [refreshTopics, reload, refreshWriter]);

  // The browsers' bookmark files changed while the app is open.
  useEffect(() => {
    const sub = onBookmarksChanged((c) => {
      reload().catch(() => {});
      understandIfReady().catch(() => {});
      if (c.newBookmarks > 0) {
        setNotice({
          kind: "info",
          text: `${formatNumber(c.newBookmarks)} new ${c.newBookmarks === 1 ? "bookmark" : "bookmarks"} from your browsers.`,
        });
      }
    });
    return () => {
      sub.then((un) => un());
    };
  }, [reload, understandIfReady]);

  // Live updates from the AI.
  useEffect(() => {
    const progressSub = onUnderstandProgress((p) => {
      setAiRunning(true);
      setAiProgress(p);
    });
    const finishedSub = onUnderstandFinished((f) => {
      setAiRunning(false);
      setAiProgress(null);
      const summary = understandSummary(f);
      if (summary && (!quietAiRun.current || summary.kind === "error")) setNotice(summary);
      quietAiRun.current = false;
      const missed = aiMissedSome.current;
      aiMissedSome.current = false;
      if (missed && !f.error && !f.cancelled) understandIfReady().catch(() => {});
      else refreshAi().catch(() => {});
      // The app now places the new bookmarks into topics (or groups them the first time).
      refreshTopics().catch(() => {});
    });
    return () => {
      progressSub.then((un) => un());
      finishedSub.then((un) => un());
    };
  }, [refreshAi, refreshTopics, understandIfReady]);

  // Searching by meaning needs understood bookmarks.
  useEffect(() => {
    if (ai && ai.understood === 0) setByMeaning(false);
  }, [ai]);

  // Search by meaning: ask the AI once typing pauses.
  useEffect(() => {
    const q = query.trim();
    if (!byMeaning || q.length < 2) {
      setMeaning(null);
      return;
    }
    let stale = false;
    const timer = setTimeout(async () => {
      setMeaningBusy(true);
      try {
        const matches = await api.searchByMeaning(q, MEANING_RESULTS);
        if (!stale) setMeaning({ query: q, scores: new Map(matches.map((m) => [m.id, m.score])) });
      } catch (e) {
        if (!stale) setNotice({ kind: "error", text: String(e) });
      } finally {
        if (!stale) setMeaningBusy(false);
      }
    }, 350);
    return () => {
      stale = true;
      clearTimeout(timer);
      setMeaningBusy(false);
    };
  }, [query, byMeaning]);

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
      // The summary already says what broke.
      api.markBrokenSeen().then(refreshBackground).catch(() => {});
      // The check read what the pages say: the AI can now understand them better.
      understandIfReady().catch(() => {});
    });
    return () => {
      progressSub.then((un) => un());
      finishedSub.then((un) => un());
    };
  }, [reload, understandIfReady, refreshBackground]);

  // A newer version of BookmarkMap: offer it, and show the download.
  useEffect(() => {
    api
      .foundUpdate()
      .then((u) => u && offerUpdate(u))
      .catch(() => {});
    const availableSub = onUpdateAvailable(offerUpdate);
    const progressSub = onUpdateProgress(setUpdating);
    return () => {
      availableSub.then((un) => un());
      progressSub.then((un) => un());
    };
  }, [offerUpdate]);

  // Rechecks in the background: say when links stopped working.
  useEffect(() => {
    refreshBackground()
      .then((status) => {
        if (status.newlyBroken > 0) showBroken(status.newlyBroken);
      })
      .catch(() => {});
    const sub = onBackgroundCheck((round) => {
      refreshBackground().catch(() => {});
      reload().catch(() => {});
      // New links were read for the first time: the AI can understand them.
      understandIfReady().catch(() => {});
      if (round.newlyBroken > 0) showBroken(round.newlyBroken);
    });
    return () => {
      sub.then((un) => un());
    };
  }, [refreshBackground, showBroken, reload, understandIfReady]);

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
      understandIfReady().catch(() => {});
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

  const regroup = async () => {
    setNotice(null);
    try {
      await api.regroupTopics();
      await refreshTopics();
    } catch (e) {
      setNotice({ kind: "error", text: String(e) });
    }
  };

  /** Saves what changed in the settings screen. */
  const changeSettings = async (next: Settings) => {
    const before = settings;
    setSettings(next);
    try {
      if (next.archiveLookup !== before.archiveLookup) await api.setArchiveLookup(next.archiveLookup);
      if (next.watchBrowsers !== before.watchBrowsers) await api.setWatchBrowsers(next.watchBrowsers);
      if (next.recheckDays !== before.recheckDays) await api.setRecheckDays(next.recheckDays);
      if (next.backgroundChecks !== before.backgroundChecks) {
        await api.setBackgroundChecks(next.backgroundChecks);
        refreshBackground().catch(() => {});
      }
      if (next.keepInTray !== before.keepInTray) await api.setKeepInTray(next.keepInTray);
      if (next.checkUpdates !== before.checkUpdates) await api.setCheckUpdates(next.checkUpdates);
    } catch (e) {
      setSettings(before);
      setNotice({ kind: "error", text: String(e) });
    }
  };

  const sourceById = useMemo(() => new Map(sources.map((s) => [s.id, s])), [sources]);

  const meaningActive = byMeaning && meaning !== null;

  const topicIndex = useMemo(() => indexTopics(topics), [topics]);
  const topicCounts = useMemo(() => countTopics(bookmarks, topicIndex), [bookmarks, topicIndex]);

  const visible = useMemo(() => {
    const now = Date.now();
    const inTopic = (b: BookmarkItem) =>
      matchesTopic(b, topicFilter, topicIndex) &&
      matchesAge(b.addedAt, ageFilter, now) &&
      (sourceFilter === null || b.locations.some((l) => l.sourceId === sourceFilter));
    if (byMeaning && meaning) {
      const score = (b: BookmarkItem) => meaning.scores.get(b.id) ?? -1;
      return bookmarks
        .filter((b) => meaning.scores.has(b.id) && matchesHealth(b.health, healthFilter) && inTopic(b))
        .sort((a, b) => score(b) - score(a));
    }
    const words = deferredQuery.toLowerCase().split(/\s+/).filter(Boolean);
    const matches = (b: BookmarkItem) => {
      if (!matchesHealth(b.health, healthFilter) || !inTopic(b)) return false;
      if (words.length === 0 || byMeaning) return true;
      const topic = b.topicId !== null ? topicIndex.get(b.topicId) : undefined;
      const haystack = [
        b.title,
        b.url,
        b.summary ?? "",
        topic ? topic.topic.keywords.join(" ") : "",
        ...b.locations.map((l) => l.folderPath),
        ...b.locations.map((l) => sourceById.get(l.sourceId)?.browserLabel ?? ""),
      ]
        .join(" ")
        .toLowerCase();
      return words.every((w) => haystack.includes(w));
    };
    return bookmarks.filter(matches).sort(compare(sort));
  }, [bookmarks, deferredQuery, sort, sourceById, healthFilter, byMeaning, meaning, topicFilter, topicIndex, ageFilter, sourceFilter]);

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
  const filtered =
    deferredQuery !== "" || healthFilter !== "all" || topicFilter !== null || ageFilter !== "any" || sourceFilter !== null;
  // Changes only with the bookmarks, so the map isn't redrawn from scratch on every render.
  const mapNow = useMemo(() => Date.now(), [bookmarks]);
  const placesOf = useCallback(
    (b: BookmarkItem) =>
      b.locations.map((l) => {
        const s = sourceById.get(l.sourceId);
        return `${s ? sourceName(s, sources) : "?"}: ${formatFolder(l.folderPath)}`;
      }),
    [sourceById, sources],
  );
  const bookmarkById = useMemo(() => new Map(bookmarks.map((b) => [b.id, b])), [bookmarks]);
  /** On the map, what the search and filters find stands out. */
  const highlight = useMemo(() => (filtered ? new Set(visible.map((b) => b.id)) : null), [filtered, visible]);
  const nameOfSource = useCallback(
    (id: number) => {
      const s = sourceById.get(id);
      return s ? sourceName(s, sources) : "Your browser";
    },
    [sourceById, sources],
  );
  const showError = useCallback((text: string) => setNotice({ kind: "error", text }), []);
  const canSearchByMeaning = (ai?.understood ?? 0) > 0;

  return (
    <div className="app">
      <header className="topbar">
        <h1 className="brand">BookmarkMap</h1>
        <div className="search-box">
          <input
            className="search"
            type="search"
            placeholder={byMeaning ? "Describe what you're looking for, in any language" : "Search titles, links and folders"}
            value={query}
            onChange={(e) => setQuery(e.currentTarget.value)}
            disabled={bookmarks.length === 0}
          />
          <label
            className={`toggle ${canSearchByMeaning ? "" : "off"}`}
            title={
              canSearchByMeaning
                ? "Finds bookmarks about what you describe, even if they use other words or another language."
                : "Download the AI model (under Understanding) to search by meaning."
            }
          >
            <input
              type="checkbox"
              checked={byMeaning}
              onChange={() => setByMeaning(!byMeaning)}
              disabled={!canSearchByMeaning}
            />
            By meaning
          </label>
        </div>
        <div className="view-switch" role="group" aria-label="View">
          <button className={view === "list" ? "on" : ""} onClick={() => setView("list")} aria-pressed={view === "list"}>
            List
          </button>
          <button
            className={view === "map" ? "on" : ""}
            onClick={() => setView("map")}
            aria-pressed={view === "map"}
            disabled={bookmarks.length === 0}
            title="Your topics as a map: similar topics sit close together"
          >
            Map
          </button>
          <button
            className={view === "folders" ? "on" : ""}
            onClick={() => setView("folders")}
            aria-pressed={view === "folders"}
            disabled={bookmarks.length === 0}
            title="Build your own new folder structure by drag and drop"
          >
            Folders
          </button>
        </div>
        <button className="secondary compact" onClick={() => startCheck(false)} disabled={busy !== null || checking}>
          Check links
        </button>
        <button className="primary" onClick={scan} disabled={busy !== null || checking}>
          {busy ?? "Scan"}
        </button>
        <button
          className="secondary compact icon-button"
          onClick={() => setSettingsOpen(true)}
          aria-label="Settings"
          title="Settings"
        >
          ⚙
        </button>
      </header>

      {checking && (
        <ProgressBar
          text={
            progress
              ? `Checking links… ${formatNumber(progress.done)} of ${formatNumber(progress.total)}` +
                (progress.dead + progress.gone > 0
                  ? ` · ${formatNumber(progress.dead + progress.gone)} broken so far`
                  : "")
              : "Checking links…"
          }
          ratio={progress && progress.total ? progress.done / progress.total : 0}
          onStop={() => api.cancelLinkCheck()}
        />
      )}
      {aiRunning && (
        <ProgressBar
          text={understandProgressText(aiProgress)}
          ratio={aiProgress && aiProgress.total ? aiProgress.done / aiProgress.total : 0}
          onStop={() => api.cancelUnderstanding()}
        />
      )}
      {updating && (
        <ProgressBar
          text={
            updating === "starting"
              ? "Downloading the update…"
              : updating.total !== null && updating.done >= updating.total
                ? "Installing the update… BookmarkMap will restart."
                : `Downloading the update… ${formatBytes(updating.done)}` +
                  (updating.total !== null ? ` of ${formatBytes(updating.total)}` : "")
          }
          ratio={updating !== "starting" && updating.total ? updating.done / updating.total : null}
        />
      )}
      {writer?.running && (
        <ProgressBar
          text={writerProgressText(writerProgress)}
          ratio={writerProgress && writerProgress.total ? writerProgress.done / writerProgress.total : 0}
          onStop={() => api.cancelWriter()}
        />
      )}
      {topics?.running && !aiRunning &&<ProgressBar text="Grouping your bookmarks into topics…" ratio={null} />}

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
                  <span className="source-name" title={s.browser === "saved" ? "Pages saved with BookmarkMap's former browser extension" : s.path}>
                    {sourceName(s, sources)}
                  </span>
                  <span className="count">{formatNumber(s.bookmarkCount)}</span>
                </label>
                {s.lastError && <p className="source-error">{s.lastError}</p>}
                {!s.lastScannedAt && !s.lastError && s.browser !== "saved" && <p className="muted small">Not scanned yet</p>}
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

          <h2 className="section">Clean up</h2>
          <button className="secondary" onClick={() => setExportOpen("general")} disabled={busy !== null || bookmarks.length === 0}>
            Export a cleaned bookmark file…
          </button>
          <p className="muted small hint">
            Without broken links, with new addresses, by folder or by topic, to import into any browser. Your
            browsers' bookmarks stay as they are.
          </p>

          <h2 className="section">Link check</h2>
          <button
            className="secondary"
            onClick={() => startCheck(true)}
            disabled={busy !== null || checking || bookmarks.length === 0}
          >
            Check all links again
          </button>
          <p className="muted small hint">
            “Check links” only checks links that are new or weren't checked in the last {settings.recheckDays} days
            (see Settings).
          </p>
          {background?.enabled && bookmarks.length > 0 && (
            <p className="muted small hint">
              {background.due > 0
                ? `Rechecking in the background, a few at a time: ${formatNumber(background.due)} ${
                    background.due === 1 ? "link is" : "links are"
                  } due.`
                : `Rechecking in the background: every link was checked in the last ${settings.recheckDays} days.`}
            </p>
          )}

          <h2 className="section">Understanding</h2>
          {ai && !ai.modelInstalled && !aiRunning && (
            <>
              <p className="muted small">
                An AI model can work out what each bookmark is about, so you can search by meaning and
                see your bookmarks grouped into topics. It runs on this computer: your bookmarks are never
                sent anywhere.
              </p>
              <button className="secondary" onClick={() => startUnderstanding(false)} disabled={busy !== null}>
                Download AI model ({formatBytes(ai.downloadBytes)})
              </button>
              <p className="muted small hint">
                A one-time download from Hugging Face, where the model (multilingual-e5-small) is
                published.
              </p>
            </>
          )}
          {ai && ai.modelInstalled && (
            <>
              <p className="small">
                {formatNumber(ai.understood)} of {formatNumber(ai.understood + ai.pending)} bookmarks
                understood
              </p>
              {ai.pending > 0 && !aiRunning && (
                <button className="secondary" onClick={() => startUnderstanding(false)} disabled={busy !== null}>
                  Understand {formatNumber(ai.pending)} new or changed
                </button>
              )}
              <p className="muted small hint">
                Works best after “Check links”, which also reads what each page says about itself. After
                that, new bookmarks are understood automatically.
              </p>
            </>
          )}

          {ai?.modelInstalled && writer && (
            <>
              <h2 className="section">Topic names</h2>
              {!writer.modelInstalled && !writer.running && (
                <>
                  <p className="muted small">
                    A second AI model can name your topics in plain English (“Pasta recipes” instead of
                    “pasta · rezept · sauce”) and write a one-sentence summary of a bookmark when you open it.
                    It also runs on this computer.
                  </p>
                  <button className="secondary" onClick={() => startWriter(true)} disabled={busy !== null}>
                    Download writing AI ({formatBytes(writer.downloadBytes)})
                  </button>
                  <p className="muted small hint">
                    A one-time download from Hugging Face (Qwen3-1.7B). While it writes, it uses about 1.5 GB
                    of memory and keeps the processor busy.
                  </p>
                </>
              )}
              {writer.modelInstalled && (
                <>
                  <p className="small">
                    {formatNumber(writer.named)} of {formatNumber(writer.topics)} topics named by the AI
                  </p>
                  {writer.named < writer.topics && !writer.running && (
                    <button className="secondary" onClick={() => startWriter(false)} disabled={busy !== null}>
                      Name {formatNumber(writer.topics - writer.named)} topics
                    </button>
                  )}
                  <p className="muted small hint">
                    New topics are named after each regrouping. Open a bookmark on the map for its summary.
                  </p>
                </>
              )}
            </>
          )}

          <h2 className="section">Topics</h2>
          <TopicsPanel
            topics={topics}
            counts={topicCounts}
            filter={topicFilter}
            onFilter={setTopicFilter}
            onRegroup={regroup}
            modelInstalled={ai?.modelInstalled ?? false}
            disabled={busy !== null || aiRunning}
          />
        </aside>

        <SettingsDialog
          open={settingsOpen}
          onClose={() => setSettingsOpen(false)}
          settings={settings}
          onChange={changeSettings}
          writerInstalled={writer?.modelInstalled ?? false}
          writerBusy={writer?.running ?? false}
          onRemoveWriter={removeWriter}
          onInstallUpdate={() => {
            setSettingsOpen(false);
            installUpdate();
          }}
          updating={updating !== null}
        />
        <ExportDialog
          open={exportOpen !== false}
          newFolders={exportOpen === "plan"}
          onClose={() => setExportOpen(false)}
          bookmarks={bookmarks}
          shown={filtered ? visible : null}
          onDone={(text) => {
            setNotice({ kind: "info", text });
            setFolderExports((n) => n + 1);
          }}
          onError={(text) => setNotice({ kind: "error", text })}
        />
        <main className={`main ${view !== "list" && bookmarks.length > 0 ? "map-mode" : ""}`}>
          {notice && (
            <div className={`notice ${notice.kind}`} role="status">
              <span>{notice.text}</span>
              {notice.action && (
                <button
                  className="link notice-action"
                  onClick={() => {
                    notice.action!.run();
                    setNotice(null);
                  }}
                >
                  {notice.action.label}
                </button>
              )}
              <button
                className="link"
                onClick={() => {
                  notice.onDismiss?.();
                  setNotice(null);
                }}
                aria-label="Dismiss"
              >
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
                {topicFilter && (
                  <span className="filter-chip">
                    <span className="filter-chip-text">{filterLabel(topicFilter, topicIndex, topics)}</span>
                    <button className="link" onClick={() => setTopicFilter(null)} aria-label="Show all topics">
                      ✕
                    </button>
                  </span>
                )}
                {meaningActive ? (
                  <span>
                    {`The ${formatNumber(visible.length)} bookmarks closest in meaning to “${meaning.query}”, best first`}
                    {meaningBusy && " · searching…"}
                  </span>
                ) : (
                  <span>
                    {filtered && !byMeaning
                      ? `${formatNumber(visible.length)} of ${formatNumber(stats.total)} bookmarks`
                      : `${formatNumber(stats.total)} bookmarks`}
                    {stats.inSeveralPlaces > 0 &&
                      ` · ${formatNumber(stats.inSeveralPlaces)} saved in more than one place`}
                    {stats.oldestYear && ` · oldest from ${stats.oldestYear}`}
                    {stats.checked > 0 && ` · ${formatNumber(stats.problems)} broken`}
                    {byMeaning && meaningBusy && " · searching…"}
                  </span>
                )}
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
                    aria-label="Filter by age"
                    value={ageFilter}
                    onChange={(e) => setAgeFilter(e.currentTarget.value as AgeFilter)}
                  >
                    {AGE_FILTERS.map((f) => (
                      <option key={f.value} value={f.value}>
                        {f.label}
                      </option>
                    ))}
                  </select>
                  {sources.length > 1 && (
                    <select
                      aria-label="Filter by browser"
                      value={sourceFilter ?? ""}
                      onChange={(e) => setSourceFilter(e.currentTarget.value === "" ? null : Number(e.currentTarget.value))}
                    >
                      <option value="">All browsers</option>
                      {sources.map((s) => (
                        <option key={s.id} value={s.id}>
                          {sourceName(s, sources)}
                        </option>
                      ))}
                    </select>
                  )}
                  {view === "list" && (
                    <select
                      aria-label="Sort"
                      value={sort}
                      onChange={(e) => setSort(e.currentTarget.value as SortKey)}
                      disabled={meaningActive}
                      title={meaningActive ? "Sorted by how closely they match" : undefined}
                    >
                      <option value="newest">Newest first</option>
                      <option value="oldest">Oldest first</option>
                      <option value="title">Title</option>
                      <option value="site">Website</option>
                    </select>
                  )}
                </div>
              </div>

              {view === "folders" ? (
                <FoldersView
                  bookmarks={bookmarks}
                  highlight={highlight}
                  canPropose={topicIndex.size > 0}
                  switchedOff={sources.filter((s) => !s.enabled && s.bookmarkCount > 0).map((s) => sourceName(s, sources))}
                  placesOf={placesOf}
                  nameOfSource={nameOfSource}
                  onOpen={openLink}
                  onExport={() => setExportOpen("plan")}
                  onError={showError}
                  exports={folderExports}
                />
              ) : view === "map" ? (
                mapData && mapData.topics.length > 0 ? (
                  <MapView
                    data={mapData}
                    bookmarks={bookmarkById}
                    highlight={highlight}
                    onOpen={openLink}
                    onShowTopic={(id) => {
                      setTopicFilter({ kind: "topic", id });
                      setView("list");
                    }}
                    onSetWorks={setLinkWorks}
                    placesOf={placesOf}
                    now={mapNow}
                    writerInstalled={writer?.modelInstalled ?? false}
                  />
                ) : (
                  <div className="map-empty muted">
                    <p>
                      {mapData === null
                        ? "Loading the map…"
                        : "The map shows your bookmarks grouped by what they are about. Group them into topics first: see Topics on the left."}
                    </p>
                  </div>
                )
              ) : (
              <div className="list" role="list">
                {visible.map((b) => (
                  <Row
                    key={b.id}
                    bookmark={b}
                    sources={sources}
                    sourceById={sourceById}
                    topicIndex={topicIndex}
                    onTopic={(id) => setTopicFilter({ kind: "topic", id })}
                    onSetWorks={setLinkWorks}
                    now={now}
                  />
                ))}
                {visible.length === 0 && <p className="muted empty-search">No bookmarks match.</p>}
              </div>
              )}
            </>
          )}
        </main>
      </div>
    </div>
  );
}

interface ProgressBarProps {
  text: string;
  /** 0 to 1, or null when how far along is unknown. */
  ratio: number | null;
  onStop?: () => void;
}

function ProgressBar({ text, ratio, onStop }: ProgressBarProps) {
  return (
    <div className="progress" role="status">
      <div className="progress-text">{text}</div>
      <div className="progress-track" aria-hidden>
        {ratio === null ? (
          <div className="progress-fill unknown" />
        ) : (
          <div className="progress-fill" style={{ width: `${Math.min(1, ratio) * 100}%` }} />
        )}
      </div>
      {onStop && (
        <button className="link" onClick={onStop}>
          Stop
        </button>
      )}
    </div>
  );
}

interface RowProps {
  bookmark: BookmarkItem;
  sources: SourceInfo[];
  sourceById: Map<number, SourceInfo>;
  topicIndex: TopicIndex;
  onTopic: (topicId: number) => void;
  onSetWorks: (b: BookmarkItem, works: boolean) => void;
  now: number;
}

function Row({ bookmark: b, sources, sourceById, topicIndex, onTopic, onSetWorks, now }: RowProps) {
  const topic = b.topicId !== null ? topicIndex.get(b.topicId)?.topic : undefined;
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
                {h.rescueIsHome ? "website's home page" : "try shorter link"}
              </button>
            </>
          )}
          {h && isGone(h.status) && (
            <>
              {" · "}
              <button
                className="link"
                title={`Opens a DuckDuckGo search for “${searchWords(b)}” in your browser`}
                onClick={() => openLink(searchUrl(b))}
              >
                {siteStillWorks(b) ? "search this website" : "search the web"}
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
          {h && isGone(h.status) && (
            <>
              {" · "}
              <button
                className="link"
                title="Counts this link as working from now on, whatever later checks say"
                onClick={() => onSetWorks(b, true)}
              >
                this link works
              </button>
            </>
          )}
          {h && h.foundStatus !== null && (
            <>
              {" · you said this works "}
              <button
                className="link"
                title={`Shows what the last check found again: ${STATUS_LABEL[h.foundStatus]}`}
                onClick={() => onSetWorks(b, false)}
              >
                undo
              </button>
            </>
          )}
        </span>
        {b.summary && (
          <span className="about" title={b.summary}>
            {b.summary}
          </span>
        )}
      </div>
      <div className="cell-place">
        <div className="place-line" title={allPlaces}>
          {firstSource && (
            <>
              <span className="badge">{sourceName(firstSource, sources)}</span>
              <span className="folder">{formatFolder(first.folderPath)}</span>
            </>
          )}
          {b.locations.length > 1 && <span className="more">+{b.locations.length - 1} more</span>}
        </div>
        {topic && (
          <button
            className="topic-tag"
            title={`Topic: ${topic.keywords.join(", ")}\nClick to see this topic's bookmarks`}
            onClick={() => onTopic(topic.id)}
          >
            {topic.name}
          </button>
        )}
      </div>
      <div className="cell-health">
        {h ? (
          <span
            className={`health ${STATUS_TONE[h.status]}`}
            title={
              healthReason(h) +
              (h.brokeAt !== null ? `\nStopped working ${formatDate(h.brokeAt)}` : "") +
              `\nChecked ${formatDate(h.checkedAt)}`
            }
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
