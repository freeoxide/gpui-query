import { home_minutes } from "$paraglide/messages/home_minutes.js";
import { home_seconds } from "$paraglide/messages/home_seconds.js";
import cachingGuide from "#src/content/docs/guides/caching.md?raw";
import clientSource from "$repo/crates/gpui-query/src/client/mod.rs?raw";
import bucketSource from "$repo/crates/gpui-query/src/client/bucket/types.rs?raw";
import policySource from "$repo/crates/gpui-query/src/core/policy.rs?raw";
import retrySource from "$repo/crates/gpui-query/src/core/retry.rs?raw";
import optionsSource from "$repo/crates/gpui-query/src/hook/options.rs?raw";

function read(source: string, pattern: RegExp): number {
  const digits = source.match(pattern)?.[1];
  if (!digits) throw new Error(`The crate source no longer matches ${pattern}.`);
  return Number(digits.replaceAll("_", ""));
}

export const ttlMs = read(policySource, /impl Default for CachePolicy[\s\S]*?ttl_ms: ([\d_]+)/);
export const swrTtlMs = read(cachingGuide, /StaleWhileRevalidate \{ ttl_ms: ([\d_]+)/);
export const swrStaleMs = read(cachingGuide, /StaleWhileRevalidate \{ ttl_ms: [\d_]+, stale_ms: ([\d_]+)/);
export const maxRetries = read(retrySource, /impl Default for RetryPolicy[\s\S]*?Self::new\((\d+)\)/);
export const gcTimeMs = read(clientSource, /gc_time_ms: ([\d_]+)/);
export const unusedMs = gcTimeMs * read(bucketSource, /SUCCESS_GC_MULTIPLIER: u32 = (\d+)/);
export const maxPages = read(optionsSource, /max_pages: Some\((\d+)\)/);

const retryBaseMs = read(retrySource, /const fn new\([\s\S]*?retry_delay_ms: ([\d_]+)/);
export const retryDelayMs = (attempt: number): number => retryBaseMs * 2 ** attempt;

export const rustNumber = (ms: number): string => String(ms).replace(/\B(?=(\d{3})+$)/g, "_");
export const seconds = (ms: number): string => home_seconds({ count: ms / 1000 });
export const minutes = (ms: number): string => home_minutes({ count: ms / 60_000 });
