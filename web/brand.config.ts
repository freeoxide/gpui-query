import { defineConfig } from "@hmziqrs/brand-check";

export default defineConfig({
  scopes: [
    {
      name: "web",
      paths: ["src"],
      html: "dist",
      stylesheet: "src/styles/app.css",
      profile: "hmziq",
      enable: ["comments"],
    },
    {
      name: "repo",
      paths: ["."],
      rules: ["suppressions"],
      enable: ["comments"],
    },
    {
      name: "i18n",
      paths: ["src"],
      rules: [],
      enable: ["messages", "locale-links", "intl", "rtl", "literal-text"],
      warn: ["rtl", "literal-text"],
      exempt: { "*": ["**/paraglide/**"] },
    },
  ],
});
