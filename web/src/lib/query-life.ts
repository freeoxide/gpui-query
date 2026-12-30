import { home_bar_failed } from "$paraglide/messages/home_bar_failed.js";
import { home_bar_request } from "$paraglide/messages/home_bar_request.js";
import { home_lane_cache } from "$paraglide/messages/home_lane_cache.js";
import { home_lane_network } from "$paraglide/messages/home_lane_network.js";
import { home_lane_windows } from "$paraglide/messages/home_lane_windows.js";
import { home_life_dropped } from "$paraglide/messages/home_life_dropped.js";
import { home_life_dropped_at } from "$paraglide/messages/home_life_dropped_at.js";
import { home_life_dropped_caption } from "$paraglide/messages/home_life_dropped_caption.js";
import { home_life_requested } from "$paraglide/messages/home_life_requested.js";
import { home_life_requested_caption } from "$paraglide/messages/home_life_requested_caption.js";
import { home_life_retried } from "$paraglide/messages/home_life_retried.js";
import { home_life_retried_caption } from "$paraglide/messages/home_life_retried_caption.js";
import { home_life_shared } from "$paraglide/messages/home_life_shared.js";
import { home_life_shared_caption } from "$paraglide/messages/home_life_shared_caption.js";
import { home_life_shown } from "$paraglide/messages/home_life_shown.js";
import { home_life_shown_caption } from "$paraglide/messages/home_life_shown_caption.js";
import { home_life_stale } from "$paraglide/messages/home_life_stale.js";
import { home_life_stale_caption } from "$paraglide/messages/home_life_stale_caption.js";
import { home_life_updated } from "$paraglide/messages/home_life_updated.js";
import { home_life_updated_caption } from "$paraglide/messages/home_life_updated_caption.js";
import { home_state_empty } from "$paraglide/messages/home_state_empty.js";
import { home_state_fresh } from "$paraglide/messages/home_state_fresh.js";
import { home_state_stale } from "$paraglide/messages/home_state_stale.js";
import { home_state_unused } from "$paraglide/messages/home_state_unused.js";
import { home_todo_docs } from "$paraglide/messages/home_todo_docs.js";
import { home_todo_ship } from "$paraglide/messages/home_todo_ship.js";
import { home_todo_tag } from "$paraglide/messages/home_todo_tag.js";
import { home_window_title } from "$paraglide/messages/home_window_title.js";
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

interface Moment {
  id: MomentId;
  at: string;
  name: string;
  caption: string;
  result?: string;
}

export const startAt: MomentId = "shared";

export const moments = (): readonly Moment[] => [
  {
    id: "requested",
    at: seconds(0),
    name: home_life_requested(),
    caption: home_life_requested_caption(),
    result: "Started",
  },
  {
    id: "shown",
    at: seconds(fetchMs),
    name: home_life_shown(),
    caption: home_life_shown_caption({ duration: seconds(swrTtlMs) }),
  },
  {
    id: "shared",
    at: seconds(secondOpenMs),
    name: home_life_shared(),
    caption: home_life_shared_caption(),
    result: "CacheHit",
  },
  {
    id: "stale",
    at: seconds(thirdOpenMs),
    name: home_life_stale(),
    caption: home_life_stale_caption(),
    result: "StaleCacheHit",
  },
  {
    id: "retried",
    at: seconds(thirdOpenMs + fetchMs),
    name: home_life_retried(),
    caption: home_life_retried_caption({ first: seconds(firstWait), second: seconds(secondWait) }),
  },
  {
    id: "updated",
    at: seconds(updatedMs),
    name: home_life_updated(),
    caption: home_life_updated_caption(),
  },
  {
    id: "dropped",
    at: home_life_dropped_at(),
    name: home_life_dropped(),
    caption: home_life_dropped_caption({ duration: minutes(unusedMs) }),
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
  const ids = moments().map(({ id }) => id);
  return ids
    .slice(ids.indexOf(first), ids.indexOf(last) + 1)
    .map((id) => visibleAt[id])
    .join(" ");
};

export type BarTone = "window" | "empty" | "fresh" | "stale" | "unused" | "request" | "failed";

interface Bar {
  lane: number;
  from: MomentId;
  to: MomentId;
  tone: BarTone;
  label: string;
  short?: string;
}

export const lanes = () => [
  { name: home_lane_windows(), rows: "2 / 5" },
  { name: home_lane_cache(), rows: "5 / 6" },
  { name: home_lane_network(), rows: "6 / 7" },
];

const windowBar = (lane: number, number: number, from: MomentId): Bar => ({
  lane,
  from,
  to: "updated",
  tone: "window",
  label: home_window_title({ number }),
  short: String(number),
});

export const bars = (): readonly Bar[] => [
  windowBar(2, 1, "requested"),
  windowBar(3, 2, "shared"),
  windowBar(4, 3, "stale"),
  { lane: 5, from: "requested", to: "requested", tone: "empty", label: home_state_empty() },
  { lane: 5, from: "shown", to: "shared", tone: "fresh", label: home_state_fresh() },
  { lane: 5, from: "stale", to: "retried", tone: "stale", label: home_state_stale() },
  { lane: 5, from: "updated", to: "updated", tone: "fresh", label: home_state_fresh() },
  { lane: 5, from: "dropped", to: "dropped", tone: "unused", label: home_state_unused() },
  { lane: 6, from: "requested", to: "requested", tone: "request", label: home_bar_request() },
  { lane: 6, from: "stale", to: "stale", tone: "request", label: home_bar_request() },
  { lane: 6, from: "retried", to: "retried", tone: "failed", label: home_bar_failed() },
];

export const momentLine = (id: MomentId): number => moments().findIndex((moment) => moment.id === id) + 2;

export const firstList = (): readonly string[] => [home_todo_docs(), home_todo_ship()];
export const addedLater = (): string => home_todo_tag();
