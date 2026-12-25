# gpui-query website

Marketing site, blog, and Starlight documentation for
[gpui-query](https://github.com/freeoxide/gpui-query), built with
[Astro](https://astro.build) + [Starlight](https://starlight.astro.build).
Static output deployed to Cloudflare Workers as static assets.

## Stack

- **Astro 7** (static output) — marketing/blog/legal pages in `src/pages/**`,
  Starlight docs in `src/content/docs/docs/**` served at `/docs/**`.
- **Starlight** — documentation.
- **React islands** — interactive pieces (navbar, theme toggle, search, landing)
  hydrated via `client:*` directives.
- **Tailwind CSS v4** + shared design tokens in `../shared/tokens.css`.
- **Pagefind** — combined site search (post-build index of marketing + docs).

## Commands

```bash
bun install          # install deps
bun run dev          # astro dev server on :3000
bun run build        # og images → astro build → pagefind → llms.txt/.md alts
bun run preview      # preview the built site
bun run deploy       # build + deploy dist/client with cf (Node 22.23+)
bun run deploy:preview # build + upload a Worker Preview
bun run deploy:dry     # build + validate the deploy without uploading
```

## Structure

- `src/pages/**` — Astro routes (`index`, `blog`, `blog/[slug]`, `faq`,
  `changelog`, `privacy`, `terms`, `404`).
- `src/content/docs/docs/**` — Starlight documentation (served at `/docs/**`).
- `src/content/blog/**` — blog posts (MDX).
- `src/layouts/BaseLayout.astro` — app shell (metadata, theme, navbar/footer,
  analytics).
- `src/styles/starlight.css` — Starlight theme mapped onto shared tokens.
- `src/components/**` — React islands + UI components.
- `scripts/**` — build-time generators (OG images, llms.txt, .md alternatives).

## URLs

Pages are served with a trailing slash (e.g. `/blog/`, `/docs/api/queries/`);
the slashless form redirects there. The sitemap lists the trailing-slash form.
