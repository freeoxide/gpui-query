import brand from "@hmziqrs/brand-astro/integration";
import { defineConfig } from "astro/config";
import site from "./src/site";

export default defineConfig({
  site: site.url,
  output: "static",
  trailingSlash: "always",
  prefetch: { defaultStrategy: "hover" },
  devToolbar: { enabled: false },
  integrations: [
    brand({
      site: "./src/site.ts",
      check: "error",
      search: true,
      fonts: { sans: true, mono: true, arabic: false },
    }),
  ],
  vite: {
    build: {
      assetsInlineLimit: (path) => (path.endsWith(".woff2") || path.endsWith(".woff") ? false : undefined),
    },
  },
});
