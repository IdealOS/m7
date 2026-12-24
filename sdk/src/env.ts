// What the SDK uses from the JavaScript environment app-host sets up (and Node
// has too, for tests), reached through globalThis so the SDK declares no globals.

type Env = {
  queueMicrotask(fn: () => void): void;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(timer: unknown): void;
  console: { error(...args: unknown[]): void; warn(...args: unknown[]): void };
};

const env = globalThis as unknown as Env;

export function queueMicrotask(fn: () => void): void {
  env.queueMicrotask(fn);
}

/** Run `fn` in `ms`; returns a function that stops it. */
export function after(ms: number, fn: () => void): () => void {
  const timer = env.setTimeout(fn, ms);
  return () => env.clearTimeout(timer);
}

export function logError(...args: unknown[]): void {
  env.console.error(...args);
}

export function logWarn(...args: unknown[]): void {
  env.console.warn(...args);
}
