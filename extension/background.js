// The right-click menu and the keyboard shortcut: save without opening the popup.
"use strict";

// Chrome and Edge run this as a service worker (load the shared code here);
// Firefox lists common.js before this file in the manifest.
if (typeof BM === "undefined" && typeof importScripts === "function") importScripts("common.js");

const { ext } = BM;

ext.runtime.onInstalled.addListener(() => {
  ext.contextMenus.removeAll(() => {
    ext.contextMenus.create({ id: "save-page", title: "Save page to BookmarkMap", contexts: ["page"] });
    ext.contextMenus.create({ id: "save-link", title: "Save link to BookmarkMap", contexts: ["link"] });
  });
});

/** Shows the result on the toolbar button for a few seconds. */
function flash(tabId, ok) {
  if (tabId == null) return;
  ext.action.setBadgeBackgroundColor({ tabId, color: ok ? "#1d7a46" : "#b3261e" });
  ext.action.setBadgeText({ tabId, text: ok ? "✓" : "!" });
  ext.action.setTitle({ tabId, title: ok ? "Saved to BookmarkMap" : "Could not save. Click for details." });
  setTimeout(() => {
    ext.action.setBadgeText({ tabId, text: "" });
    ext.action.setTitle({ tabId, title: "BookmarkMap" });
  }, 4000);
}

async function run(tab, save) {
  try {
    await save();
    flash(tab?.id, true);
  } catch {
    flash(tab?.id, false);
  }
}

ext.contextMenus.onClicked.addListener((info, tab) => {
  if (info.menuItemId === "save-link" && BM.isWebPage(info.linkUrl)) {
    run(tab, () => BM.saveLink(info.linkUrl, info.linkText ?? info.selectionText));
  } else if (info.menuItemId === "save-page" && BM.isWebPage(tab?.url)) {
    run(tab, () => BM.saveTab(tab));
  } else {
    flash(tab?.id, false);
  }
});

ext.commands.onCommand.addListener(async (command, tab) => {
  if (command !== "save-page") return;
  tab ??= (await ext.tabs.query({ active: true, currentWindow: true }))[0];
  if (BM.isWebPage(tab?.url)) run(tab, () => BM.saveTab(tab));
  else flash(tab?.id, false);
});
