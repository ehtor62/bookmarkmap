import { useEffect, useMemo, useRef, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { api, BookmarkItem, ExportArrange } from "./api";
import { todayText } from "./folders";
import { formatNumber } from "./format";
import { matchesHealth } from "./health";

interface ExportDialogProps {
  open: boolean;
  /** Opened to export the user's new folders. */
  newFolders: boolean;
  onClose: () => void;
  bookmarks: BookmarkItem[];
  /** What the list shows now, if a search or filter is on; null otherwise. */
  shown: BookmarkItem[] | null;
  onDone: (message: string) => void;
  onError: (message: string) => void;
}

/** Options for a cleaned bookmark file, which the user imports into a browser. */
export function ExportDialog({ open, newFolders, onClose, bookmarks, shown, onDone, onError }: ExportDialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const [onlyShown, setOnlyShown] = useState(false);
  const [arrange, setArrange] = useState<ExportArrange>("folders");
  const [leaveOutBroken, setLeaveOutBroken] = useState(true);
  const [useNewAddresses, setUseNewAddresses] = useState(true);
  const [busy, setBusy] = useState(false);
  /** The user has made new folders (in the Folders view). */
  const [hasPlan, setHasPlan] = useState(false);
  const [root, setRoot] = useState("BookmarkMap");

  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) {
      // The new folders are meant to replace the old ones, so all by default.
      setOnlyShown(shown !== null && !newFolders);
      setArrange((a) => (newFolders ? "plan" : a === "plan" ? "folders" : a));
      d.showModal();
      api.folderPlan().then((p) => setHasPlan(p.folders.length > 0)).catch(() => setHasPlan(false));
      api.folderImportStatus(todayText()).then((s) => setRoot(s.nextRoot)).catch(() => {});
    } else if (!open && d.open) d.close();
  }, [open, newFolders, shown]);

  const chosen = onlyShown && shown ? shown : bookmarks;
  const counts = useMemo(
    () => ({
      broken: chosen.filter((b) => matchesHealth(b.health, "problems")).length,
      moved: chosen.filter((b) => b.health?.status === "redirected" && b.health.finalUrl).length,
    }),
    [chosen],
  );
  const total = chosen.length - (leaveOutBroken ? counts.broken : 0);

  const run = async () => {
    const date = todayText();
    const path = await save({
      title: "Save the cleaned bookmark file",
      defaultPath: `bookmarks-${date}.html`,
      filters: [{ name: "Bookmark file", extensions: ["html"] }],
    });
    if (!path) return;
    setBusy(true);
    try {
      const r = await api.exportBookmarks(path, {
        arrange,
        leaveOutBroken,
        useNewAddresses,
        ids: onlyShown && shown ? shown.map((b) => b.id) : null,
        root: arrange === "plan" ? root : null,
      });
      onClose();
      onDone(
        `Saved ${formatNumber(r.exported)} bookmarks to ${path}` +
          (r.leftOutBroken > 0 ? `, without ${formatNumber(r.leftOutBroken)} broken links` : "") +
          (r.newAddresses > 0 ? `, ${formatNumber(r.newAddresses)} with their new address` : "") +
          ". Import it in your browser's bookmark manager (in Chrome, Edge and Brave: Bookmarks › Import; in Firefox: Bookmarks › Manage bookmarks › Import and Backup). " +
          (arrange === "plan"
            ? `It adds one folder, “${root.trim() || "BookmarkMap"}”, and leaves your old folders as they are. Afterwards, Folders shows here whether everything arrived.`
            : "Your browsers' bookmarks are not changed."),
      );
    } catch (e) {
      onError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog ref={ref} className="dialog" onClose={onClose} aria-labelledby="export-title">
      <h2 id="export-title">Export a cleaned bookmark file</h2>
      <p className="muted small">
        BookmarkMap never changes your browsers' bookmarks. This saves a bookmark file you can import into any
        browser{newFolders ? ", where it adds one new folder next to your old ones" : ", for example into a new, empty profile"}.
      </p>
      {shown && (
        <fieldset>
          <legend>Which bookmarks</legend>
          <label className="setting">
            <input type="radio" checked={!onlyShown} onChange={() => setOnlyShown(false)} />
            All {formatNumber(bookmarks.length)} bookmarks
          </label>
          <label className="setting">
            <input type="radio" checked={onlyShown} onChange={() => setOnlyShown(true)} />
            Only the {formatNumber(shown.length)} the list shows now
          </label>
        </fieldset>
      )}
      <fieldset>
        <legend>Folders in the file</legend>
        <label className="setting">
          <input type="radio" checked={arrange === "folders"} onChange={() => setArrange("folders")} />
          <span>
            The folders they are saved in
            <span className="muted small"> One folder per browser, merged duplicates only once</span>
          </span>
        </label>
        <label className="setting">
          <input type="radio" checked={arrange === "topics"} onChange={() => setArrange("topics")} />
          <span>
            By topic
            <span className="muted small"> A folder per theme, with a folder per topic inside</span>
          </span>
        </label>
        {(hasPlan || newFolders) && (
          <label className="setting">
            <input type="radio" checked={arrange === "plan"} onChange={() => setArrange("plan")} />
            <span>
              Your new folders
              <span className="muted small"> As you arranged them in the Folders view, inside one main folder</span>
            </span>
          </label>
        )}
        {arrange === "plan" && (
          <label className="setting setting-inline export-root">
            <span>Name of the main folder</span>
            <input type="text" value={root} maxLength={100} onChange={(e) => setRoot(e.currentTarget.value)} />
          </label>
        )}
      </fieldset>
      <fieldset>
        <legend>Clean up</legend>
        <label className="setting">
          <input type="checkbox" checked={leaveOutBroken} onChange={(e) => setLeaveOutBroken(e.currentTarget.checked)} />
          Leave out {formatNumber(counts.broken)} broken links
        </label>
        <label className="setting">
          <input
            type="checkbox"
            checked={useNewAddresses}
            onChange={(e) => setUseNewAddresses(e.currentTarget.checked)}
          />
          Use the new address of {formatNumber(counts.moved)} moved links
        </label>
      </fieldset>
      <div className="dialog-buttons">
        <button className="secondary" onClick={onClose} disabled={busy}>
          Cancel
        </button>
        <button className="primary" onClick={run} disabled={busy || total === 0}>
          {busy ? "Saving…" : `Save ${formatNumber(total)} bookmarks…`}
        </button>
      </div>
    </dialog>
  );
}
