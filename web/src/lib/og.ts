import { color, readTheme, svgPaint } from "@hmziqrs/brand-core/color";
import { ogCardFor, renderOgPng, type OgCtx, type OgEntryLike } from "@hmziqrs/brand-core/og";
import { Resvg } from "@resvg/resvg-js";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import site from "../site";

const require = createRequire(import.meta.url);
const core = (path: string) => require.resolve(`@hmziqrs/brand-core/${path}`);

const ctx: OgCtx = {
  Resvg,
  fontFiles: [400, 500, 600].map((weight) => core(`assets/fonts/onest-latin-${weight}-normal.ttf`)),
  color,
  svgPaint,
};

const theme = readTheme(["palette.css", "system.css"].map((file) => readFileSync(core(file), "utf8")).join("\n")).dark;

export function ogResponse(entry: OgEntryLike | null): Response {
  const png = new Uint8Array(renderOgPng(ctx, theme, site, ogCardFor(entry, site)));
  return new Response(png, { headers: { "content-type": "image/png" } });
}
