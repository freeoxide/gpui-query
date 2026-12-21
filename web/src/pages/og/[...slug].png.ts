import type { SiteEntry } from "@hmziqrs/brand-core/site-index";
import type { APIRoute, GetStaticPaths } from "astro";
import { ogResponse } from "../../lib/og";
import { siteIndex } from "../../lib/site-index";

export const getStaticPaths = (async () =>
  (await siteIndex())
    .filter((entry) => entry.slug !== "")
    .map((entry) => ({ params: { slug: entry.slug }, props: { entry } }))) satisfies GetStaticPaths;

export const GET: APIRoute<{ entry: SiteEntry }> = ({ props }) => ogResponse(props.entry);
