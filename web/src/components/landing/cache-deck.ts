export type EntryState = "fresh" | "stale" | "revalidating";
export type LogKind = "net" | "state" | "user";

export interface Entry {
  key: string;
  ttlMs: number;
  state: EntryState;
  expiresAt: number;
  revalidateAt: number;
  doneAt: number;
  lastMs: number;
}

export interface LogLine {
  id: number;
  at: number;
  text: string;
  kind: LogKind;
}

export interface Sim {
  now: number;
  entries: readonly Entry[];
  logs: readonly LogLine[];
  fetches: number;
  logSeq: number;
}

const MAX_LOGS = 9;
const TICK_MS = 150;

export const INITIAL_ENTRIES: readonly Entry[] = [
  { key: "users", ttlMs: 9000, state: "fresh", expiresAt: 5200, revalidateAt: 0, doneAt: 0, lastMs: 142 },
  { key: "repo:zed/zed", ttlMs: 14000, state: "fresh", expiresAt: 11800, revalidateAt: 0, doneAt: 0, lastMs: 96 },
  { key: "releases?page=2", ttlMs: 11000, state: "fresh", expiresAt: 4200, revalidateAt: 0, doneAt: 0, lastMs: 175 },
];

export const INITIAL_LOGS: readonly LogLine[] = [
  { id: 1, at: 0, text: "observers registered · 3", kind: "state" },
  { id: 0, at: 0, text: "QueryClient::new() · gc 300s · policy swr", kind: "state" },
];

const LOG_CLASS: Record<LogKind, string> = {
  user: "text-brand-ink",
  net: "text-foreground/85",
  state: "text-muted-foreground",
};

interface Step {
  entry: Entry;
  note?: { text: string; kind: LogKind };
  fetched?: boolean;
}

function createSim(): Sim {
  return { now: 0, entries: INITIAL_ENTRIES, logs: INITIAL_LOGS, fetches: 3, logSeq: 2 };
}

export function fmtUptime(ms: number): string {
  return `T+${(ms / 1000).toFixed(1).padStart(5, "0")}`;
}

export function fracOf(entry: Entry, now: number): number {
  const remaining = Math.max(0, entry.expiresAt - now);
  return Math.max(0, Math.min(1, remaining / entry.ttlMs));
}

export function statusText(entry: Entry, now: number): string {
  if (entry.state === "fresh") return `ttl ${(Math.max(0, entry.expiresAt - now) / 1000).toFixed(1)}s`;
  if (entry.state === "stale") return "serving stale";
  return "refetching…";
}

export function logClass(kind: LogKind): string {
  return LOG_CLASS[kind];
}

function appendLog(sim: Sim, at: number, text: string, kind: LogKind): Sim {
  const line: LogLine = { id: sim.logSeq, at, text, kind };
  return { ...sim, logSeq: sim.logSeq + 1, logs: [line, ...sim.logs].slice(0, MAX_LOGS) };
}

function advanceEntry(entry: Entry, now: number, rand: () => number): Step {
  if (entry.state === "fresh" && now >= entry.expiresAt) {
    return {
      entry: { ...entry, state: "stale", revalidateAt: now + 1400 + rand() * 1200 },
      note: { text: `${entry.key} · ttl elapsed → stale`, kind: "state" },
    };
  }
  if (entry.state === "stale" && now >= entry.revalidateAt) {
    return {
      entry: { ...entry, state: "revalidating", doneAt: now + 480 + rand() * 420 },
      note: { text: `revalidate ${entry.key} · background`, kind: "state" },
    };
  }
  if (entry.state === "revalidating" && now >= entry.doneAt) {
    const lastMs = Math.floor(60 + rand() * 130);
    return {
      entry: { ...entry, state: "fresh", lastMs, expiresAt: now + entry.ttlMs },
      note: { text: `GET ${entry.key} → 200 · ${String(lastMs)}ms`, kind: "net" },
      fetched: true,
    };
  }
  return { entry };
}

function tick(prev: Sim, now: number, rand: () => number = Math.random): Sim {
  let sim: Sim = { ...prev, now };
  const entries = prev.entries.map((entry) => {
    const step = advanceEntry(entry, now, rand);
    if (step.note) sim = appendLog(sim, now, step.note.text, step.note.kind);
    if (step.fetched) sim = { ...sim, fetches: sim.fetches + 1 };
    return step.entry;
  });
  return { ...sim, entries };
}

function refetch(sim: Sim, key: string, now: number, reduced: boolean): Sim {
  const logged = appendLog(sim, now, `→ refetch("${key}") · manual`, "user");
  const entries = logged.entries.map((entry): Entry => {
    if (entry.key !== key) return entry;
    if (reduced) return { ...entry, state: "fresh", expiresAt: now + entry.ttlMs, lastMs: 118 };
    return { ...entry, state: "revalidating", doneAt: now + 520 };
  });
  return { ...logged, entries, fetches: reduced ? logged.fetches + 1 : logged.fetches };
}

function invalidate(sim: Sim, key: string, now: number): Sim {
  const logged = appendLog(sim, now, `→ invalidate_queries(Exact("${key}"))`, "user");
  const entries = logged.entries.map((entry): Entry => {
    if (entry.key !== key) return entry;
    return { ...entry, state: "stale", expiresAt: now, revalidateAt: now + 1300 };
  });
  return { ...logged, entries };
}

interface RowView {
  shown: EntryState | null;
  chips: HTMLElement[];
  bar: HTMLElement | null;
  status: HTMLElement | null;
}

interface DeckView {
  uptime: HTMLElement | null;
  countEntries: HTMLElement | null;
  countInflight: HTMLElement | null;
  countFetches: HTMLElement | null;
  logs: HTMLElement | null;
  seen: Set<number>;
  rows: Map<string, RowView>;
}

function readRow(el: HTMLElement): RowView {
  return {
    shown: null,
    chips: Array.from(el.querySelectorAll<HTMLElement>("[data-chip]")),
    bar: el.querySelector<HTMLElement>("[data-bar]"),
    status: el.querySelector<HTMLElement>("[data-status]"),
  };
}

function readView(root: HTMLElement): DeckView {
  const rows = new Map<string, RowView>();
  for (const el of Array.from(root.querySelectorAll<HTMLElement>("[data-entry]"))) {
    rows.set(el.dataset.entry ?? "", readRow(el));
  }
  const logs = root.querySelector<HTMLElement>("[data-logs]");
  const seen = new Set<number>();
  for (const li of Array.from(logs?.querySelectorAll<HTMLElement>("[data-log-id]") ?? [])) {
    seen.add(Number(li.dataset.logId));
  }
  return {
    uptime: root.querySelector<HTMLElement>("[data-uptime]"),
    countEntries: root.querySelector<HTMLElement>("[data-count-entries]"),
    countInflight: root.querySelector<HTMLElement>("[data-count-inflight]"),
    countFetches: root.querySelector<HTMLElement>("[data-count-fetches]"),
    logs,
    seen,
    rows,
  };
}

function setText(el: HTMLElement | null, value: number | string): void {
  if (el) el.textContent = String(value);
}

function paintBar(bar: HTMLElement, entry: Entry, now: number): void {
  const busy = entry.state === "revalidating";
  bar.style.width = `${(busy ? 1 : fracOf(entry, now)) * 100}%`;
  bar.classList.toggle("motion-safe:animate-pulse", busy);
  bar.classList.toggle("opacity-60", busy);
}

function paintRow(view: RowView, entry: Entry, now: number): void {
  if (view.shown !== entry.state) {
    for (const chip of view.chips) chip.hidden = chip.dataset.chip !== entry.state;
    view.shown = entry.state;
  }
  if (view.bar) paintBar(view.bar, entry, now);
  setText(view.status, statusText(entry, now));
}

function buildLogItem(line: LogLine): HTMLLIElement {
  const li = document.createElement("li");
  li.dataset.logId = String(line.id);
  li.className = `animate-in fade-in truncate font-mono text-xs ${logClass(line.kind)}`;
  const stamp = document.createElement("span");
  stamp.className = "text-muted-foreground";
  stamp.textContent = `${fmtUptime(line.at)} `;
  li.append(stamp, line.text);
  return li;
}

function syncLogs(view: DeckView, logs: readonly LogLine[]): void {
  const list = view.logs;
  if (!list) return;
  const live = new Set(logs.map((line) => line.id));
  for (const id of view.seen) {
    if (live.has(id)) continue;
    list.querySelector(`[data-log-id="${id}"]`)?.remove();
    view.seen.delete(id);
  }
  for (const line of logs.filter((l) => !view.seen.has(l.id)).reverse()) {
    list.prepend(buildLogItem(line));
    view.seen.add(line.id);
  }
}

function paint(view: DeckView, sim: Sim): void {
  setText(view.uptime, fmtUptime(sim.now));
  for (const entry of sim.entries) {
    const row = view.rows.get(entry.key);
    if (row) paintRow(row, entry, sim.now);
  }
  setText(view.countEntries, sim.entries.length);
  setText(view.countInflight, sim.entries.filter((e) => e.state === "revalidating").length);
  setText(view.countFetches, sim.fetches);
  syncLogs(view, sim.logs);
}

export function mountCacheDeck(root: HTMLElement): void {
  const view = readView(root);
  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  const t0 = Date.now();
  let sim = createSim();
  let timer: number | undefined;

  const apply = (next: Sim): void => {
    sim = next;
    paint(view, sim);
  };
  const start = (): void => {
    if (reduced || document.hidden || timer !== undefined) return;
    timer = window.setInterval(() => apply(tick(sim, Date.now() - t0)), TICK_MS);
  };
  const stop = (): void => {
    if (timer === undefined) return;
    window.clearInterval(timer);
    timer = undefined;
  };

  root.addEventListener("click", (event) => {
    const button =
      event.target instanceof Element ? event.target.closest<HTMLButtonElement>("button[data-action]") : null;
    const key = button?.dataset.key;
    if (!button || !key) return;
    const now = Date.now() - t0;
    if (button.dataset.action === "refetch") apply(refetch(sim, key, now, reduced));
    if (button.dataset.action === "invalidate") apply(invalidate(sim, key, now));
  });
  document.addEventListener("visibilitychange", () => (document.hidden ? stop() : start()));

  apply(sim);
  start();
}
