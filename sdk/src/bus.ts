// The bus, as app-host's prelude provides it (`__moxon`). Every app process has
// one connection, made by session, which identifies the app to the broker.

import type { SurfaceEvent } from "./protocol.ts";

/** An error from the broker or a service, with its code (such as `not_found`). */
export interface RequestError extends Error {
  code: string;
}

export interface RequestOptions {
  /** How long the broker waits for an answer, instead of its default (30 s). */
  timeoutMs?: number;
}

/** What app-host's prelude puts on `globalThis`. */
export interface Host {
  request(to: string, method: string, params: unknown, options?: RequestOptions): Promise<unknown>;
  stream(
    to: string,
    method: string,
    params: unknown,
    onPart: (part: unknown) => void,
    onEnd: (error?: RequestError, result?: unknown) => void,
  ): () => void;
  surface?(name: string, onEvent: (event: unknown) => void, onEnd?: (error?: RequestError) => void): OwnSurface;
  exit(code?: number): void;
  /** Store base64 data as a blob in db; its hash. */
  storeBlob?(base64: string): Promise<string>;
  /** Which app this is, as app-host says. */
  app?: string;
}

/** What app-host gives apps. It was `__idealos` before SDK 0.2, and still is on a
 * system that hasn't been updated since. */
export function appHost(): Host | undefined {
  const g = globalThis as { __moxon?: Host; __idealos?: Host };
  return g.__moxon ?? g.__idealos;
}

/** This app's id, if app-host said. */
export function appId(): string | undefined {
  return appHost()?.app;
}

function host(): Host {
  const h = appHost();
  if (!h) throw new Error("moxonkit runs inside app-host (no __moxon here)");
  return h;
}

/** Send a request and wait for its answer. */
export function request<T = unknown>(to: string, method: string, params?: unknown, options?: RequestOptions): Promise<T> {
  const h = host();
  return (options ? h.request(to, method, params ?? null, options) : h.request(to, method, params ?? null)) as Promise<T>;
}

/** A streamed request: `onPart` for each part, `onEnd` once (with the error,
 * or with the service's answer). Returns a function that cancels it. */
export function stream<T = unknown, R = unknown>(
  to: string,
  method: string,
  params: unknown,
  onPart: (part: T) => void,
  onEnd?: (error?: RequestError, result?: R) => void,
): () => void {
  return host().stream(to, method, params, onPart as (p: unknown) => void, (onEnd ?? (() => {})) as (e?: RequestError, r?: unknown) => void);
}

/**
 * Store `base64`'s bytes (at most 32 MB) as a blob in db; its hash. Refer to it from
 * a document (`{"$blob": hash}`): until one does, nobody may read it, this app
 * included, and it's let go in time.
 */
export function storeBlob(base64: string): Promise<string> {
  const h = host();
  if (!h.storeBlob) throw new Error("this app-host can't store blobs");
  return h.storeBlob(base64);
}

/** A surface whose pixels the app draws, from `ownSurface`. */
export interface OwnSurface {
  /** Show a frame: `width` × `height` pixels of 8-bit RGBA, top row first. It's
   * stretched to the node's size, so it may be smaller, to be quicker to draw.
   * One that hasn't been taken yet is replaced. */
  draw(width: number, height: number, pixels: Uint8Array | Uint8ClampedArray): void;
  /** Stop offering it: nodes that show it go blank. */
  close(): void;
}

/** What happens to a surface the app draws. */
export type OwnSurfaceEvent =
  | SurfaceEvent
  /** The last frame has been taken: time for the next, if there is one. */
  | { kind: "drawn" };

/**
 * Offer a surface whose pixels the app draws, shown by its `surface` node with
 * `name` as its `id` and no `service`. A `size` event comes once a node shows it,
 * and whenever its size changes: draw it then.
 */
export function ownSurface(
  name: string,
  onEvent: (event: OwnSurfaceEvent) => void,
  onEnd?: (error?: RequestError) => void,
): OwnSurface {
  const h = host();
  if (!h.surface) throw new Error("this app-host has no surfaces for apps to draw");
  return h.surface(name, onEvent as (e: unknown) => void, onEnd);
}

/** End the app's process. */
export function exit(code = 0): void {
  host().exit(code);
}
