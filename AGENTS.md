# gpui-query

Async state management for [GPUI](https://github.com/zed-industries/gpui), inspired by [TanStack Query](https://tanstack.com/query). Fetch, cache, retry, and synchronize async data without manual lifecycle code. These are library crates; the website lives in `web/`.

## Layout

Workspace (`resolver = "3"`, edition 2024) with three published members:

- `crates/gpui-query`: main crate (v0.3.1), four gated layers (see Feature matrix).
- `crates/gpui-query-http`: satellite (v0.1.0), RFC 9111 `Cache-Control` → `CachePolicy`, URL-keyed `HttpCache<B>` over a pluggable `HttpBackend`. GPUI-free.
- `crates/gpui-query-persist`: satellite (v0.1.0), reference atomic disk `FilePersister` (JSON/bincode) implementing the main crate's async `Persister`.

`gpui-query` layers, each behind a Cargo feature flag:

- `core`: serde-only state machine (`QueryResource`, `MutationResource`, `CachePolicy`, `RetryPolicy`, `QueryKey`). Zero GPUI.
- `client`: `QueryClient` GPUI `Global` (type-partitioned `QueryBucket<T,E>`, GC and retention of unused queries, invalidation, observers).
- `hook`: `use_query` / `use_mutation` / `use_infinite_query`, returning `(Entity, Subscription)`.
- `persist`: async `Persister` trait, `persist_with` debounced driver, `hydrate()`, serializer registries.

The public API is glob re-exported at the crate root (`pub use core::*; pub use client::*; pub use hook::*;`). Import from `gpui_query::`.

## Commands

Task runner is `just` (justfile at repo root). Recipes shown with their raw equivalent.

- Every Rust gate CI runs: `just check`.
- Test everything: `just test` / `cargo test --all-features`.
- Test one layer: `just test-feature hook` / `cargo test --features "hook"`.
- Core-only (no GPUI): `cargo test -p gpui-query --no-default-features --features core`.
- Build all: `cargo build --all-features`.
- Docs: `cargo doc --all-features`.

Default features are `client` only, so bare `cargo test` builds the `core` + `client` test modules but skips the `hook`/`persist`-gated ones. Always use `just test` (`--all-features`) for the full suite.

Web (Astro 7, bun-managed); run from `web/`:

- `just web-install` / `bun install`.
- `just web-dev` / `bun run dev`: dev server on port 3000.
- `just web-build` / `bun run build`: static build to `web/dist/` (`astro build`, then `scripts/assemble.ts`; the brand() integration writes the Pagefind index).
- `just web-preview` / `bun run preview`.
- `just deploy`: triggers the Website workflow, which deploys from `master`.
- `just web-check`: every web gate (`fmt:check`, `lint`, `brand:check:source`, `i18n:check`, `typecheck`, `test`, `build`, `brand:check`, `doctor`).
- Website UI and migration work: `brand-ui` and `brand-migrate` skills (in `.agents/skills/`; `.claude/skills` is a symlink to it).

## Feature matrix

Main crate, strictly additive (`core` ← `client` ← `hook` ← `persist`):

| Layer | Cargo line |
|---|---|
| core only (no GPUI) | `gpui-query = { version = "0.3.1", default-features = false, features = ["core"] }` |
| client (DEFAULT) | `gpui-query = "0.3.1"` |
| hooks | `gpui-query = { version = "0.3.1", features = ["hook"] }` |
| persistence | `gpui-query = { version = "0.3.1", features = ["persist"] }` |

```
default = ["client"]
core    = []
client  = ["core", "dep:gpui", "dep:ahash"]
hook    = ["client"]
persist = ["client", "hook", "dep:serde_json", "dep:thiserror"]
```

Satellites depend on `gpui-query` core-only by default: `gpui-query-http` (optional `reqwest` feature adds `ReqwestBackend`); `gpui-query-persist` hard-depends on `persist+client+hook`.

## Release flow

CHANGELOG-driven. The `CHANGELOG.md` version heading is the source of truth; CI bumps `Cargo.toml` and syncs the version literal into the READMEs, the docs install page, the persistence guide, both skill packs, and this file.

1. Add a `## [x.y.z] - YYYY-MM-DD` section to `CHANGELOG.md`.
2. `just release x.y.z`: verifies the heading, commits `chore: release vX`, pushes master.
3. The push triggers `Changelog Release`: tag, GitHub Release, `cargo publish`, then the Website workflow on `master`.

Manual escape hatches: `just publish <tag>` (Publish Crate Manual), `just deploy` (Website).

A push that touches only `CHANGELOG.md` or a crate does not deploy the site: the release workflow does, once crates.io serves the version.

## Docs site

`web/` is Astro 7 with `@hmziqrs/brand-*` (version in `web/package.json`), bun-managed. It deploys as the `gpui-query` Cloudflare Worker (static assets) through the `cf` CLI, from `web/dist`. Docs are Markdown in `web/src/content/docs/`, served at `/docs/**`; site root is the marketing page.

- `llms.txt` and `llms-full.txt` are Astro endpoints in `web/src/pages/`, fed by `web/src/lib/site-index.ts`. Do NOT hand-edit anything under `web/dist/**`.
- Per-page `.md` and `.txt` alternates (one per public page: append the extension to any URL, e.g. `/docs/guides/caching.md`; root → `/index.{md,txt}`, docs index → `/docs.{md,txt}`) come from the `[...slug].md.ts` and `[...slug].txt.ts` endpoints, and each HTML page advertises them via `<link rel="alternate">`. They run ~80-90% smaller than the HTML.
- Page copy shared between the rendered page and its alternates is authored ONCE: FAQ in `web/src/lib/faq.ts`, privacy and terms in `web/src/lib/legal.ts`, page titles and descriptions in `web/src/lib/page-meta.ts`. Edit there. Never duplicate it into the `.astro` files.
- Search is one combined Pagefind index.
- Trailing slashes are forced: `trailingSlash: "always"` in `web/astro.config.ts` and `htmlHandling: "force-trailing-slash"` in `web/cloudflare.config.ts`.

## Hard rules

Binding on every change; violations are review-blocking.

- Comments: don't comment unless the code can't say it. Inline comments are 1-2 lines max, true invariants only (lock ordering, RFC citations, platform quirks, safety notes). No narration, no change-history notes ("T5:", "fixed:"), no restating what the code already says. Doc comments: one line that adds what the signature cannot (semantics, constraints, gotchas) or an `# Examples` block with doctests, with no summary line above the fence. Docs that restate the item name or narrate the obvious get deleted. `missing_docs`-forced docs use the minimal legal one-liner. Module docs max 3 lines. Test files carry no comments; test names carry intent.
- Skills: load rust-best-practices and rust-testing before writing or reviewing Rust; add rust-async-patterns for async paths and gpui-kit for GPUI-facing code. Run humanizer and humanize-writing over any prose change before merging.
- Copywriting: all prose (comments, READMEs, docs) must read human-written: no em-dash cadence, no rule-of-three padding, no "seamless/robust/leverage" vocabulary.
- Gates: `cargo test --all-features`, `cargo clippy --all-features --all-targets -- -D warnings`, and `cargo doc --all-features --no-deps` (zero warnings) all pass before a change is done. Bare `cargo test` skips the hook/persist modules; that is not a green run.
- API stability: these are published crates. Never remove, rename, or retype a pub item in a patch release. Add instead of break.
- Untrusted input: parsing or deserializing anything from disk or network returns `Err`, never panics. No `unwrap`/`expect`/indexing on unbounded values, and arithmetic on them uses checked or saturating ops. New parse or serde paths get adversarial tests.
- Secrets in errors: error text that can carry user data goes through sanitization before Display, Debug, or serde. New redaction gaps (case or whitespace variants) are bugs, not style.
- Cache semantics: `gpui-query-http` follows RFC 9111. It is a private cache: `max-age` beats `s-maxage`, `no-store` dominates from any position, duplicate directives are first-occurrence-wins, and directive values saturate instead of erroring.
- Disk writes: atomic only. Temp file, fsync, rename, fsync the parent dir. Cache files are `0o600`.
- Perf: no redundant hashing or serialization per debounce or poll cycle. Clone at ownership boundaries, not for convenience.
- Trimming beats adding. Dead code, duplicated plumbing, and comments that restate their docs get deleted, not maintained.
- Every bug fix lands with a test that fails on the old code.

## Conventions

- Lints live in `[workspace.lints]` and `clippy.toml`: 100 lines, 5 parameters and complexity 15 per function, nesting 5, no `unwrap` outside tests, no `unsafe`. Split the code instead of raising a limit; `#[expect]` is only for a public signature that cannot change.
- Tests are inline under `src/tests/` of `gpui-query` (feature-gated per module) and `gpui-query-http`. Naming: `core_*` = layer, `integration_*` = cross-layer, `property_tests` = proptest.
- Shared deps declared once in `[workspace.dependencies]` (serde, serde_json, gpui = "0.3.0", gpui_platform = "0.3.0"); consume via `{ workspace = true }`.
- Author identity is `authors = ["hmziqrs"]` in every published crate (no email).
- Commits are conventional lower-case: `chore:`, `fix:`, `feat:`, `ci:`.
- docs.rs: `all-features = true`, `--cfg docsrs`; `lib.rs` gates `#![cfg_attr(docsrs, feature(doc_cfg))]`.
- Two user-facing Claude Code skill packs live in `skills/`: `gpui-query` (hooks, in-memory caching, invalidation, observers, retry) and `gpui-query-extensions` (HTTP cache headers, disk persistence). They target apps that depend on gpui-query, not work on this repo. Install: `cp -R skills/gpui-query skills/gpui-query-extensions ~/.claude/skills/`.

## Gotchas

- `Cargo.lock` is NOT committed (library convention; `.gitignore` line 4). Do not `git add` it.
- `gpui_platform` is a dev-dependency with `runtime_shaders` on, so macOS builds do not need the Metal Toolchain. An app that depends on `gpui_platform` without that feature does.
- `gpui-query-legacy` 0.1.4 is still on crates.io, but its source is no longer in the tree. A patch would start from the `v0.1.4` tag.
- GPUI is pinned to `gpui = "0.3.0"` on crates.io, with `gpui_platform = "0.3.0"` supplying the platform entry point (`gpui_platform::application()`); 0.2.2's `Application::new()` and `C::Result` context returns are gone.
