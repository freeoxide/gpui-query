import type { FaqEntry } from "@hmziqrs/brand-core/faq-search";
import { slug } from "@hmziqrs/brand-core/scroll-spy";

const topics: { topic: string; items: { question: string; answer: string }[] }[] = [
  {
    topic: "Getting Started",
    items: [
      {
        question: "How is gpui-query different from TanStack Query?",
        answer:
          "gpui-query adapts TanStack Query's patterns to Rust and the GPUI framework. It uses Rust's type system for compile-time guarantees, Arc<AtomicBool> for cooperative cancellation, and integrates directly with GPUI's render loop.",
      },
      {
        question: "Can I use gpui-query outside of Zed?",
        answer:
          "gpui-query is designed for the GPUI framework, which powers the Zed editor. While architecturally the Core layer is framework-agnostic, the Hook layer depends on GPUI's reactive primitives.",
      },
      {
        question: "How do I set up QueryClient in my app?",
        answer:
          "Create a QueryClient instance and register it in your GPUI application. The client manages all query resources, caching, and garbage collection. See the Getting Started guide.",
      },
    ],
  },
  {
    topic: "Architecture",
    items: [
      {
        question: "Why does use_query return a tuple instead of an object?",
        answer:
          "use_query returns (Entity<QueryResource<T, E>>, Subscription). Read data and status from the resource entity during render, and store the Subscription to keep the observation alive: dropping it stops updates, which is GPUI's standard lifecycle convention.",
      },
      {
        question: "What happens if my component unmounts during a fetch?",
        answer:
          "The fetch keeps running and its result goes into the cache, so the data is there when the component opens again. With CachePolicy::NoCache or a GC time of 0, the query is dropped with its last component and the result is discarded. A mutation is aborted when its component drops it.",
      },
      {
        question: "What is QuerySignal and when do I check it?",
        answer:
          "QuerySignal is an Arc<AtomicBool> that enables cooperative cancellation. A fetcher with several steps should check it between them and stop early if cancelled. The library does not read it: it stops retrying once a newer request replaces the query.",
      },
    ],
  },
  {
    topic: "Advanced",
    items: [
      {
        question: "Why does LatestWins cancel my in-flight request?",
        answer:
          "LatestWins is a RequestPolicy that ensures only the most recent request's result is used. When a new request arrives, previous in-flight requests are cancelled via their signals, which prevents stale data from overwriting fresh results.",
      },
      {
        question: "How do I persist my query cache?",
        answer:
          "Enable the persist feature and implement the async Persister trait to save and restore query state across restarts. gpui-query supports custom backends (files, databases, KV) and ships a ready-made disk adapter in the gpui-query-persist crate.",
      },
      {
        question: "How do I handle pagination?",
        answer:
          "Use use_infinite_query for paginated data. It supports bidirectional fetching (fetch_next_page_infinite / fetch_previous_page_infinite) and configurable max_pages to limit cached pages.",
      },
      {
        question: "Is there a devtools experience?",
        answer:
          "gpui-query provides ClientDiagnostic types for inspecting cache state, query status, and resource lifecycle.",
      },
    ],
  },
];

export const faqs = topics.flatMap(({ items }) => items);

export const faqEntries: FaqEntry[] = topics.flatMap(({ topic, items }) =>
  items.map(({ question, answer }) => ({ id: slug(question), topic, q: question, blocks: [["p", answer]] })),
);

export const faqBody = topics
  .map(
    ({ topic, items }) =>
      `## ${topic}\n\n${items.map(({ question, answer }) => `### ${question}\n\n${answer}`).join("\n\n")}`,
  )
  .join("\n\n");
