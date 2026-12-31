// Web pages, through the `web` service (it needs the `service:web` grant). Open
// a page, then show it with a `surface` node: browser-host draws it and the
// compositor sends it the pointer and keys, so the app only steers it (where to
// go, back, forward) and hears where it went. It can also fill the page's
// sign-in form from the password vault: `logins` says which saved logins are
// for the page's site (no passwords), and `fill` puts the one picked in.

import { request, stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type { Filled, PageEvent, PageLogins } from "./protocol.ts";

/** How long `logins({ unlock: true })` waits for the passphrase to be typed. */
const UNLOCK_WAIT_MS = 5 * 60 * 1000;

/** What a page tells its app. Each is optional. */
export interface PageListener {
  /** The page is at `url` now. */
  onUrl?: (url: string) => void;
  onTitle?: (title: string | undefined) => void;
  /** Loading started, the head was read, or it all loaded. */
  onLoad?: (load: "started" | "parsed" | "complete") => void;
  /** Whether there's somewhere to go back or forward to. */
  onHistory?: (back: boolean, forward: boolean) => void;
  /**
   * The page was let go while it was hidden, as memory was short, and there's no room
   * to load it again yet. `reload()` tries again; `onLoad` says when it's back.
   */
  onNoRoom?: () => void;
  /** The page took too much memory, so it was stopped. `reload()` loads it again. */
  onStopped?: () => void;
}

export interface Page {
  /** The page's id, for a `surface` node (`service: "web"`). */
  readonly id: string;
  /** Resolves when the page closes: closed by the app, or crashed (with why). */
  readonly closed: Promise<string | undefined>;
  /** Go to what was typed (an address without a scheme gets `https://`). */
  navigate(url: string): Promise<void>;
  back(): Promise<void>;
  forward(): Promise<void>;
  reload(): Promise<void>;
  /**
   * The saved logins for the page's site, and whether it has a form to fill.
   * With `unlock`, a locked vault asks for its passphrase first.
   */
  logins(options?: { unlock?: boolean }): Promise<PageLogins>;
  /**
   * Fill the page's sign-in form with saved login `login` (from `logins`). One with
   * a `site` was saved for another address of the page's site: ask the person
   * first, and say `related` once they agree.
   */
  fill(login: string, options?: { related?: boolean }): Promise<Filled>;
  close(): void;
}

/** Open a page at `url` (a blank one if none). */
export function open(url?: string, listener: PageListener = {}): Promise<Page> {
  return new Promise((resolve, reject) => {
    let opened = false;
    let done = (_why?: string) => {};
    const closed = new Promise<string | undefined>((r) => (done = r));
    const close = stream<PageEvent>(
      "web",
      "open",
      url === undefined ? {} : { url },
      (event) => {
        switch (event.event) {
          case "opened": {
            opened = true;
            const id = event.id;
            const call = (method: string, extra: object = {}) =>
              request<null>("web", method, { id, ...extra }).then(() => undefined);
            resolve({
              id,
              closed,
              navigate: (to) => call("navigate", { url: to }),
              back: () => call("back"),
              forward: () => call("forward"),
              reload: () => call("reload"),
              logins: (o = {}) =>
                request<PageLogins>("web", "logins", { id, unlock: !!o.unlock }, o.unlock ? { timeoutMs: UNLOCK_WAIT_MS } : undefined),
              fill: (login, o = {}) => request<Filled>("web", "fill", { id, login, related: !!o.related }),
              close: () => {
                close();
                done();
              },
            });
            break;
          }
          case "url":
            listener.onUrl?.(event.url);
            break;
          case "title":
            listener.onTitle?.(event.title ?? undefined);
            break;
          case "load":
            listener.onLoad?.(event.load);
            break;
          case "history":
            listener.onHistory?.(event.back, event.forward);
            break;
          case "no_room":
            listener.onNoRoom?.();
            break;
          case "stopped":
            listener.onStopped?.();
            break;
          case "crashed":
            done(event.reason);
            break;
        }
      },
      (error?: RequestError) => {
        if (!opened) reject(error ?? new Error("the page closed before it opened"));
        done(error?.message);
      },
    );
  });
}
