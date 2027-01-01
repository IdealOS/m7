// A video being edited, as pieces: together they're the whole of it, in order, each
// kept or taken out. Nothing is lost until it's saved, so what's taken out can be put
// back. Places are frames, and pieces meet only where videod can cut (`cut_points`): at
// any frame on a device that can code video, elsewhere at the video's keyframes.

export interface Piece {
  /** Its first frame, and the one after its last. */
  readonly from: number;
  readonly to: number;
  readonly kept: boolean;
  /** How many times faster it's to be, if it is: one of `SPEEDS`. */
  readonly speed?: number;
  /** How many frames of the new video it takes to come up from black, and to go to it at
   * its end, if it does. */
  readonly fadeIn?: number;
  readonly fadeOut?: number;
}

/** How long a fade is, in seconds. */
export const FADE = 0.5;

export const SPEEDS: readonly number[] = [1, 2, 4, 8, 16];

export type Pieces = readonly Piece[];

/** What videod says of a video: where it can be cut. */
export interface Film {
  readonly frameRate: number;
  readonly frames: number;
  /** In order, the first of them 0. */
  readonly points: readonly number[];
  /** Any other frame will do too. */
  readonly exact: boolean;
}

/** All of it, kept. */
export const whole = (frames: number): Pieces => [{ from: 0, to: frames, kept: true }];

/** The cut point nearest `frame`; the end is one. */
export function nearest(film: Film, frame: number): number {
  if (film.exact) return Math.max(0, Math.min(film.frames, Math.round(frame)));
  let best = 0;
  for (const p of [...film.points, film.frames]) if (Math.abs(p - frame) < Math.abs(best - frame)) best = p;
  return best;
}

/** The last place the playhead can be. */
export const last = (film: Film): number => (film.exact ? film.frames - 1 : (film.points.at(-1) ?? 0));

/** The cut point after `frame`, or before it; `frame`'s own if there's none. */
export function step(film: Film, frame: number, by: 1 | -1): number {
  if (film.exact) return Math.max(0, Math.min(last(film), frame + by));
  if (by > 0) return film.points.find((p) => p > frame) ?? film.points.at(-1) ?? 0;
  return film.points.findLast((p) => p < frame) ?? 0;
}

/** The cut point about a second after `frame`, or before it. */
export function second(film: Film, frame: number, by: 1 | -1): number {
  const to = Math.max(0, Math.min(last(film), nearest(film, frame + by * film.frameRate)));
  // Keyframes may be further apart.
  return to === frame ? step(film, frame, by) : to;
}

/** Which piece `frame` is in: the last, past the end. */
export function indexAt(pieces: Pieces, frame: number): number {
  const i = pieces.findIndex((p) => frame < p.to);
  return i < 0 ? pieces.length - 1 : i;
}

/** As it's kept: with nothing in it that's undefined. */
const plain = ({ from, to, kept, speed, fadeIn, fadeOut }: { [K in keyof Piece]: Piece[K] | undefined } & Pick<Piece, "from" | "to" | "kept">): Piece => ({
  from,
  to,
  kept,
  ...(speed === undefined ? {} : { speed }),
  ...(fadeIn === undefined ? {} : { fadeIn }),
  ...(fadeOut === undefined ? {} : { fadeOut }),
});

/** The piece `at` is in, made two there. The same pieces if two meet there already. */
export function split(pieces: Pieces, at: number): Pieces {
  const i = pieces.findIndex((p) => p.from < at && at < p.to);
  const p = pieces[i];
  if (!p) return pieces;
  // Each keeps the fade at its own end.
  return pieces.toSpliced(i, 1, plain({ ...p, to: at, fadeOut: undefined }), plain({ ...p, from: at, fadeIn: undefined }));
}

/** Piece `i` taken out, or put back. */
export function toggled(pieces: Pieces, i: number): Pieces {
  const p = pieces[i];
  return p ? pieces.with(i, { ...p, kept: !p.kept }) : pieces;
}

/** Piece `i` at `speed`. */
export function sped(pieces: Pieces, i: number, speed: number): Pieces {
  const p = pieces[i];
  if (!p || (p.speed ?? 1) === speed) return pieces;
  return pieces.with(i, plain({ ...p, speed: speed === 1 ? undefined : speed }));
}

/** Piece `i` fading at one end, or not any more. */
export function faded(film: Film, pieces: Pieces, i: number, end: "fadeIn" | "fadeOut"): Pieces {
  const p = pieces[i];
  return p ? pieces.with(i, plain({ ...p, [end]: p[end] === undefined ? Math.round(FADE * film.frameRate) : undefined })) : pieces;
}

/** A piece's or title's fades as they'll be: no more than half of its `frames` each. */
export const within = (fade: number | undefined, frames: number): number => Math.min(fade ?? 0, Math.floor(frames / 2));

/** Everything before `at` taken out, and what it's in kept from there on. */
export function startHere(pieces: Pieces, at: number): Pieces {
  if (at <= 0 || at >= end(pieces)) return pieces;
  const cut = split(pieces, at);
  const here = indexAt(cut, at);
  return cut.map((p, i) => (i < here ? { ...p, kept: false } : i === here ? { ...p, kept: true } : p));
}

/** Everything from `at` on taken out, and what comes just before it kept. */
export function endHere(pieces: Pieces, at: number): Pieces {
  if (at <= 0 || at >= end(pieces)) return pieces;
  const cut = split(pieces, at);
  const here = indexAt(cut, at);
  return cut.map((p, i) => (i >= here ? { ...p, kept: false } : i === here - 1 ? { ...p, kept: true } : p));
}

const end = (pieces: Pieces) => pieces.at(-1)?.to ?? 0;

/** A stretch that's kept, all at one speed. */
export interface Part {
  from: number;
  to: number;
  speed?: number;
  fadeIn?: number;
  fadeOut?: number;
}

/** What's kept, pieces that meet being one part if they're as fast: what videod is to copy. */
export function parts(pieces: Pieces): Part[] {
  const out: Part[] = [];
  for (const { from, to, kept, speed, fadeIn, fadeOut } of pieces) {
    if (!kept) continue;
    const last = out.at(-1);
    if (last?.to === from && last.speed === speed && last.fadeOut === undefined && fadeIn === undefined) last.to = to;
    else out.push({ from, to, ...(speed === undefined ? {} : { speed }), ...(fadeIn === undefined ? {} : { fadeIn }) });
    if (fadeOut !== undefined) out.at(-1)!.fadeOut = fadeOut;
  }
  return out;
}

/** Whether saving would only make a copy. */
export const untouched = (pieces: Pieces): boolean => pieces.every((p) => p.kept && p.speed === undefined && p.fadeIn === undefined && p.fadeOut === undefined);

/** Pieces as a document keeps them. */
export const written = (pieces: Pieces) => pieces.map(plain);

/** Pieces read from a document: null if they aren't this film's. */
export function read(data: unknown, film: Film): Pieces | null {
  if (!Array.isArray(data) || data.length === 0) return null;
  const points = new Set(film.points);
  const out: Piece[] = [];
  let at = 0;
  for (const p of data as Partial<Piece>[]) {
    const { from, to, kept, speed, fadeIn, fadeOut } = p ?? {};
    if (from !== at || typeof to !== "number" || to <= from || typeof kept !== "boolean") return null;
    if (!(points.has(from) || (film.exact && Number.isInteger(from)))) return null;
    if (speed !== undefined && !(film.exact && speed > 1 && SPEEDS.includes(speed))) return null;
    if (![fadeIn, fadeOut].every((f) => f === undefined || (film.exact && Number.isInteger(f) && f > 0))) return null;
    out.push(plain({ from, to, kept, speed, fadeIn, fadeOut }));
    at = to;
  }
  return at === film.frames ? out : null;
}

/** A place in a video, to a tenth of a second: "0:05.3", "1:02:03.0". */
export function clock(secs: number): string {
  const tenths = Math.max(0, Math.round((Number.isFinite(secs) ? secs : 0) * 10));
  const s = Math.floor(tenths / 10);
  const [h, m] = [Math.floor(s / 3600), Math.floor((s % 3600) / 60)];
  const ss = `${String(s % 60).padStart(2, "0")}.${tenths % 10}`;
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}
