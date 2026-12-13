import { useEffect, useRef, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, AppStatus, Settings } from "./api";

interface SettingsDialogProps {
  open: boolean;
  onClose: () => void;
  settings: Settings;
  /** Saves one changed setting; the parent keeps the current values. */
  onChange: (next: Settings) => void;
}

/** How often links are checked again, in days. */
const RECHECK_CHOICES = [7, 30, 90, 365];

export function SettingsDialog({ open, onClose, settings, onChange }: SettingsDialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  const [status, setStatus] = useState<AppStatus | null>(null);

  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (open && !d.open) {
      d.showModal();
      api.appStatus().then(setStatus).catch(() => setStatus(null));
    } else if (!open && d.open) d.close();
  }, [open]);

  const recheckChoices = RECHECK_CHOICES.includes(settings.recheckDays)
    ? RECHECK_CHOICES
    : [...RECHECK_CHOICES, settings.recheckDays].sort((a, b) => a - b);

  return (
    <dialog ref={ref} className="dialog" onClose={onClose} aria-labelledby="settings-title">
      <h2 id="settings-title">Settings</h2>

      <fieldset>
        <legend>Bookmarks</legend>
        <label className="setting">
          <input
            type="checkbox"
            checked={settings.watchBrowsers}
            onChange={(e) => onChange({ ...settings, watchBrowsers: e.currentTarget.checked })}
          />
          <span>
            Notice new bookmarks while BookmarkMap is open
            <span className="muted small">
              Watches your browsers' bookmark files and reads them again when they change. Without this, use
              “Scan”.
            </span>
          </span>
        </label>
      </fieldset>

      <fieldset>
        <legend>Link check</legend>
        <label className="setting setting-inline">
          <span>Check links again after</span>
          <select
            value={settings.recheckDays}
            onChange={(e) => onChange({ ...settings, recheckDays: Number(e.currentTarget.value) })}
          >
            {recheckChoices.map((d) => (
              <option key={d} value={d}>
                {d === 365 ? "a year" : `${d} days`}
              </option>
            ))}
          </select>
        </label>
        <label className="setting">
          <input
            type="checkbox"
            checked={settings.archiveLookup}
            onChange={(e) => onChange({ ...settings, archiveLookup: e.currentTarget.checked })}
          />
          <span>
            Look for archived copies of broken links
            <span className="muted small">
              Asks archive.org (the Wayback Machine) about each broken link, which sends those links to
              archive.org.
            </span>
          </span>
        </label>
      </fieldset>

      <fieldset>
        <legend>Your data</legend>
        <p className="small settings-data">
          Everything BookmarkMap knows stays in one file on this computer
          {status && (
            <>
              : <code>{status.databasePath}</code>
            </>
          )}
          . Your browsers' bookmarks are only read, never changed.
        </p>
        {status && (
          <button className="secondary compact" onClick={() => revealItemInDir(status.databasePath).catch(() => {})}>
            Show in folder
          </button>
        )}
      </fieldset>

      <div className="dialog-buttons">
        {status && <span className="muted small dialog-version">BookmarkMap {status.version}</span>}
        <button className="primary" onClick={onClose}>
          Done
        </button>
      </div>
    </dialog>
  );
}
