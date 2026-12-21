# gpui-query website

Marketing site, blog, and docs for [gpui-query](https://github.com/freeoxide/gpui-query). Built with [Astro](https://astro.build) 7 and the `@hmziqrs/brand-*` 0.3.2 kit, deployed as a static-assets Cloudflare Worker.

## Commands

```bash
bun install        # install dependencies
bun run dev        # dev server on http://localhost:3000
bun run build      # static build to dist/ (Pagefind index included)
bun run preview    # serve the built site
```

Checks: `bun run lint`, `fmt:check`, `brand:check`, `i18n:check`, `doctor`, `check-types`, `test`.

## Deploy

```bash
bun run deploy          # build, then cf deploy ./dist
bun run deploy:preview  # build, then cf previews deploy ./dist
bun run deploy:dry      # build, then cf deploy ./dist --dry-run
```

Set `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`. The `cf` binary needs Node 22.23 or newer.

See [AGENTS.md](./AGENTS.md) for the layout, content rules, and brand kit notes.
