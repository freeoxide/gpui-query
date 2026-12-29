import { minutes, retryDelayMs, seconds, swrStaleMs, swrTtlMs, unusedMs } from "#src/lib/crate-defaults";

const fetchMs = 400;
const secondOpenMs = 12_000;
const thirdOpenMs = 45_000;
const firstWait = retryDelayMs(0);
const secondWait = retryDelayMs(1);
const updatedMs = thirdOpenMs + 3 * fetchMs + firstWait + secondWait;

if (secondOpenMs > swrTtlMs || thirdOpenMs < swrTtlMs + fetchMs || thirdOpenMs > swrTtlMs + swrStaleMs) {
  throw new Error("The query life no longer matches the cache policy in the caching guide.");
}

export type MomentId = "requested" | "shown" | "shared" | "stale" | "retried" | "updated" | "dropped";

export interface Moment {
  id: MomentId;
  at: string;
  name: string;
  caption: string;
  result?: string;
}

export const startAt: MomentId = "shared";

export const moments: readonly Moment[] = [
  {
    id: "requested",
    at: seconds(0),
    name: "Requested",
    caption: "Window 1 opens. Nothing is cached, so a request starts.",
    result: "Started",
  },
  {
    id: "shown",
    at: seconds(fetchMs),
    name: "Shown",
    caption: `The list arrives. It counts as fresh for ${seconds(swrTtlMs)}.`,
  },
  {
    id: "shared",
    at: seconds(secondOpenMs),
    name: "Shared",
    caption: "Window 2 opens and shows the same list. No request is sent.",
    result: "CacheHit",
  },
  {
    id: "stale",
    at: seconds(thirdOpenMs),
    name: "Stale",
    caption: "Window 3 opens and shows the old list while a new request runs.",
    result: "StaleCacheHit",
  },
  {
    id: "retried",
    at: seconds(thirdOpenMs + fetchMs),
    name: "Retried",
    caption: `The request fails twice. It is sent again after ${seconds(firstWait)}, then after ${seconds(secondWait)}.`,
  },
  {
    id: "updated",
    at: seconds(updatedMs),
    name: "Updated",
    caption: "The third try works. All three windows show the new list.",
  },
  {
    id: "dropped",
    at: "Closed",
    name: "Dropped",
    caption: `Every window is closed. After ${minutes(unusedMs)} unused, the list is removed.`,
  },
];

export const visibleAt: Record<MomentId, string> = {
  requested: "group-has-[#life-requested:checked]/life:visible",
  shown: "group-has-[#life-shown:checked]/life:visible",
  shared: "group-has-[#life-shared:checked]/life:visible",
  stale: "group-has-[#life-stale:checked]/life:visible",
  retried: "group-has-[#life-retried:checked]/life:visible",
  updated: "group-has-[#life-updated:checked]/life:visible",
  dropped: "group-has-[#life-dropped:checked]/life:visible",
};

export const visibleFrom = (first: MomentId, last: MomentId = first): string => {
  const ids = moments.map(({ id }) => id);
  return ids
    .slice(ids.indexOf(first), ids.indexOf(last) + 1)
    .map((id) => visibleAt[id])
    .join(" ");
};

export type BarTone = "window" | "empty" | "fresh" | "stale" | "unused" | "request" | "failed";

export interface Bar {
  lane: number;
  from: MomentId;
  to: MomentId;
  tone: BarTone;
  label: string;
  short?: string;
}

export const lanes = [
  { name: "Windows", rows: "2 / 5" },
  { name: "Cache", rows: "5 / 6" },
  { name: "Network", rows: "6 / 7" },
] as const;

export const bars: readonly Bar[] = [
  { lane: 2, from: "requested", to: "updated", tone: "window", label: "Window 1", short: "1" },
  { lane: 3, from: "shared", to: "updated", tone: "window", label: "Window 2", short: "2" },
  { lane: 4, from: "stale", to: "updated", tone: "window", label: "Window 3", short: "3" },
  { lane: 5, from: "requested", to: "requested", tone: "empty", label: "Empty" },
  { lane: 5, from: "shown", to: "shared", tone: "fresh", label: "Fresh" },
  { lane: 5, from: "stale", to: "retried", tone: "stale", label: "Stale" },
  { lane: 5, from: "updated", to: "updated", tone: "fresh", label: "Fresh" },
  { lane: 5, from: "dropped", to: "dropped", tone: "unused", label: "Unused" },
  { lane: 6, from: "requested", to: "requested", tone: "request", label: "Request" },
  { lane: 6, from: "stale", to: "stale", tone: "request", label: "Request" },
  { lane: 6, from: "retried", to: "retried", tone: "failed", label: "2 failed" },
];

export const momentLine = (id: MomentId): number => moments.findIndex((moment) => moment.id === id) + 2;

export const firstList = ["Write the docs", "Ship it"];
export const addedLater = "Tag the release";
