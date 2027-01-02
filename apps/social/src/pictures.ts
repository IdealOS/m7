// The pictures of a post being written, apart from the UI so it can be tested:
// how many, what sizes to try so Bluesky takes them, and how they're kept in a
// SocialPost.

import { blobOf, type Picture, positive } from "../../../sdk/src/picture.ts";

/** The most pictures a Bluesky post may have. */
export const MOST_PICTURES = 4;
/** The largest file Bluesky takes for one, in bytes. */
export const MOST_BYTES = 2_000_000;
/** The longest description of one, in characters. */
export const MOST_ALT = 2000;
/** The longest side a picture is posted with, in pixels: more isn't shown. */
export const LONGEST = 2000;

/** A picture on the post being written. */
export interface Attached {
  readonly key: string;
  readonly picture: Picture;
  /** A PNG, such as a screenshot: posted as one if it's small enough, so words stay sharp. */
  readonly sharp: boolean;
  /** What it shows, for people who can't see it. */
  readonly alt: string;
}

/** A picture as it's posted, and as a SocialPost keeps it. */
export interface Sent {
  readonly blob: string;
  readonly w: number;
  readonly h: number;
  readonly alt: string;
}

/** `p`'s size with no side over `longest`, never larger than it was. */
export function within(p: { w: number; h: number }, longest: number): { w: number; h: number } {
  const k = Math.min(1, longest / Math.max(p.w, p.h));
  return { w: Math.max(1, Math.round(p.w * k)), h: Math.max(1, Math.round(p.h * k)) };
}

export interface Try {
  readonly format: "png" | "jpeg";
  readonly w: number;
  readonly h: number;
}

/** The ways to make `a` a file, best first: the first of at most `MOST_BYTES` is posted. */
export function triesFor(a: Pick<Attached, "picture" | "sharp">): Try[] {
  const jpegs = [LONGEST, 1400, 1000, 700].map((side): Try => ({ format: "jpeg", ...within(a.picture, side) }));
  // A small picture is the same size each time.
  const sizes = jpegs.filter((t, i) => i === 0 || t.w !== jpegs[i - 1]!.w || t.h !== jpegs[i - 1]!.h);
  return a.sharp ? [{ format: "png", ...within(a.picture, LONGEST) }, ...sizes] : sizes;
}

/** `to` with `more` added: one already there isn't added twice, and past
 * `MOST_PICTURES` none are (`full` says so). */
export function withPicture(to: readonly Attached[], more: Attached): { list: readonly Attached[]; full: boolean } {
  if (to.some((a) => a.picture.blob === more.picture.blob && a.picture.turn === more.picture.turn)) return { list: to, full: false };
  return to.length >= MOST_PICTURES ? { list: to, full: true } : { list: [...to, more], full: false };
}

/** A SocialPost's pictures, leaving out any that make no sense. */
export function sentOf(v: unknown): Sent[] {
  if (!Array.isArray(v)) return [];
  return v.flatMap((i: Record<string, unknown> | null): Sent[] => {
    const [blob, w, h] = [blobOf(i?.blob), positive(i?.w), positive(i?.h)];
    return blob && w && h ? [{ blob, w, h, alt: typeof i?.alt === "string" ? i.alt : "" }] : [];
  });
}

/** Pictures as a SocialPost keeps them: naming their blobs keeps those in db,
 * and lets sociald read them for this app. */
export const keptPictures = (pictures: readonly Sent[]): Record<string, unknown>[] => pictures.map(({ blob, ...p }) => ({ blob: { $blob: blob }, ...p }));

/** Pictures as sociald's `post` takes them. */
export const postedPictures = (pictures: readonly Sent[]): Record<string, unknown>[] => pictures.map((p) => ({ blob: p.blob, alt: p.alt, width: p.w, height: p.h }));
