// "Set as background": a photo as the desktop's background, through the same
// `desktop.background` setting Settings writes and the compositor follows.

/** The setting's key. */
export const BACKGROUND_KEY = "desktop.background";

/** The setting's value for a photo filling the screen. */
export function photoBackground(blob: string): { kind: "photo"; blob: string; fit: "cover"; fill: string } {
  return { kind: "photo", blob, fit: "cover", fill: "#000000" };
}
