import { hmziq } from "@hmziqrs/brand-core/presets/hmziq";
import { defineSite } from "@hmziqrs/brand-core/site";

const REPO = "https://github.com/freeoxide/gpui-query";

export default defineSite({
  id: "gpui-query",
  preset: hmziq,
  url: "https://gpui-query.freeoxide.com",
  trailingSlash: "always",
  name: "gpui-query",
  wordmark: "gpui-query",
  maker: "by freeoxide",
  credit: false,
  signature: false,
  tagline: "Async state management for GPUI.",
  description:
    "Zero-boilerplate async state management for GPUI. Brings TanStack Query patterns to Rust and the Zed editor's GPUI framework with caching, retry, cooperative cancellation, and persistence.",
  lang: "en",
  contactEmail: "hmziqrs@gmail.com",
  github: REPO,
  copyright: { holder: "freeoxide", href: "https://freeoxide.com" },
  author: { name: "hmziqrs", symbol: "Hq", href: "https://github.com/hmziqrs" },
  firebase: {
    apiKey: "AIzaSyCux3FsCYpaoEyhKoLQQ-9X3NUxao6Uj1U",
    authDomain: "gpui-query.firebaseapp.com",
    projectId: "gpui-query",
    storageBucket: "gpui-query.firebasestorage.app",
    messagingSenderId: "260261054618",
    appId: "1:260261054618:web:8bbc954396f4cbac523723",
    measurementId: "G-V2TY39PKSH",
  },
  feeds: { rss: "/feed.xml" },
  sitemap: "/sitemap-index.xml",
  nav: [
    { label: "Docs", href: "/docs/" },
    { label: "Blog", href: "/blog/" },
    { label: "Changelog", href: "/changelog/" },
    { label: "FAQ", href: "/faq/" },
  ],
  cta: { label: "Get started", href: "/docs/getting-started/installation/" },
  footer: {
    variant: "calm",
    columns: [
      {
        title: "Documentation",
        links: [
          { label: "Getting Started", href: "/docs/getting-started/installation/" },
          { label: "Core Concepts", href: "/docs/" },
          { label: "API", href: "/docs/api/queries/" },
        ],
      },
      {
        title: "Community",
        links: [
          { label: "GitHub", href: REPO },
          { label: "Blog", href: "/blog/" },
          { label: "Changelog", href: "/changelog/" },
          { label: "FAQ", href: "/faq/" },
        ],
      },
      {
        title: "Legal",
        links: [
          { label: "Privacy Policy", href: "/privacy/" },
          { label: "Terms of Service", href: "/terms/" },
          { label: "MIT License", href: `${REPO}/blob/master/LICENSE` },
        ],
      },
    ],
  },
  socials: [
    { platform: "github", href: REPO },
    { platform: "x", href: "https://x.com/hmziqrs" },
  ],
  topics: { tones: { Caching: "teal", Concurrency: "purple", Releases: "pink" } },
  og: { image: { src: "/og.png", width: 1200, height: 630, alt: "gpui-query: async state management for GPUI" } },
  icons: { dir: "./icons" },
});
