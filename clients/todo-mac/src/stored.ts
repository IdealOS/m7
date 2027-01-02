// How the user likes the window: which side panels are collapsed, how wide one is, and
// how big the text is. It's this Mac's own, kept by the web view, and not synced.

import { useEffect, useState } from "react";

function stored(key: string): unknown {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return null;
  }
}

function store(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // It's as it was the next time the app starts.
  }
}

/** Whether the side panel called `name` is collapsed, and how to collapse it or not. */
export function useCollapsed(name: string): [boolean, (on: boolean) => void] {
  const key = `collapsed-${name}`;
  const [collapsed, setCollapsed] = useState(() => stored(key) === true);
  return [
    collapsed,
    (on) => {
      setCollapsed(on);
      store(key, on);
    },
  ];
}

/** How wide the panel called `name` was made, in pixels, or null for its usual width. */
export function usePanelWidth(name: string): [number | null, (width: number | null) => void] {
  const key = `width-${name}`;
  const [width, setWidth] = useState(() => {
    const was = stored(key);
    return typeof was === "number" && Number.isFinite(was) ? was : null;
  });
  return [
    width,
    (w) => {
      setWidth(w);
      store(key, w);
    },
  ];
}

/** The sizes text can be, in pixels. The rest of the window's text keeps in proportion. */
const SIZES = [11, 12, 13, 14, 15, 16, 18, 20];
/** The size styles.css is written for. */
const USUAL = 13;

/** The size after `size` for a key pressed with Command, if it's one that changes it. */
function sizeFor(key: string, size: number): number | undefined {
  // Plus is on the same key as equals, which is what comes without Shift.
  if (key === "+" || key === "=") return SIZES.find((s) => s > size) ?? size;
  if (key === "-" || key === "_") return SIZES.findLast((s) => s < size) ?? size;
  if (key === "0") return USUAL;
}

/** Has Command-Plus, Command-Minus and Command-0 change the size of the window's text. */
export function useTextSize(on: boolean): void {
  const [size, setSize] = useState(() => {
    const was = stored("text-size");
    return SIZES.find((s) => s === was) ?? USUAL;
  });
  useEffect(() => {
    if (!on) return;
    const root = document.documentElement;
    root.style.setProperty("--text-scale", String(size / USUAL));
    return () => void root.style.removeProperty("--text-scale");
  }, [on, size]);
  useEffect(() => {
    if (!on) return;
    const press = (e: KeyboardEvent) => {
      if (!e.metaKey || e.ctrlKey || e.altKey) return;
      const next = sizeFor(e.key, size);
      if (next === undefined) return;
      e.preventDefault();
      setSize(next);
      store("text-size", next);
    };
    window.addEventListener("keydown", press);
    return () => window.removeEventListener("keydown", press);
  }, [on, size]);
}
