# Website

Marketing site, blog, and docs for gpui-query. Astro 7 static output on `@hmziqrs/brand-core`, `@hmziqrs/brand-astro`, `@hmziqrs/brand-textures`, and `@hmziqrs/brand-check`, all pinned to one version in `package.json`. Deploys as the `gpui-query` Cloudflare Worker through the `cf` CLI.

## Commands

Run from `web/` with Bun.

- `bun run dev`: dev server on port 3000.
- `bun run build`: `astro build` into `dist/`, then `scripts/assemble.ts` drops unused Pagefind bundles, writes `/logo.svg` and `/logo.png` from the icons and adds the preload `Link` headers. The brand() integration runs Pagefind during the build.
- `bun run preview`: serve the built site.
- `bun run deploy`: build, then `cf deploy ./dist`. `deploy:preview` runs `cf previews deploy ./dist`; `deploy:dry` runs `cf deploy ./dist --dry-run`.
- Gates: `just web-check` from the repo root runs them all in order.

## Deploy

- Set `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`.
- The `cf` binary needs Node 22.23 or newer.
- Worker settings are in `cloudflare.config.ts`: name `gpui-query`, forced trailing slashes, a 404 page for misses.

## Layout

- `src/pages/**`: routes, plus the llms, sitemap, and feed endpoints, `robots.txt`, `/og/**.png`, and the `.md`/`.txt` twins.
- `src/lib/site-index.ts`: source for those endpoints. `faq.ts`, `legal.ts`, `page-meta.ts`: shared copy.
- `src/components/home/**`: the landing page. `src/lib/crate-defaults.ts` reads its numbers from the crate source and `src/lib/snippets.ts` takes its code samples from the docs. The build fails when either no longer matches.
- `src/content/docs/**/*.md`: docs. Frontmatter: `title`, `lede`, `group`, `order`.
- `src/content/blog/*.md`: blog posts.
- `src/site.ts`: identity, nav, footer.
- `icons/`: the "Gq" favicon and app icon set, wired up in `src/site.ts`. `scripts/assemble.ts` also serves it at `/logo.svg` and `/logo.png`.
- `messages/en.json`: the landing page text.

## Conventions

- Callouts are blockquotes: `> [!NOTE]`.
- Comments: none, except a one-line `// why: ...` when a constraint needs one. `brand-check` enforces this.
- UI: run `bunx hmziq-brand find` and `show` before writing markup (see the `brand-ui` skill). Migrations follow `brand-migrate`.
- Prose follows the copywriting rules in the root AGENTS.md.
