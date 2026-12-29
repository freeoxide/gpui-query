import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const EXPORTS = join(HERE, "exports");
const WEB_PUBLIC = join(dirname(HERE), "web", "public");
const LOGO_SVG = join(HERE, "logo.svg");
const LOGO_PNG = join(EXPORTS, "logo.png");
const LIME = "#9AE600";
const LOGO_PX = "512";

mkdirSync(EXPORTS, { recursive: true });

const combined = readFileSync(join(HERE, "combined.svg"), "utf8");
writeFileSync(LOGO_SVG, combined.replace(/#000000/gi, LIME).replace(/#000(?![0-9a-fA-F])/gi, LIME));
execFileSync("rsvg-convert", ["-w", LOGO_PX, "-h", LOGO_PX, LOGO_SVG, "-o", LOGO_PNG], { stdio: "inherit" });

copyFileSync(LOGO_SVG, join(WEB_PUBLIC, "logo.svg"));
copyFileSync(LOGO_PNG, join(WEB_PUBLIC, "logo.png"));
console.log("Wrote brand/logo.svg and brand/exports/logo.png, and copied both to web/public/.");
