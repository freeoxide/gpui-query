import { maxPages, maxRetries, minutes, retryDelayMs, seconds, ttlMs, unusedMs } from "#src/lib/crate-defaults";

const waits = Array.from({ length: maxRetries }, (_, attempt) => seconds(retryDelayMs(attempt)));
const waitList = `${waits.slice(0, -1).join(", ")} and ${waits.at(-1)}`;

export const defaults = [
  { value: seconds(ttlMs), what: "Loaded data stays fresh", option: "QueryOptions::cache_policy" },
  {
    value: `${maxRetries} retries`,
    what: `A failed query is sent again after ${waitList}`,
    option: "QueryOptions::retry_policy",
  },
  { value: "No retry", what: "A failed mutation is not repeated", option: "MutationOptions::retry_policy" },
  {
    value: "Latest wins",
    what: "A second request for the same query replaces the running one",
    option: "QueryOptions::request_policy",
  },
  { value: minutes(unusedMs), what: "Data that no view uses is kept", option: "QueryClient::with_gc_time" },
  {
    value: `${maxPages} pages`,
    what: "An infinite query keeps its last pages",
    option: "InfiniteQueryOptions::max_pages",
  },
];
