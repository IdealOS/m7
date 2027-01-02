// What the window runs on: a Mac, or a phone, whose screen has room for one part
// of the app at a time.

import { useEffect, useSyncExternalStore } from "react";

/** Narrower than the Mac window can be (tauri.conf.json's minWidth), or a phone on its side.
 * styles.css has the same query. */
export const PHONE = "(max-width: 639px), (max-height: 479px) and (pointer: coarse)";

/** Whether the window is a phone's size, kept up to date as it turns or resizes. */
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

/**
 * On a phone, keep the page still under the keyboard. iOS leaves the page its full
 * height and scrolls it to show a field, taking the top bar under the clock. This
 * gives styles.css the height that's left as `--visible-height`, and scrolls back.
 */
export function useStillPage(phone: boolean): void {
  useEffect(() => {
    const viewport = window.visualViewport;
    if (!phone || !viewport) return;
    const root = document.documentElement;
    const fit = () => {
      root.style.setProperty("--visible-height", `${viewport.height}px`);
      if (window.scrollY !== 0) window.scrollTo(0, 0);
    };
    fit();
    viewport.addEventListener("resize", fit);
    viewport.addEventListener("scroll", fit);
    window.addEventListener("scroll", fit);
    return () => {
      viewport.removeEventListener("resize", fit);
      viewport.removeEventListener("scroll", fit);
      window.removeEventListener("scroll", fit);
      root.style.removeProperty("--visible-height");
    };
  }, [phone]);
}

/** What to call this device: "Mac", "iPhone" or "iPad". */
export function deviceName(nav: Pick<Navigator, "userAgent" | "maxTouchPoints"> = navigator): string {
  if (nav.userAgent.includes("iPhone")) return "iPhone";
  // An iPad may say it's a Mac, but no Mac has a touch screen.
  if (nav.userAgent.includes("iPad") || (nav.userAgent.includes("Macintosh") && nav.maxTouchPoints > 1)) return "iPad";
  return "Mac";
}
