# Website (Astro + Starlight)

This is the gpui-query website: a static Astro + Starlight site deployed to
Cloudflare Workers as static assets (`cloudflare.config.ts`). The migration from TanStack Start + Docusaurus is complete:
do **not** reintroduce Vite+, TanStack Start, or Docusaurus.

## Commands (run from `web/`)

- `bun install` — install dependencies.
- `bun run dev` — Astro dev server on http://localhost:3000.
- `bun run build` — full production build: OG images → `astro build` → Pagefind
  index → `llms.txt` / `.md` alternatives. Output is `dist/client/`.
- `bun run preview` — serve the built site.
- `bun run deploy` / `deploy:preview` / `deploy:dry` — build, then `cf` deploy,
  Worker Preview, or dry run. `cf` needs Node 22.23 or newer.

## Layout

- `src/pages/**` — Astro routes (marketing, blog, legal).
- `src/content/docs/docs/**` — Starlight docs served at `/docs/**`.
- `src/content/blog/**` — blog posts (MDX).
- `src/layouts/BaseLayout.astro` — app shell; `src/styles/starlight.css` — docs
  theme layered on shared tokens.
- Interactive UI is native Astro with inline `<script>` blocks; there are no React islands.
- Package manager is **bun**.

## Conventions

- `build.format: "directory"` keeps output in directories; pages are served with a
  trailing slash and the slashless form redirects there.
- Shared design tokens live in `../shared/tokens.css` — consume them, don't
  recolor.
- Docs internal links must sit under `/docs/**` (root-absolute `/api/...` links
  404).
- Search is one combined Pagefind index (`data-pagefind-body` on the app
  `<main>` and on Starlight content).
