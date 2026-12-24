import type { APIRoute } from "astro";
import { ogCard } from "#src/lib/og";
import { pageMeta } from "#src/lib/page-meta";
import site from "#src/site";

export const GET: APIRoute = () => ogCard({ title: pageMeta.home.heading, description: site.tagline, path: "/" }, true);
