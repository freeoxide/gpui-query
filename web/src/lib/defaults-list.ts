import { home_default_fresh } from "$paraglide/messages/home_default_fresh.js";
import { home_default_latest } from "$paraglide/messages/home_default_latest.js";
import { home_default_latest_what } from "$paraglide/messages/home_default_latest_what.js";
import { home_default_no_retry } from "$paraglide/messages/home_default_no_retry.js";
import { home_default_no_retry_what } from "$paraglide/messages/home_default_no_retry_what.js";
import { home_default_pages } from "$paraglide/messages/home_default_pages.js";
import { home_default_pages_what } from "$paraglide/messages/home_default_pages_what.js";
import { home_default_retries } from "$paraglide/messages/home_default_retries.js";
import { home_default_retries_what } from "$paraglide/messages/home_default_retries_what.js";
import { home_default_unused_what } from "$paraglide/messages/home_default_unused_what.js";
import { home_default_waits } from "$paraglide/messages/home_default_waits.js";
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

function waitList(): string {
  const waits = Array.from({ length: maxRetries }, (_, attempt) => seconds(retryDelayMs(attempt)));
  return home_default_waits({ earlier: waits.slice(0, -1).join(", "), last: waits.slice(-1).join("") });
}

export const defaults = () => [
  { value: seconds(ttlMs), what: home_default_fresh(), option: "QueryOptions::cache_policy" },
  {
    value: home_default_retries({ count: maxRetries }),
    what: home_default_retries_what({ waits: waitList() }),
    option: "QueryOptions::retry_policy",
  },
  { value: home_default_no_retry(), what: home_default_no_retry_what(), option: "MutationOptions::retry_policy" },
  {
    value: home_default_latest(),
    what: home_default_latest_what(),
    option: "QueryOptions::request_policy",
  },
  {
    value: minutes(gcTimeMs),
    what: home_default_unused_what({ duration: minutes(unusedMs) }),
    option: "QueryClient::with_gc_time",
  },
  {
    value: home_default_pages({ count: maxPages }),
    what: home_default_pages_what(),
    option: "InfiniteQueryOptions::max_pages",
  },
];
