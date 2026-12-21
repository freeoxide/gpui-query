// Needs `rsvg-convert` (`brew install librsvg`).

import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync, mkdirSync, existsSync, copyFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const ROOT = dirname(HERE);
const SRC = join(HERE, "combined.svg");
const EXPORTS = join(HERE, "exports");
const WEB_PUBLIC = join(ROOT, "web", "public");
const WEB_ICONS = join(ROOT, "web", "icons");
mkdirSync(EXPORTS, { recursive: true });

const LIME = "#9AE600";
const TILE = "#0A0A0A";

if (!existsSync(SRC)) {
  console.error(`✗ source not found: ${SRC}`);
  process.exit(1);
}
const combined = readFileSync(SRC, "utf8");

const logoSvg = combined
  .replace(/#000000/gi, LIME)
  .replace(/#000(?![0-9a-fA-F])/gi, LIME);

writeFileSync(join(HERE, "logo.svg"), logoSvg);
console.log(`✓ brand/logo.svg  (transparent lime mark)`);

const sizes = [16, 32, 48, 180, 192, 512, 1024];
const png = (px) => join(EXPORTS, `favicon-${px}.png`);
for (const px of sizes) {
  execFileSync("rsvg-convert", ["-w", String(px), "-h", String(px), join(HERE, "logo.svg"), "-o", png(px)], {
    stdio: "inherit",
  });
}
console.log(`✓ rasterized ${sizes.join(", ")}px (transparent)`);

copyFileSync(png(512), join(EXPORTS, "logo.png"));

const icoSizes = [16, 32, 48];
const ico = packIco(icoSizes.map((px) => ({ px, data: readFileSync(png(px)) })));
writeFileSync(join(EXPORTS, "favicon.ico"), ico);
console.log(`✓ exports/{favicon.ico, logo.png}`);

// Maskable icons need an opaque tile with the mark inside the central 80% safe zone.
execFileSync(
  "rsvg-convert",
  ["-w", "320", "-h", "320", "--page-width", "512", "--page-height", "512", "--left", "96", "--top", "96", "-b", TILE, join(HERE, "logo.svg"), "-o", join(EXPORTS, "maskable-512.png")],
  { stdio: "inherit" },
);

copyFileSync(png(180), join(EXPORTS, "apple-touch-icon.png"));
copyFileSync(png(192), join(EXPORTS, "icon-192.png"));
copyFileSync(png(512), join(EXPORTS, "icon-512.png"));
copyFileSync(png(1024), join(EXPORTS, "icon-1024.png"));

const deploy = [
  [join(HERE, "logo.svg"), join(WEB_PUBLIC, "logo.svg")],
  [join(EXPORTS, "logo.png"), join(WEB_PUBLIC, "logo.png")],
  [join(HERE, "logo.svg"), join(WEB_ICONS, "favicon.svg")],
  ...["favicon.ico", "apple-touch-icon.png", "icon-192.png", "icon-512.png", "maskable-512.png"].map((name) => [
    join(EXPORTS, name),
    join(WEB_ICONS, name),
  ]),
];
mkdirSync(WEB_ICONS, { recursive: true });
for (const [from, to] of deploy) copyFileSync(from, to);
console.log("✓ copied the logo to web/public/ and the icon pack to web/icons/");

console.log("\nDone. README can reference the logo at: web/public/logo.png");

// Minimal PNG-in-ICO encoder. Layout: ICONDIR(6) + N×ICONDIRENTRY(16) + PNG blobs.
function packIco(imgs) {
  const count = imgs.length;
  const header = 6;
  let offset = header + 16 * count;
  const entries = [];
  for (const { px, data } of imgs) {
    const w = px >= 256 ? 0 : px; // ICO stores 256 as 0.
    const entry = Buffer.alloc(16);
    entry.writeUInt8(w, 0);
    entry.writeUInt8(w, 1);
    entry.writeUInt8(0, 2);
    entry.writeUInt8(0, 3);
    entry.writeUInt16LE(1, 4);
    entry.writeUInt16LE(32, 6);
    entry.writeUInt32LE(data.length, 8);
    entry.writeUInt32LE(offset, 12);
    entries.push(entry);
    offset += data.length;
  }
  const dir = Buffer.alloc(header);
  dir.writeUInt16LE(0, 0);
  dir.writeUInt16LE(1, 2);
  dir.writeUInt16LE(count, 4);
  return Buffer.concat([dir, ...entries, ...imgs.map((i) => i.data)]);
}
