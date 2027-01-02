// The Mac's keys for what isn't a button's or a field's, and its menus, which press them.

import { useEffect, useRef } from "react";

export interface Keys {
  key: string;
  ctrl?: boolean;
  shift?: boolean;
}

/** What a menu asks for (src-tauri/src/menu.rs), as the keys with Command that do it. */
const MENU: Readonly<Record<string, Keys & { code: number }>> = {
  new: { key: "n", code: 78 },
  bigger: { key: "=", code: 187 },
  smaller: { key: "-", code: 189 },
  "usual-size": { key: "0", code: 48 },
  sidebar: { key: "s", code: 83, ctrl: true },
  "check-task": { key: "u", code: 85, shift: true },
};

/** Press a menu command's keys where the keyboard's focus is. The menu only sees keys
 * that nothing in the window took, so they're never pressed twice. */
export function pressMenu(id: string): void {
  const keys = Object.hasOwn(MENU, id) ? MENU[id] : undefined;
  (document.activeElement ?? document.body).dispatchEvent(
    new KeyboardEvent("keydown", {
      key: keys?.key,
      keyCode: keys?.code,
      metaKey: true,
      ctrlKey: keys?.ctrl ?? false,
      shiftKey: keys?.shift ?? false,
      bubbles: true,
      cancelable: true,
    }),
  );
}

/** Has Command and `keys` `run` something, while `on`. */
export function useCommand(on: boolean, { key, ctrl = false, shift = false }: Keys, run: () => void): void {
  const latest = useRef(run);
  useEffect(() => {
    latest.current = run;
  });
  useEffect(() => {
    if (!on) return;
    const press = (e: KeyboardEvent) => {
      if (!e.metaKey || e.ctrlKey !== ctrl || e.shiftKey !== shift || e.altKey || e.key.toLowerCase() !== key) return;
      e.preventDefault();
      if (!e.repeat) latest.current();
    };
    window.addEventListener("keydown", press);
    return () => window.removeEventListener("keydown", press);
  }, [on, key, ctrl, shift]);
}
