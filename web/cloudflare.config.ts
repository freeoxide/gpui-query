import { defineConfig } from "cf/config";

export default defineConfig({
  worker: {
    name: "gpui-query",
    compatibilityDate: "2026-11-01",
    domains: ["gpui-query.freeoxide.com"],
    workersDev: false,
    previewUrls: true,
    assets: {
      htmlHandling: "force-trailing-slash",
      notFoundHandling: "404-page",
    },
  },
});
