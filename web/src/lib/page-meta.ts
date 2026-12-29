import { standardNotFoundPage } from "@hmziqrs/brand-core/pages";
import { pagesMessages } from "#brand/pages.ts";
import site, { repo } from "#src/site";

export const pageMeta = {
  home: {
    title: "gpui-query: data loading and caching for GPUI apps in Rust",
    heading: "Load and cache data in GPUI apps",
    description: site.description ?? "",
  },
  blog: {
    title: "Blog",
    lede: "Release notes and explanations of how gpui-query caches, retries and cancels.",
    description:
      "Posts about gpui-query: cache policies, cooperative cancellation in Rust, and what changes with each GPUI release.",
  },
  changelog: {
    title: "Changelog",
    description: "Every gpui-query release with its date: added features, changes, removals and fixes in each version.",
  },
  faq: {
    title: "FAQ",
    description:
      "Answers about gpui-query: how it differs from TanStack Query, setting up QueryClient, cancellation, persistence and pagination.",
  },
} as const;

export const headTitle = (title: string): string => (title.includes(site.name) ? title : `${title} · ${site.name}`);

export const notFoundPage = standardNotFoundPage(
  { siteName: site.name, siteUrl: site.url, updated: "2026-12-24", githubUrl: repo, trailingSlash: site.trailingSlash },
  pagesMessages,
  {
    pages: [
      {
        title: "Installation",
        dek: "Add the crate and register a QueryClient",
        meta: "",
        href: "/docs/getting-started/installation/",
      },
      {
        title: "Quick start",
        dek: "Write a first query and show it",
        meta: "",
        href: "/docs/getting-started/quick-start/",
      },
      { title: "Queries", dek: "Look up use_query and its options", meta: "", href: "/docs/api/queries/" },
      { title: "Caching", dek: "Choose how long data stays fresh", meta: "", href: "/docs/guides/caching/" },
    ],
  },
);
