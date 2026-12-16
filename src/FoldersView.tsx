import { DragEvent, KeyboardEvent, MouseEvent, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api, BookmarkItem, FolderChange, FolderPlan, FolderSuggestion, ImportStatus } from "./api";
import {
  buildTree,
  canDropFolder,
  countFolders,
  FolderNode,
  flatten,
  folderPath,
  Place,
  todayText,
} from "./folders";
import { formatNumber } from "./format";
import { matchesHealth, STATUS_LABEL, STATUS_TONE } from "./health";

interface FoldersViewProps {
  bookmarks: BookmarkItem[];
  /** What the search and filters find; null without any. */
  highlight: Set<number> | null;
  /** Bookmarks are grouped into topics, which the AI's proposal is made from. */
  canPropose: boolean;
  /** Switched-off browsers, whose bookmarks a proposal leaves out. */
  switchedOff: string[];
  placesOf: (b: BookmarkItem) => string[];
  nameOfSource: (id: number) => string;
  onOpen: (url: string) => void;
  onExport: () => void;
  onError: (text: string) => void;
  /** Goes up after an export, so the import is looked for again. */
  exports: number;
}

/** What is being dragged. */
type Drag = { kind: "items"; ids: number[] } | { kind: "folder"; id: number };

/** More rows than this are only shown on request, so big folders stay quick. */
const PAGE = 300;
/** A closed folder opens when something is held over it this long. */
const OPEN_AFTER_MS = 700;

const plural = (n: number) => `${formatNumber(n)} ${n === 1 ? "bookmark" : "bookmarks"}`;

/**
 * The user's own new folder structure: proposed by the AI, corrected by drag
 * and drop, and exported as one folder for the browser.
 */
export function FoldersView({
  bookmarks,
  highlight,
  canPropose,
  switchedOff,
  placesOf,
  nameOfSource,
  onOpen,
  onExport,
  onError,
  exports,
}: FoldersViewProps) {
  const [plan, setPlan] = useState<FolderPlan | null>(null);
  const [status, setStatus] = useState<ImportStatus | null>(null);
  const [place, setPlace] = useState<Place>("all");
  const [open, setOpen] = useState<Set<number>>(new Set());
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [limit, setLimit] = useState(PAGE);
  const [suggestions, setSuggestions] = useState<Map<number, FolderSuggestion> | null>(null);
  const [editing, setEditing] = useState<{ id: number | null; parentId: number | null; name: string } | null>(null);
  const [confirmReplace, setConfirmReplace] = useState(false);
  /** Known at once, so even a very quick drop counts; the state below only draws. */
  const dragged = useRef<Drag | null>(null);
  const [drag, setDrag] = useState<Drag | null>(null);
  const [over, setOver] = useState<number | "none" | "top" | null>(null);
  /** Where a Shift+click selection starts. */
  const anchor = useRef<number | null>(null);
  const openTimer = useRef<number | undefined>(undefined);
  /** Changes go one after the other, so an older answer never wins. */
  const queue = useRef<Promise<unknown>>(Promise.resolve());

  const enqueue = useCallback(
    (work: () => Promise<FolderPlan>) => {
      const result = queue.current.then(async () => {
        try {
          const next = await work();
          setPlan(next);
          return next;
        } catch (e) {
          onError(String(e));
          return null;
        }
      });
      queue.current = result;
      return result;
    },
    [onError],
  );
  const change = useCallback((c: FolderChange) => enqueue(() => api.changeFolderPlan(c)), [enqueue]);

  // Load, and again when the bookmarks change: the app may have sorted new ones.
  useEffect(() => {
    enqueue(() => api.folderPlan());
    api.folderImportStatus(todayText()).then(setStatus).catch(() => setStatus(null));
  }, [enqueue, bookmarks, exports]);

  const tree = useMemo(() => buildTree(plan?.folders ?? []), [plan]);
  const folderOf = useMemo(
    () => new Map((plan?.items ?? []).map((i) => [i.bookmarkId, i] as const)),
    [plan],
  );
  const missing = useMemo(() => new Set(status?.browsers.flatMap((b) => b.missing) ?? []), [status]);
  const shown = useMemo(
    () => (highlight ? bookmarks.filter((b) => highlight.has(b.id)) : bookmarks),
    [bookmarks, highlight],
  );
  const counts = useMemo(() => countFolders(shown, folderOf, tree), [shown, folderOf, tree]);
  const checked = useMemo(() => bookmarks.filter((b) => folderOf.get(b.id)?.confirmed).length, [bookmarks, folderOf]);

  // The folder may be gone (removed, or undone).
  const folder = typeof place === "number" ? tree.byId.get(place) : undefined;
  useEffect(() => {
    if (plan && typeof place === "number" && !tree.byId.has(place)) setPlace("all");
  }, [plan, place, tree]);

  const needsSuggestions = place === "none" || place === "all" || place === "missing";
  const unsortedCount = bookmarks.length - bookmarks.filter((b) => folderOf.has(b.id)).length;
  useEffect(() => {
    if (!plan || plan.items.length === 0 || unsortedCount === 0 || !needsSuggestions) {
      setSuggestions(null);
      return;
    }
    let current = true;
    api
      .folderSuggestions()
      .then((s) => current && setSuggestions(new Map(s.map((x) => [x.bookmarkId, x]))))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [plan, unsortedCount, needsSuggestions]);

  /** The bookmarks of the chosen place, those to look at first on top. */
  const rows = useMemo(() => {
    const inside = folder ? new Set(flatten([folder]).map((f) => f.id)) : null;
    const list = shown.filter((b) => {
      const at = folderOf.get(b.id)?.folderId;
      if (place === "all") return true;
      if (place === "none") return at === undefined;
      if (place === "missing") return missing.has(b.id);
      return at !== undefined && (inside?.has(at) ?? false);
    });
    const rank = (b: BookmarkItem) => {
      if (place === "none") return suggestions?.get(b.id)?.sure ? 0 : 1;
      return folderOf.get(b.id)?.confirmed ? 1 : 0;
    };
    return list
      .map((b) => ({ b, rank: rank(b), title: b.title || b.url }))
      .sort((x, y) => x.rank - y.rank || x.title.localeCompare(y.title))
      .map((x) => x.b);
  }, [shown, folderOf, place, folder, suggestions, missing]);

  useEffect(() => {
    setSelected(new Set());
    setLimit(PAGE);
    anchor.current = null;
    setConfirmReplace(false);
  }, [place, highlight]);

  const undo = useCallback(() => enqueue(() => api.undoFolderPlan()), [enqueue]);
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      const typing = e.target instanceof HTMLInputElement && e.target.type !== "checkbox";
      if (typing || document.querySelector("dialog[open]")) return;
      if ((e.ctrlKey || e.metaKey) && !e.shiftKey && e.key.toLowerCase() === "z") {
        e.preventDefault();
        undo();
      } else if (e.key === "Escape") setSelected(new Set());
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [undo]);

  if (!plan) return <div className="map-empty muted">Loading your folders…</div>;

  const saveName = async () => {
    if (!editing) return;
    const { id, parentId, name } = editing;
    setEditing(null);
    if (name.trim() === "") return;
    if (id !== null) {
      if (tree.byId.get(id)?.name !== name.trim()) await change({ kind: "renameFolder", id, name });
      return;
    }
    const known = new Set(plan.folders.map((f) => f.id));
    const next = await change({ kind: "createFolder", parentId, name });
    if (parentId !== null) setOpen((o) => new Set(o).add(parentId));
    const made = next?.folders.find((f) => !known.has(f.id));
    // Stay with the bookmarks that are about to be moved into it.
    if (made && selected.size === 0) setPlace(made.id);
  };
  const nameInput = editing && (
    <input
      className="folder-name-input"
      autoFocus
      aria-label="Folder name"
      placeholder="Folder name"
      value={editing.name}
      maxLength={100}
      onChange={(e) => setEditing({ ...editing, name: e.currentTarget.value })}
      onFocus={(e) => e.currentTarget.select()}
      onBlur={saveName}
      onKeyDown={(e) => {
        if (e.key === "Enter") e.currentTarget.blur();
        if (e.key === "Escape") setEditing(null);
      }}
    />
  );

  const offHint =
    switchedOff.length > 0 &&
    `Bookmarks that are only in ${switchedOff.join(", ")} are not included, because ${
      switchedOff.length === 1 ? "it is" : "they are"
    } switched off under Sources. Switch on what you want to sort first.`;

  if (plan.folders.length === 0) {
    return (
      <div className="folders-start">
        <h2>Your own new folder structure</h2>
        <p>
          The AI proposes folders from your topics, with your bookmarks already in them. You then put things right over
          time by drag and drop.
        </p>
        <p>
          Your browsers' bookmarks stay exactly as they are. When you're happy with the result, you export it as one
          folder and import that into your browser.
        </p>
        <div className="folders-start-buttons">
          <button className="primary" disabled={!canPropose} onClick={() => change({ kind: "propose" })}>
            Propose folders
          </button>
          {editing ? (
            nameInput
          ) : (
            <button className="secondary compact" onClick={() => setEditing({ id: null, parentId: null, name: "" })}>
              Start with an empty folder
            </button>
          )}
          {plan.undo && (
            <button className="link" onClick={undo}>
              Undo: {plan.undo}
            </button>
          )}
        </div>
        {canPropose && offHint && <p className="folders-warning small">{offHint}</p>}
        {!canPropose && (
          <p className="muted small">
            For a proposal, your bookmarks have to be grouped into topics first: see Topics on the left.
          </p>
        )}
      </div>
    );
  }

  // Selecting

  const select = (e: MouseEvent, id: number) => {
    if (e.shiftKey && anchor.current !== null) {
      const ids = rows.map((b) => b.id);
      const [from, to] = [ids.indexOf(anchor.current), ids.indexOf(id)].sort((a, b) => a - b);
      if (from >= 0) setSelected(new Set(ids.slice(from, to + 1)));
      return;
    }
    anchor.current = id;
    const many = e.ctrlKey || e.metaKey || (e.target as HTMLElement).closest(".folder-check") !== null;
    if (many) {
      const next = new Set(selected);
      if (!next.delete(id)) next.add(id);
      setSelected(next);
    } else setSelected(selected.size === 1 && selected.has(id) ? new Set() : new Set([id]));
  };
  const onListKey = (e: KeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "a") {
      e.preventDefault();
      setSelected(new Set(rows.map((b) => b.id)));
    }
  };

  const moveItems = (ids: number[], folderId: number | null) => {
    setSelected(new Set());
    change({ kind: "moveItems", ids, folderId });
  };

  // Dragging

  const startDrag = (e: DragEvent, what: Drag, label: string) => {
    e.stopPropagation();
    dragged.current = what;
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", label);
    const ghost = document.createElement("div");
    ghost.className = "drag-ghost";
    ghost.textContent = label;
    document.body.append(ghost);
    e.dataTransfer.setDragImage(ghost, -12, -4);
    window.setTimeout(() => ghost.remove());
    // Changing the page while the drag starts would cancel it in Chromium.
    window.setTimeout(() => setDrag(dragged.current));
  };
  const endDrag = () => {
    window.clearTimeout(openTimer.current);
    dragged.current = null;
    setDrag(null);
    setOver(null);
  };
  const accepts = (target: number | "none" | "top"): boolean => {
    const what = dragged.current;
    if (!what) return false;
    if (what.kind === "items") return target !== "top";
    return target !== "none" && canDropFolder(tree, what.id, target === "top" ? null : target);
  };
  const dropTarget = (target: number | "none" | "top") => ({
    onDragEnter: () => {
      window.clearTimeout(openTimer.current);
      if (typeof target === "number" && !open.has(target)) {
        openTimer.current = window.setTimeout(() => setOpen((o) => new Set(o).add(target)), OPEN_AFTER_MS);
      }
    },
    onDragOver: (e: DragEvent) => {
      if (!accepts(target)) {
        if (over !== null) setOver(null);
        return;
      }
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      if (over !== target) setOver(target);
    },
    onDrop: (e: DragEvent) => {
      e.preventDefault();
      const what = dragged.current;
      if (what && accepts(target)) {
        const to = typeof target === "number" ? target : null;
        if (what.kind === "items") moveItems(what.ids, to);
        else change({ kind: "moveFolder", id: what.id, parentId: to });
      }
      endDrag();
    },
  });

  const line = (f: FolderNode, depth: number) => {
    const c = counts.folder.get(f.id);
    const expanded = open.has(f.id);
    return (
      <li key={f.id} role="treeitem" aria-expanded={f.children.length > 0 ? expanded : undefined} aria-selected={place === f.id}>
        <div
          className={`folder-line ${place === f.id ? "selected" : ""} ${over === f.id ? "over" : ""}`}
          style={{ paddingLeft: depth * 16 }}
          draggable={editing?.id !== f.id}
          onDragStart={(e) => startDrag(e, { kind: "folder", id: f.id }, f.name)}
          onDragEnd={endDrag}
          {...dropTarget(f.id)}
        >
          {f.children.length > 0 ? (
            <button
              className="disclosure"
              aria-label={expanded ? "Close folder" : "Open folder"}
              onClick={() => {
                const next = new Set(open);
                if (!next.delete(f.id)) next.add(f.id);
                setOpen(next);
              }}
            >
              {expanded ? "▾" : "▸"}
            </button>
          ) : (
            <span className="disclosure" aria-hidden />
          )}
          {editing?.id === f.id ? (
            nameInput
          ) : (
            <button
              className="topic-name folder-name"
              title={folderPath(tree, f.id).join(" › ")}
              onClick={() => setPlace(f.id)}
              onDoubleClick={() => setEditing({ id: f.id, parentId: f.parentId, name: f.name })}
            >
              {f.name}
            </button>
          )}
          {c && c.total > 0 && c.open === 0 && (
            <span className="folder-done" title="You have checked every bookmark in here">
              ✓
            </span>
          )}
          <span className="count">{formatNumber(c?.total ?? 0)}</span>
        </div>
        {(expanded || (editing?.id === null && editing.parentId === f.id)) && (
          <ul role="group">
            {editing?.id === null && editing.parentId === f.id && (
              <li className="folder-line" style={{ paddingLeft: (depth + 1) * 16 + 20 }}>
                {nameInput}
              </li>
            )}
            {expanded && f.children.map((child) => line(child, depth + 1))}
          </ul>
        )}
      </li>
    );
  };

  const special = (target: "all" | "none" | "missing", label: string, n: number, title: string) => (
    <div
      className={`folder-line ${place === target ? "selected" : ""} ${over === target ? "over" : ""}`}
      {...(target === "none" ? dropTarget("none") : {})}
    >
      <span className="disclosure" aria-hidden />
      <button className="topic-name folder-name special" title={title} onClick={() => setPlace(target)}>
        {label}
      </button>
      <span className="count">{formatNumber(n)}</span>
    </div>
  );

  // What the buttons above the list work on: the selection, or everything listed.
  const openIds = (ids: number[]) => ids.filter((id) => folderOf.get(id)?.confirmed === false);
  const toConfirm = openIds(selected.size > 0 ? [...selected] : rows.map((b) => b.id));
  const toAccept = rows
    .filter((b) => (selected.size > 0 ? selected.has(b.id) : place === "none" && suggestions?.get(b.id)?.sure))
    .filter((b) => !folderOf.has(b.id))
    .flatMap((b) => {
      const s = suggestions?.get(b.id);
      return s ? [[b.id, s.folderId] as [number, number]] : [];
    });
  const title = folder
    ? folderPath(tree, folder.id).join(" › ")
    : place === "none"
      ? "Not sorted yet"
      : place === "missing"
        ? "Only in the old folders"
        : "All bookmarks";
  const folderOptions = flatten(tree.top);

  return (
    <div className="folders-view">
      <div className="folders-bar">
        <span className="folders-progress">
          <span className="progress-track" aria-hidden>
            <span
              className="progress-fill"
              style={{ display: "block", width: `${bookmarks.length ? (checked / bookmarks.length) * 100 : 0}%` }}
            />
          </span>
          <span>{formatNumber(checked)} of {formatNumber(bookmarks.length)} checked by you</span>
        </span>
        <button className="secondary compact" onClick={undo} disabled={!plan.undo} title="Ctrl+Z">
          {plan.undo ? `Undo: ${plan.undo}` : "Undo"}
        </button>
        <button className="primary" onClick={onExport}>
          Export for my browser…
        </button>
      </div>

      <div className="folders-columns">
        <div className="folders-tree">
          {special("all", "All bookmarks", shown.length, "Every bookmark, to find and move any of them")}
          {special("none", "Not sorted yet", counts.none, "Bookmarks in no folder. Drop some here to take them out of theirs.")}
          <ul role="tree" aria-label="New folders">
            {tree.top.map((f) => line(f, 0))}
            {editing?.id === null && editing.parentId === null && (
              <li className="folder-line" style={{ paddingLeft: 20 }}>
                {nameInput}
              </li>
            )}
          </ul>
          {drag?.kind === "folder" && tree.byId.get(drag.id)?.parentId !== null && (
            <div className={`folder-top-drop ${over === "top" ? "over" : ""}`} {...dropTarget("top")}>
              Drop here for the top level
            </div>
          )}
          <button
            className="secondary folder-new"
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => setEditing({ id: null, parentId: null, name: "" })}
          >
            + New folder
          </button>
          {confirmReplace ? (
            <div className="folders-replace">
              <p className="small">This replaces all folders here and what you have sorted. You can undo it.</p>
              {offHint && <p className="folders-warning small">{offHint}</p>}
              <button
                className="danger compact"
                onClick={() => {
                  setConfirmReplace(false);
                  change({ kind: "propose" });
                }}
              >
                Start over
              </button>{" "}
              <button className="secondary compact" onClick={() => setConfirmReplace(false)}>
                Keep mine
              </button>
            </div>
          ) : (
            <button className="link small" disabled={!canPropose} onClick={() => setConfirmReplace(true)}>
              New proposal from the AI…
            </button>
          )}
          <Arrival status={status} nameOfSource={nameOfSource} onShowMissing={() => setPlace("missing")} />
        </div>

        <div className="folders-list" onKeyDown={onListKey}>
          <div className="folders-head">
            <h2 title={title}>{title}</h2>
            {folder && (
              <span className="folders-head-actions">
                <button className="link" onClick={() => setEditing({ id: folder.id, parentId: folder.parentId, name: folder.name })}>
                  Rename
                </button>
                <button className="link" onClick={() => setEditing({ id: null, parentId: folder.id, name: "" })}>
                  New subfolder
                </button>
                <button
                  className="link"
                  title={
                    folder.parentId === null
                      ? "Its subfolders stay; bookmarks directly in it become “Not sorted yet”"
                      : "What is in it moves up one level"
                  }
                  onClick={() => {
                    setPlace(folder.parentId ?? "all");
                    change({ kind: "deleteFolder", id: folder.id });
                  }}
                >
                  Remove folder
                </button>
              </span>
            )}
          </div>
          <div className="folders-actions">
            <span className="muted small">
              {selected.size > 0 ? `${formatNumber(selected.size)} selected` : plural(rows.length)}
            </span>
            {selected.size > 0 && (
              <select
                aria-label="Move the selected bookmarks to a folder"
                value=""
                onChange={(e) => {
                  const to = e.currentTarget.value;
                  if (to !== "") moveItems([...selected], to === "none" ? null : Number(to));
                }}
              >
                <option value="">Move to…</option>
                <option value="none">Not sorted yet</option>
                {folderOptions.map((f) => (
                  <option key={f.id} value={f.id}>
                    {"   ".repeat(f.depth) + f.name}
                  </option>
                ))}
              </select>
            )}
            {toAccept.length > 0 && (
              <button
                className="secondary compact"
                onClick={() => {
                  setSelected(new Set());
                  change({ kind: "accept", items: toAccept });
                }}
              >
                {selected.size > 0
                  ? `Use the suggestion for ${formatNumber(toAccept.length)}`
                  : `Use the ${formatNumber(toAccept.length)} clear suggestions`}
              </button>
            )}
            {toConfirm.length > 0 && (selected.size > 0 || folder) && (
              <button
                className="secondary compact"
                title="They are in the right folder"
                onClick={() => {
                  setSelected(new Set());
                  change({ kind: "confirm", ids: toConfirm });
                }}
              >
                ✓ {formatNumber(toConfirm.length)} {toConfirm.length === 1 ? "is" : "are"} right
              </button>
            )}
            {rows.length > 0 && selected.size < rows.length && (
              <button className="link small" onClick={() => setSelected(new Set(rows.map((b) => b.id)))}>
                Select all
              </button>
            )}
            {selected.size > 0 && (
              <button className="link small" onClick={() => setSelected(new Set())}>
                Select none
              </button>
            )}
          </div>

          <div className="folders-rows" role="listbox" aria-multiselectable aria-label={title} tabIndex={0}>
            {rows.slice(0, limit).map((b) => {
              const item = folderOf.get(b.id);
              const suggestion = item ? undefined : suggestions?.get(b.id);
              const places = placesOf(b);
              const on = selected.has(b.id);
              return (
                <div
                  key={b.id}
                  role="option"
                  aria-selected={on}
                  className={`folder-row ${on ? "selected" : ""}`}
                  draggable
                  onClick={(e) => select(e, b.id)}
                  onDoubleClick={() => onOpen(b.url)}
                  onDragStart={(e) => {
                    const ids = on ? [...selected] : [b.id];
                    startDrag(e, { kind: "items", ids }, ids.length === 1 ? b.title || b.url : plural(ids.length));
                  }}
                  onDragEnd={endDrag}
                >
                  <input className="folder-check" type="checkbox" checked={on} readOnly tabIndex={-1} aria-hidden />
                  <div className="folder-row-text">
                    <span className="folder-row-title" title={`${b.title || b.url}\n${b.url}\nDouble-click to open`}>
                      {b.title || b.url}
                    </span>
                    <span className="muted small folder-row-place" title={places.join("\n")}>
                      {b.host}
                      {places.length > 0 && ` · now in ${places[0]}`}
                      {places.length > 1 && ` +${places.length - 1}`}
                    </span>
                  </div>
                  {b.health && matchesHealth(b.health, "problems") && (
                    <span className={`health ${STATUS_TONE[b.health.status]}`}>{STATUS_LABEL[b.health.status]}</span>
                  )}
                  {item && item.folderId !== place && (
                    <button
                      className="topic-tag folder-tag"
                      title="Show this folder"
                      onClick={(e) => {
                        e.stopPropagation();
                        setPlace(item.folderId);
                      }}
                    >
                      {(folder ? folderPath(tree, item.folderId).slice(-1) : folderPath(tree, item.folderId)).join(" › ")}
                    </button>
                  )}
                  {item && !item.confirmed && (
                    <button
                      className="link small folder-right"
                      title="The AI put it here. Click if that is right, or drag it to another folder."
                      onClick={(e) => {
                        e.stopPropagation();
                        change({ kind: "confirm", ids: [b.id] });
                      }}
                    >
                      ✓ Right
                    </button>
                  )}
                  {suggestion && tree.byId.has(suggestion.folderId) && (
                    <button
                      className={`secondary compact folder-suggestion ${suggestion.sure ? "" : "unsure"}`}
                      title={
                        (suggestion.sure ? "Many similar bookmarks are in" : "Only a guess: a few similar bookmarks are in") +
                        ` “${folderPath(tree, suggestion.folderId).join(" › ")}”. Click to put it there.`
                      }
                      onClick={(e) => {
                        e.stopPropagation();
                        change({ kind: "accept", items: [[b.id, suggestion.folderId]] });
                      }}
                    >
                      → {folderPath(tree, suggestion.folderId).slice(-1)[0]}
                      {suggestion.sure ? "" : "?"}
                    </button>
                  )}
                </div>
              );
            })}
            {rows.length > limit && (
              <button className="secondary folders-more" onClick={() => setLimit(limit + PAGE)}>
                Show {formatNumber(Math.min(PAGE, rows.length - limit))} more of {formatNumber(rows.length)}
              </button>
            )}
            {rows.length === 0 && (
              <p className="muted empty-search">
                {highlight ? "Nothing here matches your search or filters." : place === "none" ? "Everything is in a folder." : "This folder is empty. Drag bookmarks here."}
              </p>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}

interface ArrivalProps {
  status: ImportStatus | null;
  nameOfSource: (id: number) => string;
  onShowMissing: () => void;
}

/** Whether the exported folder has arrived in a browser, and what that means. */
function Arrival({ status, nameOfSource, onShowMissing }: ArrivalProps) {
  if (!status) return null;
  if (status.root === null) {
    return (
      <div className="folders-arrival">
        <h3>In your browser</h3>
        <p className="muted small">
          Not there yet. Export your folders and import the file in your browser: they arrive as one new folder next to
          the old ones. BookmarkMap then shows here whether everything is in it.
        </p>
      </div>
    );
  }
  return (
    <div className="folders-arrival">
      <h3>In your browser</h3>
      {status.browsers.map((b) => (
        <div key={b.sourceId} className="small">
          <p>
            <strong>{nameOfSource(b.sourceId)}</strong> has {plural(b.there)} in the folder “{status.root}”.
          </p>
          {b.missing.length > 0 ? (
            <p className="folders-warning">
              {formatNumber(b.missing.length)} {b.missing.length === 1 ? "is" : "are"} not in it. Keep the old folders for
              now, or export again.{" "}
              <button className="link" onClick={onShowMissing}>
                Show them
              </button>
            </p>
          ) : b.outside > 0 ? (
            <p className="folders-ok">
              ✓ Everything is in it. You can delete the old folders there when you're ready. Export a backup in the
              browser first.
            </p>
          ) : (
            <p className="folders-ok">✓ It is the only bookmark folder there.</p>
          )}
          {b.broken > 0 && (
            <p className="muted">
              {formatNumber(b.broken)} broken {b.broken === 1 ? "link is" : "links are"} not in it either; deleting the old
              folders removes {b.broken === 1 ? "it" : "them"}.
            </p>
          )}
        </div>
      ))}
    </div>
  );
}
