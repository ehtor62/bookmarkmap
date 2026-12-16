// Typed wrappers around the Rust commands in src-tauri/src/lib.rs.
// Field names mirror the Rust structs (camelCase via serde).

import { invoke } from "@tauri-apps/api/core";
import { listen, UnlistenFn } from "@tauri-apps/api/event";

export interface SourceInfo {
  id: number;
  browser: string;
  browserLabel: string;
  profile: string;
  path: string;
  isFileImport: boolean;
  enabled: boolean;
  bookmarkCount: number;
  lastScannedAt: number | null;
  lastError: string | null;
}

export interface SourceReport {
  sourceId: number;
  stored: number;
  skipped: number;
  error: string | null;
}

export interface ScanReport {
  sources: SourceReport[];
  newBookmarks: number;
}

export interface LocationItem {
  sourceId: number;
  folderPath: string;
}

export type LinkStatus = "ok" | "redirected" | "soft_dead" | "parked" | "dead" | "unknown";

export interface Health {
  status: LinkStatus;
  httpStatus: number | null;
  finalUrl: string | null;
  reason: string | null;
  rescuedUrl: string | null;
  /** The rescue is only the website's home page, not a nearby page. */
  rescueIsHome: boolean;
  archiveUrl: string | null;
  checkedAt: number;
  /** When it stopped working, if it worked at an earlier check. */
  brokeAt: number | null;
  /** What the latest check found, where the user's "this link works" overrules it. */
  foundStatus: LinkStatus | null;
}

export interface BookmarkItem {
  id: number;
  url: string;
  title: string;
  host: string;
  addedAt: number | null;
  firstSeenAt: number;
  locations: LocationItem[];
  health: Health | null;
  /** What the page says it is about (read during the link check). */
  summary: string | null;
  /** The topic it was grouped into; null if not in a topic (yet). */
  topicId: number | null;
}

export interface Settings {
  archiveLookup: boolean;
  /** Notice changes to the browsers' bookmark files while the app runs. */
  watchBrowsers: boolean;
  /** Links are checked again after this many days. */
  recheckDays: number;
  /** Recheck due links a few at a time while the app runs. */
  backgroundChecks: boolean;
  /** Closing the window keeps the app running in the notification area. */
  keepInTray: boolean;
  /** Look for new versions of BookmarkMap on GitHub once a day. */
  checkUpdates: boolean;
}

/** Starting with Windows. */
export interface AutostartStatus {
  enabled: boolean;
  /** False in a development build, which can't start by itself. */
  available: boolean;
}

/** A newer version of BookmarkMap. */
export interface UpdateInfo {
  version: string;
  currentVersion: string;
  /** What's new, as written in the release. */
  notes: string | null;
}

export interface UpdateProgress {
  done: number;
  total: number | null;
}

export function onUpdateAvailable(handler: (u: UpdateInfo) => void): Promise<UnlistenFn> {
  return listen<UpdateInfo>("update-available", (e) => handler(e.payload));
}

export function onUpdateProgress(handler: (p: UpdateProgress) => void): Promise<UnlistenFn> {
  return listen<UpdateProgress>("update-progress", (e) => handler(e.payload));
}

/** Rechecking links quietly in the background. */
export interface BackgroundStatus {
  enabled: boolean;
  running: boolean;
  /** Links due to be checked. */
  due: number;
  /** Links that stopped working since the user last looked. */
  newlyBroken: number;
  lastRoundAt: number | null;
}

export interface BackgroundRound {
  checked: number;
  newlyBroken: number;
}

export function onBackgroundCheck(handler: (r: BackgroundRound) => void): Promise<UnlistenFn> {
  return listen<BackgroundRound>("background-check-finished", (e) => handler(e.payload));
}

export interface AppStatus {
  version: string;
  databasePath: string;
  schemaVersion: number;
  bookmarkCount: number;
}

/** The browsers' bookmark files changed and were read again. */
export interface BookmarksChanged {
  newBookmarks: number;
}

export function onBookmarksChanged(handler: (c: BookmarksChanged) => void): Promise<UnlistenFn> {
  return listen<BookmarksChanged>("bookmarks-changed", (e) => handler(e.payload));
}

export interface CheckTally {
  done: number;
  total: number;
  ok: number;
  redirected: number;
  gone: number;
  dead: number;
  unknown: number;
  rescued: number;
}

export interface CheckFinished {
  tally: CheckTally;
  cancelled: boolean;
  error: string | null;
}

export interface UnderstandStatus {
  modelInstalled: boolean;
  /** Size of the one-time AI model download. */
  downloadBytes: number;
  /** Bookmarks the AI has worked out the meaning of. */
  understood: number;
  /** New or changed bookmarks still to do. */
  pending: number;
  running: boolean;
}

export type UnderstandPhase = "download" | "understand";

export interface UnderstandProgress {
  phase: UnderstandPhase;
  /** Bytes for the download, bookmarks otherwise. */
  done: number;
  total: number;
}

export interface UnderstandFinished extends UnderstandProgress {
  cancelled: boolean;
  error: string | null;
}

export interface MeaningMatch {
  id: number;
  /** 1 = same meaning. */
  score: number;
}

export function onUnderstandProgress(handler: (p: UnderstandProgress) => void): Promise<UnlistenFn> {
  return listen<UnderstandProgress>("understand-progress", (e) => handler(e.payload));
}

export function onUnderstandFinished(handler: (f: UnderstandFinished) => void): Promise<UnlistenFn> {
  return listen<UnderstandFinished>("understand-finished", (e) => handler(e.payload));
}

// The optional writing AI: names topics and themes, summarises bookmarks.
export interface WriterStatus {
  modelInstalled: boolean;
  downloadBytes: number;
  running: boolean;
  /** Topics with an AI name, of all topics. */
  named: number;
  topics: number;
}

export interface WriterProgress {
  phase: "download" | "naming";
  done: number;
  total: number;
}

export interface WriterFinished {
  phase: "download" | "naming";
  cancelled: boolean;
  error: string | null;
}

export function onWriterProgress(handler: (p: WriterProgress) => void): Promise<UnlistenFn> {
  return listen<WriterProgress>("writer-progress", (e) => handler(e.payload));
}

export function onWriterFinished(handler: (f: WriterFinished) => void): Promise<UnlistenFn> {
  return listen<WriterFinished>("writer-finished", (e) => handler(e.payload));
}

export interface TopicInfo {
  id: number;
  name: string;
  keywords: string[];
}

export interface ThemeInfo {
  id: number;
  name: string;
  keywords: string[];
  topics: TopicInfo[];
}

export interface TopicsOverview {
  themes: ThemeInfo[];
  /** When everything was last grouped; null if never. */
  groupedAt: number | null;
  /** Bookmarks placed into the existing topics since then. */
  addedSince: number;
  understood: number;
  minBookmarks: number;
  running: boolean;
}

export interface TopicsUpdated {
  what: "grouped" | "placed" | "named" | "nothing";
  error: string | null;
}

/** A topic on the map: a bubble, sized by its bookmarks. */
export interface MapTopic {
  id: number;
  themeId: number;
  name: string;
  keywords: string[];
  x: number;
  y: number;
  r: number;
  count: number;
}

/** A line between two topics with similar content; strength 0 to 1. */
export interface MapLink {
  a: number;
  b: number;
  strength: number;
}

/** Where one bookmark sits on the map. */
export interface MapPoint {
  id: number;
  topicId: number | null;
  x: number;
  y: number;
}

export interface MapData {
  /** Coordinates run from 0 to this. */
  size: number;
  themes: ThemeInfo[];
  topics: MapTopic[];
  links: MapLink[];
  points: MapPoint[];
}

/** A folder of the user's own new structure. */
export interface FolderInfo {
  id: number;
  /** Null at the top level. */
  parentId: number | null;
  name: string;
}

export interface FolderItem {
  bookmarkId: number;
  folderId: number;
  /** The user put it there or agreed; otherwise it is the AI's proposal. */
  confirmed: boolean;
}

export interface FolderPlan {
  folders: FolderInfo[];
  items: FolderItem[];
  /** What "Undo" would take back. */
  undo: string | null;
}

export type FolderChange =
  | { kind: "propose" }
  | { kind: "createFolder"; parentId: number | null; name: string }
  | { kind: "renameFolder"; id: number; name: string }
  | { kind: "moveFolder"; id: number; parentId: number | null }
  | { kind: "deleteFolder"; id: number }
  /** Null: back to "not sorted yet". */
  | { kind: "moveItems"; ids: number[]; folderId: number | null }
  | { kind: "confirm"; ids: number[] }
  /** Pairs of bookmark and folder. */
  | { kind: "accept"; items: [number, number][] };

/** A folder for a bookmark that is in none yet. */
export interface FolderSuggestion {
  bookmarkId: number;
  folderId: number;
  /** Many similar bookmarks are in that folder. */
  sure: boolean;
}

/** Whether the exported folders have arrived in a browser. */
export interface ImportStatus {
  /** The exported main folder found in a browser; null before the first import. */
  root: string | null;
  browsers: {
    sourceId: number;
    there: number;
    /** Not there, and broken. */
    broken: number;
    /** Bookmarks that are not there and would be lost with the old folders. */
    missing: number[];
    /** Bookmarks this browser has outside the new main folder. */
    outside: number;
  }[];
  /** A main folder name for the next export that no browser has yet. */
  nextRoot: string;
}

/** "plan": the user's own new folders, inside one main folder. */
export type ExportArrange = "folders" | "topics" | "plan";

export interface ExportOptions {
  arrange: ExportArrange;
  leaveOutBroken: boolean;
  useNewAddresses: boolean;
  /** Only these bookmarks; null for all. */
  ids: number[] | null;
  /** The main folder's name, for "plan". */
  root: string | null;
}

export interface ExportReport {
  exported: number;
  leftOutBroken: number;
  newAddresses: number;
}

export function onTopicsUpdated(handler: (u: TopicsUpdated) => void): Promise<UnlistenFn> {
  return listen<TopicsUpdated>("topics-updated", (e) => handler(e.payload));
}

export function onCheckProgress(handler: (t: CheckTally) => void): Promise<UnlistenFn> {
  return listen<CheckTally>("link-check-progress", (e) => handler(e.payload));
}

export function onCheckFinished(handler: (f: CheckFinished) => void): Promise<UnlistenFn> {
  return listen<CheckFinished>("link-check-finished", (e) => handler(e.payload));
}

export const api = {
  listSources: () => invoke<SourceInfo[]>("list_sources"),
  scan: () => invoke<ScanReport>("scan_bookmarks"),
  importFile: (path: string) => invoke<SourceReport>("import_bookmark_file", { path }),
  setSourceEnabled: (id: number, enabled: boolean) =>
    invoke<void>("set_source_enabled", { id, enabled }),
  removeFileSource: (id: number) => invoke<void>("remove_file_source", { id }),
  listBookmarks: () => invoke<BookmarkItem[]>("list_bookmarks"),
  getSettings: () => invoke<Settings>("get_settings"),
  appStatus: () => invoke<AppStatus>("app_status"),
  setArchiveLookup: (enabled: boolean) => invoke<void>("set_archive_lookup", { enabled }),
  setWatchBrowsers: (enabled: boolean) => invoke<void>("set_watch_browsers", { enabled }),
  setRecheckDays: (days: number) => invoke<void>("set_recheck_days", { days }),
  setBackgroundChecks: (enabled: boolean) => invoke<void>("set_background_checks", { enabled }),
  setKeepInTray: (enabled: boolean) => invoke<void>("set_keep_in_tray", { enabled }),
  /** Null on systems where BookmarkMap can't start by itself. */
  autostartStatus: () => invoke<AutostartStatus | null>("autostart_status"),
  /** Switching it on also switches on "keep running when the window is closed". */
  setAutostart: (enabled: boolean) => invoke<void>("set_autostart", { enabled }),
  backgroundCheckStatus: () => invoke<BackgroundStatus>("background_check_status"),
  setCheckUpdates: (enabled: boolean) => invoke<void>("set_check_updates", { enabled }),
  /** Asks GitHub for a newer version; null when this is the newest. */
  checkForUpdate: () => invoke<UpdateInfo | null>("check_for_update"),
  /** A newer version found by an earlier check. */
  foundUpdate: () => invoke<UpdateInfo | null>("found_update"),
  /** Downloads and installs the newer version; BookmarkMap then restarts. */
  installUpdate: () => invoke<void>("install_update"),
  /** The user has seen the links that stopped working. */
  markBrokenSeen: () => invoke<void>("mark_broken_seen"),
  /** Writes a cleaned bookmark file to `path`, which the user picked. */
  exportBookmarks: (path: string, options: ExportOptions) => invoke<ExportReport>("export_bookmarks", { path, options }),
  /** The user's own new folders and what is in them. */
  folderPlan: () => invoke<FolderPlan>("folder_plan"),
  changeFolderPlan: (change: FolderChange) => invoke<FolderPlan>("change_folder_plan", { change }),
  undoFolderPlan: () => invoke<FolderPlan>("undo_folder_plan"),
  folderSuggestions: () => invoke<FolderSuggestion[]>("folder_suggestions"),
  /** `today`: YYYY-MM-DD, for the next main folder's name. */
  folderImportStatus: (today: string) => invoke<ImportStatus>("folder_import_status", { today }),
  /** Returns how many links will be checked. */
  startLinkCheck: (recheckAll: boolean) => invoke<number>("start_link_check", { recheckAll }),
  cancelLinkCheck: () => invoke<void>("cancel_link_check"),
  /** Says a link works although checks call it broken, or takes that back. */
  setLinkWorks: (bookmarkId: number, works: boolean) => invoke<void>("set_link_works", { bookmarkId, works }),
  linkCheckRunning: () => invoke<boolean>("link_check_running"),
  understandingStatus: () => invoke<UnderstandStatus>("understanding_status"),
  writerStatus: () => invoke<WriterStatus>("writer_status"),
  /** Downloads the writing AI if `download`, then names unnamed topics. */
  startWriter: (download: boolean) => invoke<void>("start_writer", { download }),
  cancelWriter: () => invoke<void>("cancel_writer"),
  removeWriter: () => invoke<void>("remove_writer"),
  /** One sentence by the writing AI; null if the page gave too little text. */
  bookmarkSummary: (id: number) => invoke<string | null>("bookmark_summary", { id }),
  /** Downloads the AI model first if needed: only call after the user agreed. */
  startUnderstanding: () => invoke<void>("start_understanding"),
  cancelUnderstanding: () => invoke<void>("cancel_understanding"),
  searchByMeaning: (query: string, limit: number) =>
    invoke<MeaningMatch[]>("search_by_meaning", { query, limit }),
  topicsOverview: () => invoke<TopicsOverview>("topics_overview"),
  /** Groups everything afresh; the result arrives as a "topics-updated" event. */
  regroupTopics: () => invoke<void>("regroup_topics"),
  topicMap: () => invoke<MapData>("topic_map"),
};
