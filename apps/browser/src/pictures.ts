// Which of a document's fields hold pictures, so Documents can show them
// rather than their blobs' hashes. Apart from the UI so it can be tested.

/** The blob fields that hold pictures, by document type (from schemas/).
 * Other blobs (a track's audio, an app's bundle, attachments of any kind)
 * aren't fetched: they can be large, and most aren't images. */
const PICTURES: Record<string, readonly string[]> = {
  Image: ["blob"],
  Contact: ["photo"],
  App: ["icon"],
  Track: ["artwork"],
  TextDocument: ["images"],
};

/** The most pictures one field shows. */
export const MAX_PICTURES = 12;

/** A blob value's hash: `{ $blob: hash }`, the hash 64 lowercase hex digits. */
function hashOf(v: unknown): string | undefined {
  const h = (v as { $blob?: unknown } | null)?.$blob;
  return typeof h === "string" && /^[0-9a-f]{64}$/.test(h) ? h : undefined;
}

/** The pictures in field `field` of a `type` document whose value is `v`, by
 * their blobs' hashes: one, or each of a list's. None for other fields. */
export function pictures(type: string, field: string, v: unknown): string[] {
  if (!PICTURES[type]?.includes(field)) return [];
  const values = Array.isArray(v) ? v : [v];
  return values.map(hashOf).filter((h): h is string => h !== undefined);
}
