// The window that opens from the toolbar button: is this page in
// BookmarkMap already, and save or remove it.
"use strict";

const { ext } = BM;
const $ = (id) => document.getElementById(id);
const APP_DOWNLOAD = "https://github.com/ehtor62/bookmarkmap/releases/latest";

const HEALTH = {
  ok: ["Works", "ok"],
  redirected: ["Moved", "moved"],
  soft_dead: ["Probably gone", "bad"],
  parked: ["Domain for sale", "bad"],
  dead: ["Dead", "bad"],
  unknown: ["Couldn't check", "warn"],
};

function age(ms) {
  if (ms == null) return null;
  const days = Math.floor((Date.now() - ms) / 86_400_000);
  if (days < 1) return "today";
  if (days === 1) return "yesterday";
  if (days < 31) return `${days} days ago`;
  const months = Math.floor(days / 30.44);
  if (months < 12) return months === 1 ? "a month ago" : `${months} months ago`;
  const years = Math.floor(days / 365.25);
  return years === 1 ? "a year ago" : `${years} years ago`;
}

/** Builds an element with text content only (nothing from pages is parsed as HTML). */
function el(tag, text, className) {
  const e = document.createElement(tag);
  if (text != null) e.textContent = text;
  if (className) e.className = className;
  return e;
}

function showStatus(kind, ...parts) {
  const box = $("status");
  box.className = `status ${kind}`;
  box.replaceChildren(...parts);
}

function showButtons({ save = false, remove = false, saveLabel = "Save to BookmarkMap" } = {}) {
  $("save").hidden = !save;
  $("save").textContent = saveLabel;
  $("save").disabled = false;
  $("remove").hidden = !remove;
  $("remove").disabled = false;
}

function showLookup(lookup, justSaved = false) {
  if (!lookup.known) {
    showStatus("", el("p", "Not in BookmarkMap yet."));
    showButtons({ save: true });
    return;
  }
  const parts = [];
  const when = age(lookup.addedAt);
  if (justSaved) parts.push(el("p", "Saved. It shows in BookmarkMap with your other bookmarks."));
  else if (lookup.saved) parts.push(el("p", when ? `You saved this page ${when}.` : "You saved this page."));
  else parts.push(el("p", when ? `Already bookmarked, ${when}:` : "Already bookmarked:"));

  const places = lookup.places.filter((p) => p !== "Saved with the extension");
  if (places.length > 0) {
    if (lookup.saved) parts.push(el("p", "Also bookmarked in:"));
    const list = el("ul");
    for (const place of places.slice(0, 4)) list.append(el("li", place));
    if (places.length > 4) list.append(el("li", `and ${places.length - 4} more`));
    parts.push(list);
  }
  if (lookup.topic) parts.push(el("p", `Topic: ${lookup.topic}`));
  if (lookup.health && HEALTH[lookup.health]) {
    const [label, tone] = HEALTH[lookup.health];
    const p = el("p", "Last link check: ");
    p.append(el("span", label, `badge ${tone}`));
    parts.push(p);
  }
  showStatus(lookup.saved ? "saved" : "info", ...parts);
  showButtons(
    lookup.saved
      ? { save: true, remove: true, saveLabel: "Save again" }
      : { save: true },
  );
  if (lookup.saved) $("save").title = "Updates the saved text from what the page shows now";
}

function showError(error) {
  if (error instanceof BM.NotConnected) {
    const p = el("p", "BookmarkMap isn't reachable from this browser.");
    const how = el(
      "p",
      "Install the BookmarkMap app and open it once. In its Settings, “Save pages from the browser extension” must be on. Then try again.",
      "small",
    );
    const get = el("p", null, "small");
    const link = el("a", "Download BookmarkMap for Windows");
    link.href = APP_DOWNLOAD;
    link.target = "_blank";
    link.rel = "noopener";
    get.append(link);
    showStatus("problem", p, how, get);
  } else {
    showStatus("problem", el("p", String(error?.message ?? error)));
  }
}

async function main() {
  const [tab] = await ext.tabs.query({ active: true, currentWindow: true });
  $("title").textContent = tab?.title || tab?.url || "";
  try {
    $("site").textContent = new URL(tab.url).host;
  } catch {
    $("site").textContent = "";
  }

  // The shortcut can be changed by the user in the browser's settings.
  const commands = (await ext.commands?.getAll?.()) ?? [];
  const shortcut = commands.find((c) => c.name === "save-page")?.shortcut;
  if (shortcut) {
    $("shortcut").append(el("kbd", shortcut), " saves without opening this.");
  }

  if (!BM.isWebPage(tab?.url)) {
    showStatus("", el("p", "Only web pages can be saved."));
    showButtons();
    return;
  }

  try {
    const { lookup } = await BM.ask({ type: "lookup", url: tab.url });
    showLookup(lookup);
  } catch (e) {
    showError(e);
    showButtons();
    return;
  }

  $("save").addEventListener("click", async () => {
    $("save").disabled = true;
    $("save").textContent = "Saving…";
    try {
      const { lookup } = await BM.saveTab(tab);
      showLookup(lookup, true);
    } catch (e) {
      showError(e);
      showButtons({ save: true });
    }
  });

  $("remove").addEventListener("click", async () => {
    $("remove").disabled = true;
    try {
      const { lookup } = await BM.ask({ type: "remove", url: tab.url });
      showLookup(lookup);
      if (!lookup.known) showStatus("", el("p", "Removed from BookmarkMap."));
    } catch (e) {
      showError(e);
    }
  });
}

main();
