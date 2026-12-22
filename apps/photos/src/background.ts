// "Set as background": a photo as the desktop's background, through the same
// `desktop.background` setting Settings writes and the compositor follows.

/** The setting's key. */
export const BACKGROUND_KEY = "desktop.background";

/** The setting's value for a photo filling the screen, for a merge patch: the photo
 * as a reference, which keeps its file, and none of the globe's maps. */
export function photoBackground(blob: string) {
  return { kind: "photo", blob: { $blob: blob }, fit: "cover", fill: "#000000", day: null, night: null };
}
