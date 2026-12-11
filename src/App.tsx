import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import "./App.css";

/** Mirrors `AppStatus` in src-tauri/src/lib.rs. */
interface AppStatus {
  version: string;
  databasePath: string;
  schemaVersion: number;
  bookmarkCount: number;
}

function App() {
  const [status, setStatus] = useState<AppStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    invoke<AppStatus>("app_status")
      .then(setStatus)
      .catch((e) => setError(String(e)));
  }, []);

  return (
    <div className="app">
      <header className="topbar">
        <h1 className="brand">BookmarkMap</h1>
        <button className="primary" disabled title="Scanning arrives in milestone M1">
          Scan
        </button>
      </header>

      <main className="content">
        <section className="welcome">
          <h2>All your bookmarks, as a map of topics</h2>
          <p>
            BookmarkMap will read the bookmarks from every browser on this computer,
            check which links still work, and group them into topics automatically.
            Your browsers' bookmarks are never changed.
          </p>

          {error && <p className="error">Could not start: {error}</p>}

          {status && (
            <dl className="status">
              <dt>Version</dt>
              <dd>{status.version}</dd>
              <dt>Bookmarks</dt>
              <dd>{status.bookmarkCount}</dd>
              <dt>Database</dt>
              <dd>
                {status.databasePath} (schema v{status.schemaVersion})
              </dd>
            </dl>
          )}
        </section>
      </main>
    </div>
  );
}

export default App;
