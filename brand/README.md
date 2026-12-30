# gpui-query brand assets

`combined.svg` is the master mark, black on transparent: a 6-lobe atom/flower with a central hexagonal **gpui** gear. Edit that file only; the rest is generated from it.

- `logo.svg`: the mark in brand lime (`#9AE600`) on a transparent background.
- `exports/logo.png`: the same mark at 512 px.

The website does not use these files. Its mark is the "Gq" set in `web/icons/`, also shown in the root README and served at `/logo.svg` and `/logo.png`.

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
