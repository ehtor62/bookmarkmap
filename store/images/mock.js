// Stands in for the browser and the BookmarkMap app, so the real popup
// (extension/popup.html) can be drawn for the store screenshots.
// The page to show comes from the address: ?state=new, saved or missing
// (the app is not installed).
"use strict";

(() => {
  const DAY = 86_400_000;
  const state = new URLSearchParams(location.search).get("state") ?? "new";
  const tab = {
    id: 1,
    url: "https://www.example.com/baking/sourdough-starter",
    title: "Sourdough starter from scratch: a five-day guide",
  };
  const lookups = {
    new: { known: false },
    saved: {
      known: true,
      saved: false,
      addedAt: Date.now() - 820 * DAY,
      places: ["Chrome › Bookmarks bar › Baking", "Edge › Favorites › Recipes"],
      topic: "Sourdough and bread baking",
      health: "ok",
    },
  };

  globalThis.browser = {
    tabs: { query: async () => [tab] },
    commands: { getAll: async () => [{ name: "save-page", shortcut: "Alt+Shift+B" }] },
    runtime: {
      sendNativeMessage: async (_host, message) => {
        if (state === "missing") throw new Error("Specified native messaging host not found.");
        return (
          message.type === "lookup" ? { ok: true, lookup: lookups[state] } : { ok: false, error: "Not in screenshots." }
        );
      },
    },
  };

  // Tell the screenshot page how tall the popup is.
  addEventListener("load", () => {
    const report = () => parent.postMessage({ popupHeight: document.documentElement.scrollHeight }, "*");
    new ResizeObserver(report).observe(document.body);
    report();
  });
})();
