// Going back with a finger on a phone, as iOS's own apps do: the screen follows it to
// the right, and what's under it shows. WebKit's own gesture goes through a page's
// history, which this app has none of.

import { useEffect, useRef } from "react";
import type { RefObject } from "react";

/** How near the left edge, in pixels, a swipe goes back whatever is under the finger. */
const EDGE = 30;
/** How far a finger goes before it's clear which way. */
const SLOP = 10;
/** A finger held still this long, in milliseconds, is selecting text. */
const HELD = 400;
/** How much of the screen a slow swipe crosses to go back. */
const FAR = 0.4;
/** Pixels a millisecond: a flick this fast goes back however short it is. */
const FLICK = 0.4;
const SETTLE = 220;

interface Swipe {
  id: number;
  target: EventTarget | null;
  x: number;
  y: number;
  at: number;
  edge: boolean;
  /** The screen that moves, and where to, once it's clear that it's a swipe. */
  screen: HTMLElement | null;
  going: Back | null;
  /** The finger's last two places, for its speed. */
  last: { x: number; at: number };
  speed: number;
}

/** Whether a sideways finger on `target` is for something else: text, or what scrolls that way. */
function hasOwnUse(target: EventTarget | null, root: HTMLElement): boolean {
  if (!(target instanceof Element)) return false;
  if (target.closest("input, textarea, select, [contenteditable=true]")) return true;
  for (let el: Element | null = target; el && el !== root; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth && /auto|scroll/.test(getComputedStyle(el).overflowX)) {
      // Up and down alone makes the other `auto` as well.
      if (el.scrollWidth - el.clientWidth > 1) return true;
    }
  }
  return false;
}

export interface Back {
  /** The screen to move, within the app. */
  screen: string;
  /** It began, or didn't go through: whether to show what's under the screen. */
  onPeek?(on: boolean): void;
  onBack(): void;
}

/** Has a swipe to the right within `root` go `back`, where there's somewhere to go. */
export function useSwipeBack(root: RefObject<HTMLElement | null>, back: Back | null): void {
  const latest = useRef(back);
  useEffect(() => {
    latest.current = back;
  });
  const on = back !== null;
  useEffect(() => {
    const app = root.current;
    if (!on || !app) return;
    let swipe: Swipe | null = null;
    let settling: { screen: HTMLElement; timer: number } | null = null;

    const clear = (screen: HTMLElement) => {
      screen.classList.remove("swiped");
      screen.style.removeProperty("transform");
      screen.style.removeProperty("transition");
    };
    /** Let the screen go the rest of the way, or back to its place. */
    const settle = (screen: HTMLElement, going: Back | null, away: boolean) => {
      const time = window.matchMedia("(prefers-reduced-motion: reduce)").matches ? 0 : SETTLE;
      screen.style.transition = `transform ${time}ms ease-out`;
      screen.style.transform = away ? "translateX(100%)" : "translateX(0)";
      const timer = window.setTimeout(() => {
        settling = null;
        clear(screen);
        if (away) going?.onBack();
        else going?.onPeek?.(false);
      }, time);
      settling = { screen, timer };
    };
    const start = (e: TouchEvent) => {
      // A second finger isn't a swipe.
      if (swipe || settling || e.touches.length !== 1) return cancel();
      const t = e.touches[0];
      const edge = t.clientX <= EDGE;
      if (!edge && hasOwnUse(t.target, app)) return;
      swipe = {
        id: t.identifier,
        target: t.target,
        x: t.clientX,
        y: t.clientY,
        at: e.timeStamp,
        edge,
        screen: null,
        going: null,
        last: { x: t.clientX, at: e.timeStamp },
        speed: 0,
      };
    };
    const move = (e: TouchEvent) => {
      if (!swipe) return;
      const t = [...e.touches].find((x) => x.identifier === swipe?.id);
      if (!t) return;
      const [x, y] = [t.clientX - swipe.x, t.clientY - swipe.y];
      if (!swipe.screen) {
        if (Math.hypot(x, y) < SLOP) return;
        const sideways = x > 0 && x > Math.abs(y) * (swipe.edge ? 1 : 2);
        const held = !swipe.edge && e.timeStamp - swipe.at > HELD;
        const going = latest.current;
        // A row picked up follows the finger by itself.
        const dragging = app.querySelector(".lifted") !== null;
        const screen = going && app.querySelector<HTMLElement>(going.screen);
        // Not cancelable: the page is scrolling already.
        if (!sideways || held || dragging || !screen || !e.cancelable) {
          swipe = null;
          return;
        }
        swipe.screen = screen;
        swipe.going = going;
        screen.classList.add("swiped");
        going.onPeek?.(true);
        // What's under the finger isn't being pressed after all, as when a page scrolls.
        swipe.target?.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, pointerType: "touch" }));
      }
      e.preventDefault();
      const since = e.timeStamp - swipe.last.at;
      if (since > 0) swipe.speed = (t.clientX - swipe.last.x) / since;
      swipe.last = { x: t.clientX, at: e.timeStamp };
      swipe.screen.style.transform = `translateX(${Math.max(0, x)}px)`;
    };
    const end = (e: TouchEvent) => {
      const s = swipe;
      if (!s || [...e.touches].some((t) => t.identifier === s.id)) return;
      swipe = null;
      if (!s.screen) return;
      e.preventDefault();
      // A finger that stopped before it let go isn't flicking.
      const speed = e.timeStamp - s.last.at > 80 ? 0 : s.speed;
      const far = s.last.x - s.x > s.screen.clientWidth * FAR;
      settle(s.screen, s.going, speed > FLICK || (far && speed > -FLICK));
    };
    const cancel = () => {
      const s = swipe;
      swipe = null;
      if (s?.screen) settle(s.screen, s.going, false);
    };
    app.addEventListener("touchstart", start, { passive: true });
    app.addEventListener("touchmove", move, { passive: false });
    app.addEventListener("touchend", end);
    app.addEventListener("touchcancel", cancel);
    return () => {
      app.removeEventListener("touchstart", start);
      app.removeEventListener("touchmove", move);
      app.removeEventListener("touchend", end);
      app.removeEventListener("touchcancel", cancel);
      if (settling) {
        window.clearTimeout(settling.timer);
        clear(settling.screen);
      }
      if (swipe?.screen) clear(swipe.screen);
    };
  }, [root, on]);
}
