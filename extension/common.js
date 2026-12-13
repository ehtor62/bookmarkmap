// Shared by the popup and the background script: talking to the BookmarkMap
// app, and reading the open tab.
"use strict";

(() => {
  const ext = globalThis.browser ?? globalThis.chrome;
  const HOST = "app.bookmarkmap.host";

  /** The app could not be reached (not installed, or the extension switched off there). */
  class NotConnected extends Error {}

  /** Sends one message to the BookmarkMap app and returns its answer. */
  async function ask(message) {
    let reply;
    try {
      reply = await ext.runtime.sendNativeMessage(HOST, message);
    } catch (e) {
      throw new NotConnected(String(e?.message ?? e));
    }
    if (!reply || reply.ok !== true) throw new Error(reply?.error ?? "BookmarkMap did not answer.");
    return reply;
  }

  function isWebPage(url) {
    return /^https?:\/\//i.test(url ?? "");
  }

  /**
   * Runs inside the page: its title, description, language and main text,
   * without menus, headers and footers where the page marks them.
   */
  function readPage() {
    const meta = (sel) => document.querySelector(sel)?.getAttribute("content")?.trim() || null;
    const root = document.querySelector("main, article, [role=main]") ?? document.body;
    let text = root?.innerText ?? "";
    for (const el of root?.querySelectorAll("nav, header, footer, aside, [role=navigation], [role=banner], [role=contentinfo]") ?? []) {
      const part = el.innerText?.trim();
      if (part && part.length < text.length) text = text.replace(part, "");
    }
    text = text.replace(/[ \t ]+/g, " ").replace(/\s*\n\s*/g, "\n").trim();
    return {
      title: document.title.trim(),
      description: meta('meta[name="description"]') ?? meta('meta[property="og:description"]'),
      lang: document.documentElement.lang || null,
      text: text.slice(0, 20000),
    };
  }

  /** What the tab shows. Pages the browser protects give only the title. */
  async function readTab(tab) {
    const page = { url: tab.url, title: tab.title ?? "", description: null, lang: null, text: "" };
    try {
      const [result] = await ext.scripting.executeScript({ target: { tabId: tab.id }, func: readPage });
      if (result?.result) Object.assign(page, result.result, { url: tab.url, title: result.result.title || page.title });
    } catch {
      // Some pages (the web stores, PDF viewers) can't be read: save the link alone.
    }
    return page;
  }

  /** Saves the tab with what it shows. */
  async function saveTab(tab) {
    return ask({ type: "save", page: await readTab(tab) });
  }

  /** Saves a link without opening it; BookmarkMap reads the page later. */
  async function saveLink(url, title) {
    return ask({ type: "save", page: { url, title: title || url, text: "" } });
  }

  globalThis.BM = { ext, ask, isWebPage, readTab, saveTab, saveLink, NotConnected };
})();
