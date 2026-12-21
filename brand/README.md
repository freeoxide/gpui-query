# gpui-query brand assets

Single source of truth for the project mark and its favicon and icon derivatives.

## The mark

`combined.svg` is the master (black on transparent): a 6-lobe atom/flower with a central hexagonal **gpui** gear. It is the design source. Do **not** hand-edit the derivatives; regenerate them.

## Canonical logo

`logo.svg` / `logo.png`: the mark in brand lime (`#9AE600`) on a transparent background. One accent logo, no tile and no light/dark variants.

Used in:
- `web/public/logo.svg` and `web/public/logo.png`: in-page mark and README asset.
- `web/icons/favicon.svg`: vector favicon (same mark).
- `web/icons/favicon.ico`, `apple-touch-icon.png`, `icon-192.png`, `icon-512.png`, `maskable-512.png`: rasters of the mark.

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

This rebuilds `logo.svg` and `exports/*`, then copies the web-facing files into `web/public/` and `web/icons/`. Re-run after editing `combined.svg`.

## exports/

- `logo.png`: 512 px transparent PNG, the README asset.
- `favicon.ico`: 16, 32, and 48 px transparent (PNG-in-ICO).
- `apple-touch-icon.png`: 180 px, iOS home screen.
- `icon-192.png`, `icon-512.png`: PWA manifest icons (`purpose: any`).
- `maskable-512.png`: 512 px opaque dark tile with the mark inside the maskable safe zone.
- `favicon-{16,32,48,180,192,512,1024}.png`, `icon-1024.png`: size archive.
