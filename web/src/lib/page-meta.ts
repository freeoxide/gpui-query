export const heroTitle = "Cache, fetch, render. One path.";

export const pageMeta = {
  home: {
    title: "gpui-query: Async State Management for GPUI",
    description:
      "Zero-boilerplate async state management for GPUI. Caching, retry, cooperative cancellation, and persistence for the Zed editor's framework.",
  },
  blog: {
    title: "Blog",
    description:
      "Deep dives on async state management for GPUI in Rust: cache policies, cooperative cancellation, and updates from the gpui-query project.",
  },
  changelog: {
    title: "Changelog",
    subtitle: "Release history for gpui-query.",
    description:
      "gpui-query release history: the v1 to v2 rewrite, crate reorganization, fixes, and docs updates in every published version.",
  },
  faq: {
    title: "FAQ",
    description:
      "Common gpui-query questions answered: differences from TanStack Query, QueryClient setup, QuerySignal cancellation, persistence, and pagination.",
  },
} as const;
