import { localizedSitemap } from "@hmziqrs/brand-core/i18n/routing";
import type { APIRoute } from "astro";
import { siteIndex } from "#src/lib/site-index";
import site from "#src/site";

export const GET: APIRoute = async () => {
  const pages = (await siteIndex()).map(({ path, locales, date, updated }) => {
    const changed = updated ?? date;
    return { path, locales, lastmod: changed && new Date(changed).toISOString().slice(0, 10), mdTwin: false };
  });
  const xml = localizedSitemap(pages, [site.lang], { url: site.url, baseLocale: site.lang, basePath: site.basePath });
  return new Response(xml, { headers: { "content-type": "application/xml; charset=utf-8" } });
};
