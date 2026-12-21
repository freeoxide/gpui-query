import type { APIRoute } from "astro";
import { ogResponse } from "../lib/og";
import { heroTitle, pageMeta } from "../lib/page-meta";

export const GET: APIRoute = () => ogResponse({ title: heroTitle, description: pageMeta.home.description });
