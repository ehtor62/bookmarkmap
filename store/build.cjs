// Packs the browser extension for the add-on stores:
//   dist-extension/bookmarkmap-chrome-<version>.zip   Chrome Web Store
//   dist-extension/bookmarkmap-edge-<version>.zip     Microsoft Edge Add-ons
//   dist-extension/bookmarkmap-firefox-<version>.zip  Firefox Add-ons
//
// Run with `pnpm extension:build`. The `extension` folder itself stays as it
// is, so "Load unpacked" keeps working while developing. Each package gets
// only what its browser reads from the manifest:
// - Chrome and Edge: no `key` (each store gives the extension its own id),
//   no Firefox settings, and the background as a service worker.
// - Firefox: no `key`, and the background as scripts.
"use strict";

const fs = require("fs");
const path = require("path");
const zlib = require("zlib");

const ROOT = path.join(__dirname, "..");
const SOURCE = path.join(ROOT, "extension");
const OUT = path.join(ROOT, "dist-extension");

/** The files that go into every package (nothing else from the folder). */
const FILES = [
  "background.js",
  "common.js",
  "popup.html",
  "popup.css",
  "popup.js",
  "icons/16.png",
  "icons/32.png",
  "icons/48.png",
  "icons/128.png",
];

function manifestFor(browser, source) {
  const m = structuredClone(source);
  delete m.key;
  if (browser === "firefox") {
    m.background = { scripts: source.background.scripts };
  } else {
    m.background = { service_worker: source.background.service_worker };
    delete m.browser_specific_settings;
  }
  return m;
}

/** A plain zip file (deflate), with forward slashes as the stores require. */
function zip(entries) {
  const parts = [];
  const central = [];
  let offset = 0;
  // A fixed date (2024-01-01 00:00), so the same files give the same package.
  const time = 0;
  const date = ((2024 - 1980) << 9) | (1 << 5) | 1;
  for (const { name, data } of entries) {
    const nameBytes = Buffer.from(name, "utf8");
    const packed = zlib.deflateRawSync(data, { level: 9 });
    const crc = zlib.crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4); // version needed
    local.writeUInt16LE(0x0800, 6); // names are UTF-8
    local.writeUInt16LE(8, 8); // deflate
    local.writeUInt16LE(time, 10);
    local.writeUInt16LE(date, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(packed.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(nameBytes.length, 26);
    local.writeUInt16LE(0, 28);
    parts.push(local, nameBytes, packed);

    const head = Buffer.alloc(46);
    head.writeUInt32LE(0x02014b50, 0);
    head.writeUInt16LE(20, 4); // made by
    head.writeUInt16LE(20, 6);
    head.writeUInt16LE(0x0800, 8);
    head.writeUInt16LE(8, 10);
    head.writeUInt16LE(time, 12);
    head.writeUInt16LE(date, 14);
    head.writeUInt32LE(crc, 16);
    head.writeUInt32LE(packed.length, 20);
    head.writeUInt32LE(data.length, 24);
    head.writeUInt16LE(nameBytes.length, 28);
    head.writeUInt32LE(offset, 42);
    central.push(head, nameBytes);
    offset += local.length + nameBytes.length + packed.length;
  }
  const centralSize = central.reduce((n, b) => n + b.length, 0);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(entries.length, 8);
  end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(centralSize, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, ...central, end]);
}

function main() {
  // The extension has a version of its own (extension/manifest.json): the
  // stores want a higher one with each upload, not with each app release.
  const source = JSON.parse(fs.readFileSync(path.join(SOURCE, "manifest.json"), "utf8"));
  const files = FILES.map((name) => ({ name, data: fs.readFileSync(path.join(SOURCE, name)) }));
  for (const f of fs.readdirSync(SOURCE, { recursive: true })) {
    const name = f.replaceAll("\\", "/");
    if (!fs.statSync(path.join(SOURCE, f)).isDirectory() && name !== "manifest.json" && !FILES.includes(name)) {
      console.warn(`note: extension/${name} is not packed (add it to FILES in store/build.cjs if it is needed)`);
    }
  }

  fs.mkdirSync(OUT, { recursive: true });
  for (const browser of ["chrome", "edge", "firefox"]) {
    const manifest = Buffer.from(JSON.stringify(manifestFor(browser, source), null, 2) + "\n", "utf8");
    const file = path.join(OUT, `bookmarkmap-${browser}-${source.version}.zip`);
    const data = zip([{ name: "manifest.json", data: manifest }, ...files]);
    fs.writeFileSync(file, data);
    console.log(`${path.relative(ROOT, file)}  ${(data.length / 1024).toFixed(1)} KB`);
  }
}

main();
