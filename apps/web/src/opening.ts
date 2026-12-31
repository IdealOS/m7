// Opening the app's one page, which browser-host may refuse: it opens no more
// pages while it, or the whole system, is short of memory (#519). The window
// opens all the same and says so, and the address asked for is kept to try again.

import type { RequestError } from "../../../sdk/src/bus.ts";
import { gate, type Gate } from "./ready.ts";

/** What opening needs of a page (the SDK's `web.Page`). */
export interface Navigable {
  navigate(url: string): Promise<void>;
  reload(): Promise<void>;
}

/** Why there's no page, in words for the person. */
export interface Refusal {
  title: string;
  text: string;
}

/** What an open page's events mean for the refusal shown. */
export interface PageNews {
  ready(): void;
  noRoom(): void;
  stopped(): void;
  loading(): void;
}

export interface OpeningOptions<P extends Navigable> {
  /** Open a page at `url`; it calls `on.ready` once the page says anything,
   * `on.noRoom` if it was let go while hidden and can't be loaded again yet,
   * `on.stopped` if it was stopped, and `on.loading` when it loads. */
  open(url: string, on: PageNews): Promise<P>;
  /** The page opened. */
  onPage(page: P): void;
  /** There's no page to show, and why; null once there is one. */
  onRefused(why: Refusal | null): void;
  /** An open page couldn't go to `url`. */
  onFailed(url: string, error: unknown): void;
  /** How long an address waits for a page that never says anything. */
  fallbackMs: number;
  timer?: typeof setTimeout;
}

export interface Opening {
  /** Open the page the first time. A refusal is shown; any other failure is
   * thrown, for session to start the app again (browser-host may be starting). */
  start(url: string): Promise<void>;
  /** Show `url`: in the page, or in a new one if there's none yet. */
  go(url: string): void;
  /** Try to open the address last asked for again. */
  retry(): void;
}

const NO_ROOM: Refusal = {
  title: "There isn’t enough memory for another web page",
  text: "Close another web page or app, then try again.",
};

const STOPPED: Refusal = {
  title: "This page used too much memory",
  text: "It was stopped before it could slow everything else down.",
};

const isRefusal = (e: unknown) => (e as Partial<RequestError> | null)?.code === "limit_exceeded";

export function refusal(e: unknown): Refusal {
  if (isRefusal(e)) return NO_ROOM;
  return { title: "Couldn’t open the page", text: e instanceof Error ? e.message : String(e) };
}

export function opening<P extends Navigable>(o: OpeningOptions<P>): Opening {
  let page: P | undefined;
  let addresses: Gate | undefined;
  let wanted = "";
  let busy = false;
  let letGo = false;
  const loading = () => {
    if (!letGo) return;
    letGo = false;
    o.onRefused(null);
  };
  const gone = (why: Refusal) => () => {
    letGo = true;
    o.onRefused(why);
  };

  const attempt = async () => {
    const url = wanted;
    busy = true;
    try {
      const g = gate((to) => void page?.navigate(to).catch((e: unknown) => o.onFailed(to, e)), o.fallbackMs, o.timer);
      page = await o.open(url, { ready: g.ready, noRoom: gone(NO_ROOM), stopped: gone(STOPPED), loading });
      addresses = g;
      o.onRefused(null);
      o.onPage(page);
      // Another address was asked for meanwhile.
      if (wanted !== url) g.send(wanted);
    } finally {
      busy = false;
    }
  };
  const retry = () => {
    if (letGo) void page?.reload().catch((e: unknown) => o.onFailed(wanted, e));
    if (page || busy) return;
    attempt().catch((e: unknown) => o.onRefused(refusal(e)));
  };
  return {
    async start(url) {
      wanted = url;
      try {
        await attempt();
      } catch (e) {
        if (!isRefusal(e)) throw e;
        o.onRefused(refusal(e));
      }
    },
    go(url) {
      wanted = url;
      if (addresses) addresses.send(url);
      else retry();
    },
    retry,
  };
}

/** The address to start at, from what the window kept before a restart: a web
 * page's, or undefined. */
export function startFrom(kept: unknown): string | undefined {
  return typeof kept === "string" && /^https?:\/\/[^/\s]/i.test(kept) ? kept : undefined;
}
