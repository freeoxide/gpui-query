import { copyFileSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const dist = fileURLToPath(new URL("../dist", import.meta.url));
const pagefind = join(dist, "pagefind");
const unusedBundle = /^pagefind-(ui|component-ui|highlight|modular-ui)\./;
const revalidate = "  Cache-Control: public, max-age=0, must-revalidate\n";

for (const name of readdirSync(pagefind)) {
  if (unusedBundle.test(name)) rmSync(join(pagefind, name));
}

copyFileSync(join(dist, "favicon.svg"), join(dist, "logo.svg"));
copyFileSync(join(dist, "icon-512.png"), join(dist, "logo.png"));

const assets = readdirSync(join(dist, "_astro"));

function asset(pattern: RegExp): string {
  const name = assets.find((file) => pattern.test(file));
  if (!name) throw new Error(`No file in dist/_astro matches ${pattern}.`);
  return `/_astro/${name}`;
}

const hints = [
  `  Link: <${asset(/^site-layout\..+\.css$/)}>; rel=preload; as=style\n`,
  `  Link: <${asset(/^onest-latin-wght-normal\..+\.woff2$/)}>; rel=preload; as=font; type=font/woff2; crossorigin\n`,
];

const headersFile = join(dist, "_headers");
const headers = readFileSync(headersFile, "utf8");
if (!headers.includes(revalidate)) throw new Error("dist/_headers has no default Cache-Control line.");
writeFileSync(headersFile, headers.replace(revalidate, revalidate + hints.join("")));
