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
}

export interface Settings {
  archiveLookup: boolean;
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
  setArchiveLookup: (enabled: boolean) => invoke<void>("set_archive_lookup", { enabled }),
  /** Returns how many links will be checked. */
  startLinkCheck: (recheckAll: boolean) => invoke<number>("start_link_check", { recheckAll }),
  cancelLinkCheck: () => invoke<void>("cancel_link_check"),
  linkCheckRunning: () => invoke<boolean>("link_check_running"),
  understandingStatus: () => invoke<UnderstandStatus>("understanding_status"),
  /** Downloads the AI model first if needed: only call after the user agreed. */
  startUnderstanding: () => invoke<void>("start_understanding"),
  cancelUnderstanding: () => invoke<void>("cancel_understanding"),
  searchByMeaning: (query: string, limit: number) =>
    invoke<MeaningMatch[]>("search_by_meaning", { query, limit }),
};
