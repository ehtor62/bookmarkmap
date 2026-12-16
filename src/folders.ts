import { BookmarkItem, FolderInfo, FolderItem } from "./api";

/** What the folders screen lists: a folder (with everything inside), or one of the special lists. */
export type Place = "all" | "none" | "missing" | number;

export interface FolderNode extends FolderInfo {
  children: FolderNode[];
  depth: number;
}

export interface FolderTree {
  top: FolderNode[];
  byId: Map<number, FolderNode>;
}

const byName = (a: FolderInfo, b: FolderInfo) => a.name.localeCompare(b.name, undefined, { numeric: true });

/** The folders as a tree, sorted by name on every level. */
export function buildTree(folders: FolderInfo[]): FolderTree {
  const byId = new Map<number, FolderNode>(folders.map((f) => [f.id, { ...f, children: [], depth: 0 }]));
  const top: FolderNode[] = [];
  for (const f of byId.values()) {
    const parent = f.parentId === null ? undefined : byId.get(f.parentId);
    (parent ? parent.children : top).push(f);
  }
  const finish = (nodes: FolderNode[], depth: number) => {
    nodes.sort(byName);
    for (const n of nodes) {
      n.depth = depth;
      finish(n.children, depth + 1);
    }
  };
  finish(top, 0);
  return { top, byId };
}

/** The folders and everything inside them, in the order the tree shows. */
export function flatten(nodes: FolderNode[]): FolderNode[] {
  return nodes.flatMap((n) => [n, ...flatten(n.children)]);
}

/** Names from the top level down to the folder. */
export function folderPath(tree: FolderTree, id: number): string[] {
  const path: string[] = [];
  let at = tree.byId.get(id);
  while (at) {
    path.unshift(at.name);
    at = at.parentId === null ? undefined : tree.byId.get(at.parentId);
  }
  return path;
}

/** Whether a folder can go into `parentId` (null: the top level): not where it is, nor into itself. */
export function canDropFolder(tree: FolderTree, id: number, parentId: number | null): boolean {
  const folder = tree.byId.get(id);
  if (!folder || folder.parentId === parentId) return false;
  return parentId === null || !flatten([folder]).some((f) => f.id === parentId);
}

export interface FolderCounts {
  /** Per folder, with its subfolders: all bookmarks, and those the user hasn't checked. */
  folder: Map<number, { total: number; open: number }>;
  /** Bookmarks in no folder. */
  none: number;
}

export function countFolders(
  bookmarks: BookmarkItem[],
  folderOf: Map<number, FolderItem>,
  tree: FolderTree,
): FolderCounts {
  const counts: FolderCounts = { folder: new Map(), none: 0 };
  for (const b of bookmarks) {
    const item = folderOf.get(b.id);
    if (!item) {
      counts.none += 1;
      continue;
    }
    let at = tree.byId.get(item.folderId);
    while (at) {
      const c = counts.folder.get(at.id) ?? { total: 0, open: 0 };
      c.total += 1;
      if (!item.confirmed) c.open += 1;
      counts.folder.set(at.id, c);
      at = at.parentId === null ? undefined : tree.byId.get(at.parentId);
    }
  }
  return counts;
}

/** Today as YYYY-MM-DD, in local time. */
export function todayText(now = new Date()): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${now.getFullYear()}-${two(now.getMonth() + 1)}-${two(now.getDate())}`;
}
