# gpui-query brand assets

`combined.svg` is the master mark, black on transparent: a 6-lobe atom/flower with a central hexagonal **gpui** gear. Edit that file only; the rest is generated from it.

- `logo.svg`: the mark in brand lime (`#9AE600`) on a transparent background.
- `exports/logo.png`: the same mark at 512 px.
- `web/public/logo.svg` and `web/public/logo.png`: copies served at `/logo.svg` and `/logo.png`.

The favicons and app icons in `web/icons/` are a separate "Gq" set, also used in the root README, that the script does not touch.

## Brand color

| token | oklch | hex | use |
|---|---|---|---|
| `--color-primary` (light) | `oklch(0.841 0.238 128.85)` | `#9AE600` | mark fill |
| `--color-primary` (dark) | `oklch(0.768 0.233 130.85)` | `#7CCF00` | alt shade |

## Regenerate

Requires `rsvg-convert` (`brew install librsvg`). From the repo root:

```sh
bun brand/generate.mjs
```
