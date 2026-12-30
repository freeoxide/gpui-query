import { home_link_http } from "$paraglide/messages/home_link_http.js";
import { home_link_infinite } from "$paraglide/messages/home_link_infinite.js";
import { home_link_mutations } from "$paraglide/messages/home_link_mutations.js";
import { home_link_persistence } from "$paraglide/messages/home_link_persistence.js";
import { home_link_status } from "$paraglide/messages/home_link_status.js";
import { home_quick_start } from "$paraglide/messages/home_quick_start.js";
import { home_snippet_disk } from "$paraglide/messages/home_snippet_disk.js";
import { home_snippet_http } from "$paraglide/messages/home_snippet_http.js";
import { home_snippet_load } from "$paraglide/messages/home_snippet_load.js";
import { home_snippet_pages } from "$paraglide/messages/home_snippet_pages.js";
import { home_snippet_refetch } from "$paraglide/messages/home_snippet_refetch.js";
import { home_snippet_show } from "$paraglide/messages/home_snippet_show.js";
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

export const snippets = () => [
  {
    value: "load",
    label: home_snippet_load(),
    code: rustUnder(quickStart, "### 3. Subscribe with use_query"),
    link: { label: home_quick_start(), href: "/docs/getting-started/quick-start/" },
  },
  {
    value: "show",
    label: home_snippet_show(),
    code: rustUnder(quickStart, "### 4. Read status and data, then render"),
    link: { label: home_link_status(), href: "/docs/api/queries/#queryresource" },
  },
  {
    value: "refetch",
    label: home_snippet_refetch(),
    code: rustUnder(quickStart, "## A tiny mutation", "invalidate_queries"),
    link: { label: home_link_mutations(), href: "/docs/api/mutations/" },
  },
  {
    value: "pages",
    label: home_snippet_pages(),
    code: rustUnder(infiniteQueries, "### Minimal example"),
    link: { label: home_link_infinite(), href: "/docs/api/infinite-queries/" },
  },
  {
    value: "disk",
    label: home_snippet_disk(),
    code: rustUnder(persistence, "## Save with persist_with"),
    link: { label: home_link_persistence(), href: "/docs/guides/persistence/" },
  },
  {
    value: "http",
    label: home_snippet_http(),
    code: rustUnder(httpCaching, "## Server wins"),
    link: { label: home_link_http(), href: "/docs/guides/http-caching/" },
  },
];
