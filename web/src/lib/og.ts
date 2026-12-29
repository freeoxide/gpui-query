import { createRequire } from "node:module";
import { color, readTheme, svgPaint } from "@hmziqrs/brand-core/color";
import { ogCardFor, renderOgPngAsync, type OgCtx, type OgEntryLike } from "@hmziqrs/brand-core/og";
import paletteCss from "@hmziqrs/brand-core/palette.css?raw";
import { settings } from "@hmziqrs/brand-core/social/settings";
import systemCss from "@hmziqrs/brand-core/system.css?raw";
import { renderAsync, Resvg } from "@resvg/resvg-js";
import sharp from "sharp";
import site from "#src/site";

const require = createRequire(import.meta.url);
const ctx: OgCtx = {
  Resvg,
  renderAsync,
  fontFiles: settings.fonts.map((name) => require.resolve(`@hmziqrs/brand-core/assets/fonts/${name}`)),
  color,
  svgPaint,
  encodePng: (rendered) => sharp(rendered.asPng()).removeAlpha().png({ compressionLevel: 9 }).toBuffer(),
};
const theme = readTheme(`${paletteCss}\n${systemCss}`).dark;

export async function ogCard(entry: OgEntryLike, accent = false): Promise<Response> {
  const png = await renderOgPngAsync(ctx, theme, site, { ...ogCardFor(entry, site), accent });
  return new Response(new Uint8Array(png), { headers: { "content-type": "image/png" } });
}
