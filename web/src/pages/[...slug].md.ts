import { pageMarkdown, twinEntries, type TwinEntry } from "@hmziqrs/brand-core/twins";
import type { APIRoute, GetStaticPaths } from "astro";
import { siteIndex } from "#src/lib/site-index";
import site from "#src/site";

export const getStaticPaths = (async () =>
  twinEntries(await siteIndex()).map((twin) => ({
    params: { slug: twin.md.slice(1, -".md".length) },
    props: { twin },
  }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ twin: TwinEntry }> = ({ props }) =>
  new Response(pageMarkdown({ site, entry: props.twin.entry }), {
    headers: { "content-type": "text/markdown; charset=utf-8" },
  });
