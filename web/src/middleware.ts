import { ogPathFor } from "@hmziqrs/brand-core/og";
import { defineMiddleware } from "astro:middleware";
import site from "./site";

const slashless = /href="(\/docs(?:\/[a-z0-9-]+)*)(#[^"]*)?"/g;

// why: DocsLayout takes no image or page-title prop and ignores trailingSlash, so all three are corrected here.
const fixDocsPage = (html: string, pathname: string) =>
  html
    .replaceAll(`${site.url}/og.png`, `${site.url}${ogPathFor(pathname)}`)
    .replace("</title>", ` | ${site.name} Docs</title>`)
    .replace(slashless, (_match, path: string, hash = "") => `href="${path}/${hash}"`);

// why: brand() exposes no label option for the heading anchors it adds and leaves an empty sr-only span inside.
const labelAnchors = (html: string) =>
  html
    .replaceAll('<a class="heading-anchor"', '<a class="heading-anchor" aria-label="Link to this section"')
    .replace(/(<a class="heading-anchor"[^>]*>)<span class="sr-only"><\/span>/g, "$1");

export const onRequest = defineMiddleware(async ({ url }, next) => {
  const response = await next();
  if (!response.headers.get("content-type")?.includes("text/html")) return response;
  let html = labelAnchors(await response.text());
  if (/^\/404(\.html|\/)?$/.test(url.pathname)) {
    html = html.replace(/<link rel="canonical"[^>]*>/, "");
  }
  const isDocsPage = /^\/docs(\/|$)/.test(url.pathname);
  return new Response(isDocsPage ? fixDocsPage(html, url.pathname) : html, response);
});
