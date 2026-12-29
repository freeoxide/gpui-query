import infiniteQueries from "#src/content/docs/api/infinite-queries.md?raw";
import quickStart from "#src/content/docs/getting-started/quick-start.md?raw";
import httpCaching from "#src/content/docs/guides/http-caching.md?raw";
import persistence from "#src/content/docs/guides/persistence.md?raw";

function rustUnder(page: string, heading: string, containing = ""): string {
  const start = page.indexOf(`\n${heading}\n`);
  const blocks = start < 0 ? [] : [...page.slice(start).matchAll(/```rust\n([\s\S]*?)\n```/g)];
  const code = blocks.map((block) => block[1] ?? "").find((block) => block.includes(containing));
  if (!code) throw new Error(`The docs no longer have a Rust sample under "${heading}".`);
  return code;
}

export const snippets = [
  {
    value: "load",
    label: "Load",
    code: rustUnder(quickStart, "### 3. Subscribe with use_query"),
    link: { label: "Quick start", href: "/docs/getting-started/quick-start/" },
  },
  {
    value: "show",
    label: "Show",
    code: rustUnder(quickStart, "### 4. Read status and data, then render"),
    link: { label: "Query status and data", href: "/docs/api/queries/#queryresource" },
  },
  {
    value: "refetch",
    label: "Mark stale after a change",
    code: rustUnder(quickStart, "## A tiny mutation", "invalidate_queries"),
    link: { label: "Mutations", href: "/docs/api/mutations/" },
  },
  {
    value: "pages",
    label: "Load more pages",
    code: rustUnder(infiniteQueries, "### Minimal example"),
    link: { label: "Infinite queries", href: "/docs/api/infinite-queries/" },
  },
  {
    value: "disk",
    label: "Keep on disk",
    code: rustUnder(persistence, "## Save with persist_with"),
    link: { label: "Persistence", href: "/docs/guides/persistence/" },
  },
  {
    value: "http",
    label: "Follow HTTP headers",
    code: rustUnder(httpCaching, "## Server wins"),
    link: { label: "HTTP cache headers", href: "/docs/guides/http-caching/" },
  },
];
