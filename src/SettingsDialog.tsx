import { useEffect, useRef, useState } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import { api, AppStatus, AutostartStatus, Settings, UpdateInfo } from "./api";

interface SettingsDialogProps {
  open: boolean;
  onClose: () => void;
  settings: Settings;
  /** Saves one changed setting; the parent keeps the current values. */
  onChange: (next: Settings) => void;
  /** The writing AI is downloaded (it can be removed here). */
  writerInstalled: boolean;
  writerBusy: boolean;
  onRemoveWriter: () => void;
  /** Installs the newer version found here; BookmarkMap then restarts. */
  onInstallUpdate: () => void;
  /** An update is being installed. */
  updating: boolean;
}

/** How often links are checked again, in days. */
const RECHECK_CHOICES = [7, 30, 90, 365];

export function SettingsDialog({
  open,
  onClose,
  settings,
  onChange,
  writerInstalled,
  writerBusy,
  onRemoveWriter,
  onInstallUpdate,
  updating,
}: SettingsDialogProps) {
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

  // Starting with Windows: read each time, as it can be changed in Windows too.
  const [autostart, setAutostart] = useState<AutostartStatus | null>(null);
  const [autostartError, setAutostartError] = useState<string | null>(null);
  useEffect(() => {
    if (!open) return;
    setAutostartError(null);
    api.autostartStatus().then(setAutostart).catch(() => setAutostart(null));
  }, [open]);
  const changeAutostart = async (enabled: boolean) => {
    setAutostartError(null);
    try {
      await api.setAutostart(enabled);
      if (enabled && !settings.keepInTray) onChange({ ...settings, keepInTray: true });
    } catch (e) {
      setAutostartError(String(e));
    }
    api.autostartStatus().then(setAutostart).catch(() => {});
  };

  const [confirmRemove, setConfirmRemove] = useState(false);
  // Checking for a newer version by hand.
  const [updateCheck, setUpdateCheck] = useState<
    { state: "checking" } | { state: "newest" } | { state: "found"; update: UpdateInfo } | { state: "error"; text: string } | null
  >(null);
  useEffect(() => {
    if (!open) return;
    // Show a version found by the daily check right away.
    api
      .foundUpdate()
      .then((update) => setUpdateCheck(update ? { state: "found", update } : null))
      .catch(() => {});
  }, [open]);
  const checkForUpdate = async () => {
    setUpdateCheck({ state: "checking" });
    try {
      const update = await api.checkForUpdate();
      setUpdateCheck(update ? { state: "found", update } : { state: "newest" });
    } catch (e) {
      setUpdateCheck({ state: "error", text: String(e) });
    }
  };

  const recheckChoices =RECHECK_CHOICES.includes(settings.recheckDays)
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
            Notice new bookmarks by itself
            <span className="muted small">
              Reads your browsers' bookmark files when BookmarkMap starts, and again when they change while it
              runs. Without this, use “Scan”.
            </span>
          </span>
        </label>
      </fieldset>

      <fieldset>
        <legend>Link check</legend>
        <label className="setting">
          <input
            type="checkbox"
            checked={settings.backgroundChecks}
            onChange={(e) => onChange({ ...settings, backgroundChecks: e.currentTarget.checked })}
          />
          <span>
            Recheck links in the background
            <span className="muted small">
              While BookmarkMap is open, it checks a few due links every 10 minutes and tells you when one that
              used to work has stopped working.
            </span>
          </span>
        </label>
        <label className="setting">
          <input
            type="checkbox"
            checked={settings.keepInTray}
            onChange={(e) => {
              const keepInTray = e.currentTarget.checked;
              onChange({ ...settings, keepInTray });
              // Starting with Windows needs it, so the app switches that off too.
              if (!keepInTray) setAutostart((a) => a && { ...a, enabled: false });
            }}
          />
          <span>
            Keep running when the window is closed
            <span className="muted small">
              BookmarkMap stays in the notification area (next to the clock) and keeps rechecking. Click its icon
              to open it again; quit from the icon's menu.
            </span>
          </span>
        </label>
        {autostart && (
          <label className="setting">
            <input
              type="checkbox"
              checked={autostart.enabled}
              disabled={!autostart.available && !autostart.enabled}
              onChange={(e) => changeAutostart(e.currentTarget.checked)}
            />
            <span>
              Start with Windows
              <span className="muted small">
                {autostart.available
                  ? "When you sign in, BookmarkMap starts without a window, as an icon in the notification area. This also keeps it running when you close the window."
                  : "Only the installed BookmarkMap can do this, not this development build."}
              </span>
              {autostartError && <span className="small error-text">{autostartError}</span>}
            </span>
          </label>
        )}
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
        <legend>Updates</legend>
        <label className="setting">
          <input
            type="checkbox"
            checked={settings.checkUpdates}
            onChange={(e) => onChange({ ...settings, checkUpdates: e.currentTarget.checked })}
          />
          <span>
            Check for new versions once a day
            <span className="muted small">
              Asks GitHub, where BookmarkMap is published, whether there is a newer version. Nothing about you or your
              bookmarks is sent. New versions are only installed when you say so.
            </span>
          </span>
        </label>
        <div className="settings-update">
          <button
            className="secondary compact"
            onClick={checkForUpdate}
            disabled={updateCheck?.state === "checking" || updating}
          >
            {updateCheck?.state === "checking" ? "Checking…" : "Check now"}
          </button>
          {updateCheck?.state === "newest" && (
            <span className="small">You have the newest version{status ? ` (${status.version})` : ""}.</span>
          )}
          {updateCheck?.state === "error" && <span className="small error-text">{updateCheck.text}</span>}
        </div>
        {updateCheck?.state === "found" && (
          <div className="settings-update-found">
            <p className="small">
              <strong>BookmarkMap {updateCheck.update.version}</strong> is available (you have{" "}
              {updateCheck.update.currentVersion}).
            </p>
            {updateCheck.update.notes && <p className="small update-notes">{updateCheck.update.notes}</p>}
            <button className="primary compact" onClick={onInstallUpdate} disabled={updating}>
              Install and restart
            </button>
          </div>
        )}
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
        {writerInstalled && (
          <div className="settings-writer">
            <p className="small">
              The writing AI (topic names and summaries) takes 1.1 GB. Removing it frees that space; topics
              then show their keyword names again. You can download it again any time.
            </p>
            {confirmRemove ? (
              <div className="settings-confirm">
                <button
                  className="danger compact"
                  onClick={() => {
                    setConfirmRemove(false);
                    onRemoveWriter();
                  }}
                >
                  Remove writing AI
                </button>
                <button className="secondary compact" onClick={() => setConfirmRemove(false)}>
                  Keep it
                </button>
              </div>
            ) : (
              <button
                className="secondary compact"
                onClick={() => setConfirmRemove(true)}
                disabled={writerBusy}
                title={writerBusy ? "It is busy: stop it first" : undefined}
              >
                Remove writing AI…
              </button>
            )}
          </div>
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
