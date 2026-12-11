// Typed wrappers around the Rust commands in src-tauri/src/lib.rs.
// Field names mirror the Rust structs (camelCase via serde).

import { invoke } from "@tauri-apps/api/core";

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

export interface BookmarkItem {
  id: number;
  url: string;
  title: string;
  host: string;
  addedAt: number | null;
  firstSeenAt: number;
  locations: LocationItem[];
}

export const api = {
  listSources: () => invoke<SourceInfo[]>("list_sources"),
  scan: () => invoke<ScanReport>("scan_bookmarks"),
  importFile: (path: string) => invoke<SourceReport>("import_bookmark_file", { path }),
  setSourceEnabled: (id: number, enabled: boolean) =>
    invoke<void>("set_source_enabled", { id, enabled }),
  removeFileSource: (id: number) => invoke<void>("remove_file_source", { id }),
  listBookmarks: () => invoke<BookmarkItem[]>("list_bookmarks"),
};
