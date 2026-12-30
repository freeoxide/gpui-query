import {
  gcTimeMs,
  maxPages,
  maxRetries,
  minutes,
  retryDelayMs,
  seconds,
  ttlMs,
  unusedMs,
} from "#src/lib/crate-defaults";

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
    what: "A fetch_query call during a fetch replaces it",
    option: "QueryOptions::request_policy",
  },
  {
    value: minutes(gcTimeMs),
    what: `An unused query is kept (${minutes(unusedMs)} once it has loaded)`,
    option: "QueryClient::with_gc_time",
  },
  {
    value: `${maxPages} pages`,
    what: "An infinite query keeps its last pages",
    option: "InfiniteQueryOptions::max_pages",
  },
];
