// Draws the store images with Microsoft Edge (or Chrome) without a window:
//   node store/images/render.cjs
// They land in store/images/out:
//   screenshot-1..3.png  1280 × 800  (all three stores)
//   tile-small.png        440 × 280  (Chrome Web Store small promo tile, Edge)
//   tile-large.png       1400 × 560  (marquee, Chrome and Edge)
//   logo-300.png          300 × 300  (Edge Add-ons store logo)
// The screenshots show the real popup (extension/popup.html) with made-up
// data from mock.js instead of the app.
"use strict";

const fs = require("fs");
const os = require("os");
const path = require("path");
const { execFileSync } = require("child_process");
const { pathToFileURL } = require("url");

const HERE = __dirname;
const OUT = path.join(HERE, "out");
const FRAME = path.join(HERE, ".popup-frame.html");

const BROWSERS = [
  "C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Microsoft/Edge/Application/msedge.exe",
  "C:/Program Files/Google/Chrome/Application/chrome.exe",
];

const IMAGES = [
  ["screenshot-1.png", "screenshot.html?n=1", 1280, 800],
  ["screenshot-2.png", "screenshot.html?n=2", 1280, 800],
  ["screenshot-3.png", "screenshot.html?n=3", 1280, 800],
  ["tile-small.png", "tile.html?size=small", 440, 280],
  ["tile-large.png", "tile.html?size=large", 1400, 560],
  ["logo-300.png", "tile.html?size=logo", 300, 300, true],
];

/** The popup as the extension has it, with the stand-in loaded first. */
function writeFrame() {
  let html = fs.readFileSync(path.join(HERE, "../../extension/popup.html"), "utf8");
  html = html.replace("<head>", '<head>\n    <base href="../../extension/" />');
  html = html.replace('<script src="common.js">', '<script src="../store/images/mock.js"></script>\n    <script src="common.js">');
  fs.writeFileSync(FRAME, html);
}

function main() {
  const browser = BROWSERS.find((b) => fs.existsSync(b));
  if (!browser) throw new Error("Needs Microsoft Edge or Google Chrome.");
  // A profile of its own, so the browser you use is not touched.
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "bookmarkmap-render-"));
  fs.mkdirSync(OUT, { recursive: true });
  writeFrame();
  try {
    for (const [name, page, width, height, clear] of IMAGES) {
      const file = path.join(OUT, name);
      const [doc, query] = page.split("?");
      const url = `${pathToFileURL(path.join(HERE, doc)).href}?${query}`;
      execFileSync(
        browser,
        [
          "--headless=new",
          "--disable-gpu",
          "--hide-scrollbars",
          "--allow-file-access-from-files",
          "--force-device-scale-factor=1",
          // Light mode, to match the made-up page behind the popup.
          "--blink-settings=preferredColorScheme=1",
          "--virtual-time-budget=4000",
          `--user-data-dir=${profile}`,
          `--window-size=${width},${height}`,
          ...(clear ? ["--default-background-color=00000000"] : []),
          `--screenshot=${file}`,
          url,
        ],
        { stdio: "ignore", timeout: 60_000 },
      );
      console.log(`${path.relative(process.cwd(), file)}  ${width}×${height}`);
    }
  } finally {
    fs.rmSync(FRAME, { force: true });
    fs.rmSync(profile, { recursive: true, force: true });
  }
}

main();
