// Changing a keymap profile, apart from the widgets so it can be tested. A
// profile is the setting `input.keymaps/<name>`: which keys Mod and Sys are, and
// what it changes in the keys the system and apps come with, by where they hold.
// The compositor says what a profile comes to (`describe_keymap`).

import type { KeymapAction, KeymapDescription, KeymapKeys } from "@idealos/sdk";

/** The setting that names the profile in use. */
export const CHOSEN_KEY = "input.keymap";
/** What a setting that holds a profile starts with, before its name. */
export const PROFILE_PREFIX = "input.keymaps/";
/** The profile in use until one is chosen. */
export const DEFAULT_PROFILE = "Default";

/** A chord's action, or `false` where the profile unbinds it. */
export type Bindings = Record<string, string | false>;

export interface Profile {
  mod_key: string;
  sys_key: string;
  /** By where they hold: `global`, `text`, `app:<id>`... */
  keys: Record<string, Bindings>;
  /** Which modifiers ask what of a drag or a click, as it's stored (see `pointerKey`). */
  pointer?: Record<string, unknown>;
}

/** The modifier keys, as settings name them, and as they're shown. */
const MODIFIERS: readonly (readonly [string, string])[] = [
  ["command", "Command (⌘, Super)"],
  ["ctrl", "Control"],
  ["alt", "Option (Alt)"],
];

export function modifierLabel(name: string): string {
  return MODIFIERS.find(([n]) => n === name)?.[1] ?? name;
}

export function modifierNamed(text: string): string | undefined {
  return MODIFIERS.find(([, l]) => l === text)?.[0];
}

/** The labels of the modifiers but for `taken`. */
export function modifierChoices(taken?: string): string[] {
  return MODIFIERS.filter(([n]) => n !== taken).map(([, l]) => l);
}

/** `profile` with Mod as `key`; Sys moves out of its way. */
export function withMod(profile: Profile, key: string): Profile {
  const sys_key = profile.sys_key === key ? profile.mod_key : profile.sys_key;
  return { ...profile, mod_key: key, sys_key };
}

/** What a modifier held as the pointer clicks or drags can ask for. */
export type PointerName = "constrain" | "add-to-selection" | "duplicate";

/** The modifier that asks for it, as profiles name them, or `false` for none. */
export type PointerKey = "Mod" | "Sys" | "Alt" | "Shift" | false;

const POINTER_KEYS: readonly PointerKey[] = ["Mod", "Sys", "Alt", "Shift", false];

/** The modifiers until a profile says otherwise, as the compositor has them. */
const USUAL_POINTER: Record<PointerName, PointerKey> = { constrain: "Shift", "add-to-selection": "Shift", duplicate: "Alt" };

/** The modifier that asks for `name` in a profile with `pointer`: the usual one if
 * it doesn't say, or says what can't be read. The compositor takes any case. */
export function pointerKey(pointer: Record<string, unknown> | undefined, name: PointerName): PointerKey {
  const value = pointer?.[name];
  if (value === false) return false;
  const key = typeof value === "string" ? POINTER_KEYS.find((k) => k !== false && k.toLowerCase() === value.toLowerCase()) : undefined;
  return key ?? USUAL_POINTER[name];
}

/** `profile` with `key` asking for `name`. The usual one is said by leaving it out. */
export function withPointer(profile: Profile, name: PointerName, key: PointerKey): Profile {
  const { pointer: before, ...rest } = profile;
  const pointer = { ...before };
  if (key === USUAL_POINTER[name]) delete pointer[name];
  else pointer[name] = key;
  return Object.keys(pointer).length === 0 ? rest : { ...rest, pointer };
}

/** Which keys Mod and Sys are. */
type ModKeys = Pick<Profile, "mod_key" | "sys_key">;

/** A pointer modifier as it's shown: `Main (Command)`. Alt is the key that's neither
 * Mod nor Sys. */
export function pointerLabel(key: PointerKey, { mod_key, sys_key }: ModKeys): string {
  // Without what else the key is called, which is in brackets too.
  const short = (name: string) => modifierLabel(name).replace(/ \(.*\)$/, "");
  switch (key) {
    case "Mod":
      return `Main (${short(mod_key)})`;
    case "Sys":
      return `System (${short(sys_key)})`;
    case "Alt":
      return MODIFIERS.find(([n]) => n !== mod_key && n !== sys_key)?.[1] ?? "Alt";
    case "Shift":
      return "Shift";
    case false:
      return "None";
  }
}

export function pointerChoices(keys: ModKeys): string[] {
  return POINTER_KEYS.map((k) => pointerLabel(k, keys));
}

export function pointerNamed(text: string, keys: ModKeys): PointerKey | undefined {
  return POINTER_KEYS.find((k) => pointerLabel(k, keys) === text);
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

/** The profile a setting's value holds, with Mod and Sys as `described` has them. */
export function profileFrom(value: unknown, described: { mod_key: string; sys_key: string }): Profile {
  const keys: Record<string, Bindings> = {};
  const stored = isObject(value) && isObject(value.keys) ? value.keys : {};
  for (const [context, bindings] of Object.entries(stored)) {
    if (!isObject(bindings)) continue;
    const kept = Object.entries(bindings).filter((b): b is [string, string | false] => typeof b[1] === "string" || b[1] === false);
    keys[context] = Object.fromEntries(kept);
  }
  const pointer = isObject(value) && isObject(value.pointer) ? { pointer: value.pointer } : {};
  return { mod_key: described.mod_key, sys_key: described.sys_key, keys, ...pointer };
}

/** The merge patch that makes `from` into `to`: db removes what's `null` in it. */
export function mergePatch(from: Record<string, unknown>, to: Record<string, unknown>): Record<string, unknown> {
  const patch: Record<string, unknown> = {};
  for (const key of Object.keys(from)) if (!(key in to)) patch[key] = null;
  for (const [key, value] of Object.entries(to)) {
    const before = from[key];
    if (isObject(value) && isObject(before)) {
      const inner = mergePatch(before, value);
      if (Object.keys(inner).length > 0) patch[key] = inner;
    } else if (before !== value) patch[key] = value;
  }
  return patch;
}

/** Where keys for `action` hold: in its app, or everywhere. */
const contextOf = (action: KeymapAction) => (action.app ? `app:${action.app}` : "global");

/** The action `chord` asks for in `context` when the profile says nothing of it. */
function usual(all: KeymapDescription, context: string, chord: string): string | undefined {
  return all.actions.find((a) => a.defaults.some((k) => k.context === context && k.chord === chord))?.action;
}

/** `profile` with `chord` in `context` asking for `action`, or with it unbound. */
function bind(profile: Profile, all: KeymapDescription, context: string, chord: string, action: string | false): Profile {
  const here = { ...profile.keys[context] };
  delete here[chord];
  const before = usual(all, context, chord);
  // An app's own keys give way to what the profile binds everywhere, so then
  // even the usual ones have to be said.
  const hidden = context.startsWith("app:") && typeof profile.keys.global?.[chord] === "string";
  if (action === false ? before !== undefined : action !== before || hidden) here[chord] = action;
  const keys = { ...profile.keys, [context]: here };
  if (Object.keys(here).length === 0) delete keys[context];
  return { ...profile, keys };
}

/** Another action's keys that `chord` for `action` takes. */
export interface Clash {
  action: KeymapAction;
  keys: KeymapKeys;
}

/**
 * What else `chord` asks for where it would ask for `action`. For keys that hold
 * everywhere that's any app's too. For one app's, what every app has them for
 * (Undo, or anything of the system's) but not the standard app actions, which an
 * app's own keys go over as they come.
 */
export function clashes(all: KeymapDescription, action: KeymapAction, chord: string): Clash[] {
  const context = contextOf(action);
  const found: Clash[] = [];
  for (const other of all.actions) {
    if (other.action === action.action && other.app === action.app) continue;
    for (const keys of other.keys) {
      if (keys.chord !== chord) continue;
      const here = context === "global" ? keys.context === "global" || keys.context.startsWith("app:") : keys.context === context || (keys.context === "global" && other.kind !== "app");
      if (here) found.push({ action: other, keys });
    }
  }
  return found;
}

/** `profile` with `chord` asking for `action`, taken from whatever has it. */
export function addKeys(profile: Profile, all: KeymapDescription, action: KeymapAction, chord: string): Profile {
  const context = contextOf(action);
  let next = profile;
  for (const c of clashes(all, action, chord)) {
    if (c.keys.context === context) continue;
    if (context === "global") {
      // The app's usual keys give way by themselves; ones the profile gave it don't.
      const own = { ...next.keys[c.keys.context] };
      delete own[chord];
      next = { ...next, keys: { ...next.keys, [c.keys.context]: own } };
      if (Object.keys(own).length === 0) delete next.keys[c.keys.context];
    } else if (c.action.kind !== "edit") {
      // The system's keys never reach an app, so they have to let go of them.
      next = bind(next, all, "global", chord, false);
    }
  }
  return bind(next, all, context, chord, action.action);
}

/** `profile` with `keys` no longer asking for what they do. */
export function removeKeys(profile: Profile, all: KeymapDescription, keys: KeymapKeys): Profile {
  return bind(profile, all, keys.context, keys.chord, false);
}

/** `profile` with `action`'s keys as they'd be without it. */
export function putBack(profile: Profile, all: KeymapDescription, action: KeymapAction): Profile {
  let next = profile;
  const usually = (k: KeymapKeys) => action.defaults.some((d) => d.context === k.context && d.chord === k.chord);
  for (const keys of action.keys) if (!usually(keys)) next = bind(next, all, keys.context, keys.chord, false);
  for (const keys of action.defaults) {
    next = keys.context === contextOf(action) ? addKeys(next, all, action, keys.chord) : bind(next, all, keys.context, keys.chord, action.action);
  }
  return next;
}

/** Whether the profile changes `action`'s keys. */
export function changed(action: KeymapAction): boolean {
  const keys = (list: KeymapKeys[]) => list.map((k) => `${k.context} ${k.chord}`).sort().join("\n");
  return keys(action.keys) !== keys(action.defaults);
}

/** Where an action's keys come from, for beside them. */
export function originText(action: KeymapAction): string {
  if (changed(action)) return action.keys.length === 0 ? "Removed by you" : "Changed by you";
  if (action.keys.length === 0) return "";
  return action.keys.some((k) => k.from === "app") ? "From the app" : "Default";
}

/** Where some keys hold, to follow them, if that isn't simply wherever their action is. */
export function placeText(keys: KeymapKeys): string {
  const places: Record<string, string> = { text: " in text", terminal: " in terminals", surface: " in pages" };
  return places[keys.context] ?? "";
}

/** `⌘K is Next Window. Use it for Undo instead?` */
export function clashText(action: KeymapAction, found: Clash[], appName: (id: string) => string): string {
  const what = found.map(({ action: a }) => `${a.label}${a.app && a.app !== action.app ? ` in ${appName(a.app)}` : ""}`);
  const last = what.pop();
  const all = what.length > 0 ? `${what.join(", ")} and ${last}` : last;
  return `${found[0].keys.label} is ${all}. Use it for ${action.label} instead?`;
}

/** A line of the list of actions. */
export type Row = { kind: "heading"; text: string } | { kind: "action"; action: KeymapAction };

const GROUPS: readonly (readonly [KeymapAction["kind"], string])[] = [
  ["window", "Windows"],
  ["navigation", "Moving Around"],
  ["edit", "Editing"],
  ["app", "In Apps"],
  ["system", "System"],
];

/** The actions whose name, keys or app has every word of `search`, under headings:
 * the standard ones by kind, then each app's. */
export function rows(all: KeymapDescription | null, search: string, appName: (id: string) => string): Row[] {
  if (!all) return [];
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  const wanted = (a: KeymapAction, heading: string) => {
    const text = [a.label, heading, ...a.keys.map((k) => `${k.label} ${k.chord}`)].join(" ").toLowerCase();
    return words.every((w) => text.includes(w));
  };
  const apps = [...new Set(all.actions.flatMap((a) => (a.app ? [a.app] : [])))].map((id) => [id, appName(id)] as const);
  apps.sort((a, b) => a[1].localeCompare(b[1]));
  const sections: [string, KeymapAction[]][] = [
    ...GROUPS.map(([kind, text]): [string, KeymapAction[]] => [text, all.actions.filter((a) => !a.app && a.kind === kind)]),
    ...apps.map(([id, name]): [string, KeymapAction[]] => [name, all.actions.filter((a) => a.app === id)]),
  ];
  return sections.flatMap(([text, actions]): Row[] => {
    const shown = actions.filter((a) => wanted(a, text));
    return shown.length === 0 ? [] : [{ kind: "heading", text }, ...shown.map((action): Row => ({ kind: "action", action }))];
  });
}

/** An action's own name in lists: two apps may have an action by the same one. */
export const keyOf = (a: KeymapAction) => `${a.app ?? ""}/${a.action}`;

/** `name`, or with a number after it if there's one by that name. */
export function freeName(name: string, taken: readonly string[]): string {
  if (!taken.includes(name)) return name;
  for (let n = 2; ; n++) if (!taken.includes(`${name} ${n}`)) return `${name} ${n}`;
}

/** What's wrong with `name` for a profile, or null. */
export function nameProblem(name: string, taken: readonly string[]): string | null {
  if (name === "") return "Type a name.";
  if ([...name].length > 40) return "That name is too long.";
  return taken.includes(name) ? "There's a keymap by that name already." : null;
}
