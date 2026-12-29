import cachingGuide from "#src/content/docs/guides/caching.md?raw";
import clientSource from "../../../crates/gpui-query/src/client/mod.rs?raw";
import bucketSource from "../../../crates/gpui-query/src/client/bucket/types.rs?raw";
import policySource from "../../../crates/gpui-query/src/core/policy.rs?raw";
import retrySource from "../../../crates/gpui-query/src/core/retry.rs?raw";
import optionsSource from "../../../crates/gpui-query/src/hook/options.rs?raw";

function read(source: string, pattern: RegExp): number {
  const digits = source.match(pattern)?.[1];
  if (!digits) throw new Error(`The crate source no longer matches ${pattern}.`);
  return Number(digits.replaceAll("_", ""));
}

export const ttlMs = read(policySource, /impl Default for CachePolicy[\s\S]*?ttl_ms: ([\d_]+)/);
export const swrTtlMs = read(cachingGuide, /StaleWhileRevalidate \{ ttl_ms: ([\d_]+)/);
export const swrStaleMs = read(cachingGuide, /StaleWhileRevalidate \{ ttl_ms: [\d_]+, stale_ms: ([\d_]+)/);
export const maxRetries = read(retrySource, /impl Default for RetryPolicy[\s\S]*?Self::new\((\d+)\)/);
export const unusedMs =
  read(clientSource, /gc_time_ms: ([\d_]+)/) * read(bucketSource, /SUCCESS_GC_MULTIPLIER: u32 = (\d+)/);
export const maxPages = read(optionsSource, /max_pages: Some\((\d+)\)/);

const retryBaseMs = read(retrySource, /const fn new\([\s\S]*?retry_delay_ms: ([\d_]+)/);
export const retryDelayMs = (attempt: number): number => retryBaseMs * 2 ** attempt;

export const rustNumber = (ms: number): string => ms.toLocaleString("en-US").replaceAll(",", "_");
export const seconds = (ms: number): string => `${ms / 1000}\u00A0s`;
export const minutes = (ms: number): string => `${ms / 60_000} minutes`;
