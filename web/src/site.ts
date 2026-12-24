import { hmziq } from "@hmziqrs/brand-core/presets/hmziq";
import { defineSite } from "@hmziqrs/brand-core/site";

export const repo = "https://github.com/freeoxide/gpui-query";
export const installCommand = "cargo add gpui-query --features hook";

export default defineSite({
  id: "gpui-query",
  preset: hmziq,
  url: "https://gpui-query.freeoxide.com",
  trailingSlash: "always",
  lang: "en",
  name: "gpui-query",
  wordmark: "gpui-query",
  copyright: { holder: "freeoxide", href: "https://freeoxide.com" },
  tagline: "Data loading and caching for GPUI desktop apps, modeled after TanStack Query. MIT licensed.",
  description:
    "A Rust library that loads, caches, retries and shares async data between the views of a GPUI desktop app. Modeled after TanStack Query. MIT licensed.",
  contactEmail: "hmziqrs@gmail.com",
  nav: [
    { label: "Docs", href: "/docs/" },
    { label: "Blog", href: "/blog/" },
    { label: "Changelog", href: "/changelog/" },
    { label: "FAQ", href: "/faq/" },
  ],
  cta: { label: "Get started", href: "/docs/getting-started/installation/" },
  github: repo,
  footer: {
    command: installCommand,
    columns: [
      {
        title: "Documentation",
        links: [
          { label: "Installation", href: "/docs/getting-started/installation/" },
          { label: "Quick start", href: "/docs/getting-started/quick-start/" },
          { label: "Queries", href: "/docs/api/queries/" },
          { label: "Caching", href: "/docs/guides/caching/" },
          { label: "Comparison", href: "/docs/advanced/comparison/" },
          { label: "Changelog", href: "/changelog/" },
          { label: "FAQ", href: "/faq/" },
          { label: "Blog", href: "/blog/" },
        ],
      },
      {
        title: "Community",
        links: [
          { label: "GitHub", href: repo },
          { label: "Issues", href: `${repo}/issues` },
          { label: "crates.io", href: "https://crates.io/crates/gpui-query" },
          { label: "docs.rs", href: "https://docs.rs/gpui-query" },
          { label: "hmziq.rs", href: "https://hmziq.rs" },
        ],
      },
      {
        title: "Legal",
        links: [
          { label: "Privacy policy", href: "/privacy/" },
          { label: "Terms of service", href: "/terms/" },
          { label: "MIT license", href: `${repo}/blob/master/LICENSE` },
        ],
      },
    ],
  },
  socials: [
    { platform: "github", href: repo },
    { platform: "x", href: "https://x.com/hmziqrs", handle: "hmziqrs" },
  ],
  author: {
    name: "hmziqrs",
    symbol: "Hq",
    href: "https://hmziq.rs",
    socials: [
      { platform: "github", href: "https://github.com/hmziqrs" },
      { platform: "x", href: "https://x.com/hmziqrs", handle: "hmziqrs" },
    ],
  },
  firebase: {
    apiKey: "AIzaSyCux3FsCYpaoEyhKoLQQ-9X3NUxao6Uj1U",
    authDomain: "gpui-query.firebaseapp.com",
    projectId: "gpui-query",
    storageBucket: "gpui-query.firebasestorage.app",
    messagingSenderId: "260261054618",
    appId: "1:260261054618:web:8bbc954396f4cbac523723",
    measurementId: "G-V2TY39PKSH",
  },
  feeds: { rss: "/feed.xml", title: "gpui-query Blog" },
  sitemap: "/sitemap-index.xml",
  topics: { tones: { Caching: "teal", Concurrency: "purple", Releases: "pink" } },
  og: {
    image: { src: "/og.png", width: 1200, height: 630, alt: "gpui-query: load and cache data in GPUI apps" },
  },
  icons: { dir: "./icons" },
});
