// What the window runs on: a Mac, or a phone, whose screen has room for one part
// of the app at a time.

import { useSyncExternalStore } from "react";

/** Narrower than the Mac window can be (tauri.conf.json's minWidth). styles.css has the same query. */
export const PHONE = "(max-width: 639px)";

/** Whether the window is a phone's width, kept up to date as it turns or resizes. */
export function usePhone(): boolean {
  return useSyncExternalStore(
    (changed) => {
      const query = window.matchMedia(PHONE);
      query.addEventListener("change", changed);
      return () => query.removeEventListener("change", changed);
    },
    () => window.matchMedia(PHONE).matches,
  );
}

/** What to call this device: "Mac", "iPhone" or "iPad". */
export function deviceName(nav: Pick<Navigator, "userAgent" | "maxTouchPoints"> = navigator): string {
  if (nav.userAgent.includes("iPhone")) return "iPhone";
  // An iPad may say it's a Mac, but no Mac has a touch screen.
  if (nav.userAgent.includes("iPad") || (nav.userAgent.includes("Macintosh") && nav.maxTouchPoints > 1)) return "iPad";
  return "Mac";
}
