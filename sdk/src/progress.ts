// Progress: how far something an app asked a service for has got, the same way
// everywhere (crates/protocol/src/progress.rs). A service method that can take a
// while, asked as a streamed request, sends `{progress}` parts as it goes and then
// answers. `requestWithProgress` asks that way; `loadWithProgress` keeps it in
// signals; `progressBar` and `progressText` show it.

import { type RequestError, stream } from "./bus.ts";
import type { Progress, ProgressPart } from "./protocol.ts";
import { signal } from "./signals.ts";
import { hstack, label, type Prop, rect, type StackProps, type UiNode, vstack } from "./ui.ts";

/** A request under way: its answer, and a way to stop waiting for it. */
export interface ProgressRequest<T> {
  /** The service's answer, or its error (with `code`). Never settles once cancelled. */
  readonly result: Promise<T>;
  /** Stop waiting: the service is told, and stops if it can. */
  cancel(): void;
}

const isPart = (p: unknown): p is ProgressPart =>
  typeof p === "object" && p !== null && typeof (p as { progress?: { done?: unknown } }).progress?.done === "number";

/**
 * Ask `to` for `method` as a streamed request: `onProgress` hears each
 * `{progress}` part, and `result` is the answer. A service that sends no
 * progress just answers.
 */
export function requestWithProgress<T = unknown>(
  to: string,
  method: string,
  params: unknown,
  onProgress: (p: Progress) => void,
): ProgressRequest<T> {
  let cancel = () => {};
  const result = new Promise<T>((resolve, reject) => {
    cancel = stream<unknown, T>(
      to,
      method,
      params ?? null,
      (part) => {
        if (isPart(part)) onProgress(part.progress);
      },
      (error, answer) => (error ? reject(error) : resolve(answer as T)),
    );
  });
  return { result, cancel: () => cancel() };
}

/** Where a [`loadWithProgress`] is. */
export type ProgressLoadState = "loading" | "done" | "failed";

/** A [`requestWithProgress`] kept in signals, for the UI to follow. */
export interface ProgressLoad<T> extends ProgressRequest<T> {
  /** How far it has got: null until the service says. */
  readonly progress: () => Progress | null;
  readonly state: () => ProgressLoadState;
  /** Why it failed. */
  readonly error: () => RequestError | null;
}

/** [`requestWithProgress`], with how it's going in signals. */
export function loadWithProgress<T = unknown>(to: string, method: string, params?: unknown): ProgressLoad<T> {
  const [progress, setProgress] = signal<Progress | null>(null);
  const [state, setState] = signal<ProgressLoadState>("loading");
  const [error, setError] = signal<RequestError | null>(null);
  const req = requestWithProgress<T>(to, method, params ?? null, (p) => setProgress(p));
  req.result.then(
    () => setState("done"),
    (e: RequestError) => {
      setError(e);
      setState("failed");
    },
  );
  return { ...req, progress, state, error };
}

/** How far along, 0 to 1, if the total is known. */
export function progressFraction(p: Progress | null | undefined): number | null {
  if (!p || p.total === undefined || p.total === null) return null;
  if (p.total <= 0) return 1;
  return Math.min(1, Math.max(0, p.done / p.total));
}

/** A count of bytes for people: "940 bytes", "12 KB", "1.2 MB", "3.4 GB". */
export function byteText(n: number): string {
  if (n < 1000) return `${n} byte${n === 1 ? "" : "s"}`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = n / 1000;
  let i = 0;
  while (v >= 1000 && i < units.length - 1) {
    v /= 1000;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

/**
 * Progress in words: "1.2 MB of 4.5 MB", "12 of 40", "3.1 MB" when the total
 * isn't known; with what it's doing now first ("IMG_2041.HEIC · 3 of 40"). For
 * items, `noun` names them ("12 of 40 files").
 */
export function progressText(p: Progress | null | undefined, noun?: string): string {
  if (!p) return "";
  const bytes = (p.unit ?? "bytes") === "bytes";
  const amount = (n: number) => (bytes ? byteText(n) : `${n}`);
  const known = p.total !== undefined && p.total !== null;
  let text = known ? `${amount(p.done)} of ${amount(p.total!)}` : amount(p.done);
  if (!bytes && noun) text += ` ${noun}`;
  return p.step ? `${p.step} · ${text}` : text;
}

export interface ProgressBarProps extends StackProps {
  /** What to show; null hides the bar's fill (nothing yet). */
  value: Prop<Progress | null | undefined>;
  /** Show the words (`progressText`) under the bar (default true). */
  text?: Prop<boolean>;
  /** Names the items for `progressText` ("files"). */
  noun?: string;
  /** The bar's height in px (default 6). */
  thickness?: number;
}

/**
 * A bar that fills as `value` gets done. Without a total it's a soft stripe of
 * the accent across the whole track: something is happening, but not how far
 * it has got. For work with an item under way (`item`), a thinner second bar
 * shows that item.
 */
export function progressBar(props: ProgressBarProps): UiNode {
  const { value, text = true, noun, thickness = 6, ...rest } = props;
  const p = () => (typeof value === "function" ? value() : value) ?? null;
  const showText = () => (typeof text === "function" ? text() : text);
  const bar = (of: () => Progress | null, h: number) => {
    const fraction = () => progressFraction(of());
    const known = () => fraction() !== null;
    const r = h / 2;
    return hstack(
      { h, hidden: () => of() === null },
      rect({ h, radius: r, color: "$accent", w: () => percent(fraction() ?? 0), hidden: () => !known() || fraction() === 0 }),
      rect({ h, radius: r, color: "$track", grow: 1, hidden: () => !known() }),
      rect({ h, radius: r, color: "$track", gradient: ["$track", "$accent", "$track"], gradient_angle: 90, grow: 1, hidden: known }),
    );
  };
  return vstack(
    { gap: 4, ...rest },
    bar(p, thickness),
    bar(() => p()?.item ?? null, Math.max(2, Math.round(thickness / 2))),
    label({ text: () => progressText(p(), noun), size: 12, color: "$muted", hidden: () => !showText() || p() === null }),
  );
}

const percent = (f: number): `${number}%` => `${Math.round(f * 1000) / 10}%`;
