// What's set for one keyboard or macro pad, apart from the widgets so it can be
// tested: the setting `input.devices/<id>`, `{name, profile?, pad?}`. A pad's map is
// its layers, each with its buttons (by the kernel's number) everywhere and in
// apps, and what each does, in order.

import type { InputDevice, KeymapDescription } from "@idealos/sdk";

/** What a setting that holds a device's keys starts with, before its id. */
export const DEVICE_PREFIX = "input.devices/";
/** The layer a pad starts in, whose buttons the others go over. */
export const BASE_LAYER = "Base";
/** How a button that switches layers is written, before the layer's name. */
const SWITCH_LAYER = "switch-layer:";
/** Where a button does what it does whatever's on top. */
export const EVERYWHERE = "global";

type Buttons = Record<string, string[]>;
/** Its layers, each with its buttons by where they hold. */
export type Pad = Record<string, Record<string, Buttons>>;

export interface Device {
  name: string;
  /** Its own keymap, in place of the one in use for the rest. */
  profile?: string;
  /** There is one if it's a macro pad. */
  pad?: Pad;
}

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null && !Array.isArray(v);

/** A device's setting, whatever is in it. */
export function deviceFrom(value: unknown, name: string): Device {
  if (!isObject(value)) return { name };
  const device: Device = { name: typeof value.name === "string" && value.name !== "" ? value.name : name };
  if (typeof value.profile === "string") device.profile = value.profile;
  if (isObject(value.pad)) {
    device.pad = {};
    for (const [layer, contexts] of Object.entries(value.pad)) {
      const kept: Record<string, Buttons> = (device.pad[layer] = {});
      for (const [context, buttons] of Object.entries(isObject(contexts) ? contexts : {})) {
        const all = Object.entries(isObject(buttons) ? buttons : {}).map(([code, does]): [string, string[]] => [
          code,
          (Array.isArray(does) ? does : [does]).filter((s): s is string => typeof s === "string"),
        ]);
        kept[context] = Object.fromEntries(all);
      }
    }
  }
  return device;
}

/** `pad` with button `code` doing `steps` in `layer`, where `context` says. With no
 * steps it's as if the button weren't there, so it does what's under it. */
export function withButton(pad: Pad, layer: string, context: string, code: string, steps: string[]): Pad {
  const buttons = { ...pad[layer]?.[context] };
  if (steps.length > 0) buttons[code] = steps;
  else delete buttons[code];
  return { ...pad, [layer]: { ...pad[layer], [context]: buttons } };
}

/** `pad` without `layer`, and without the steps that switch to it. */
export function withoutLayer(pad: Pad, layer: string): Pad {
  const gone = SWITCH_LAYER + layer;
  const out: Pad = {};
  for (const [l, contexts] of Object.entries(pad)) {
    if (l === layer) continue;
    out[l] = {};
    for (const [context, buttons] of Object.entries(contexts)) {
      const left = Object.entries(buttons).map(([code, steps]): [string, string[]] => [code, steps.filter((s) => s !== gone)]);
      out[l][context] = Object.fromEntries(left.filter(([, steps]) => steps.length > 0));
    }
  }
  return out;
}

/** The pad's layers, the base one first. */
export function layersOf(pad: Pad | undefined): string[] {
  const others = Object.keys(pad ?? {}).filter((l) => l !== BASE_LAYER);
  return [BASE_LAYER, ...others.sort((a, b) => a.localeCompare(b))];
}

/** Every button there's anything for, and the one just pressed, in order. */
export function buttonsOf(pad: Pad | undefined, pressed?: number): string[] {
  const codes = new Set(Object.values(pad ?? {}).flatMap((contexts) => Object.values(contexts).flatMap((b) => Object.keys(b))));
  if (pressed !== undefined) codes.add(String(pressed));
  return [...codes].sort((a, b) => Number(a) - Number(b));
}

/** What a button does in `layer`, where `context` says: its own steps, or the ones
 * that show through from under it. */
export function stepsOf(pad: Pad | undefined, layer: string, context: string, code: string): { steps: string[]; own: boolean } {
  const own = pad?.[layer]?.[context]?.[code];
  if (own) return { steps: own, own: true };
  for (const [l, c] of [[layer, EVERYWHERE], [BASE_LAYER, context], [BASE_LAYER, EVERYWHERE]]) {
    const steps = pad?.[l]?.[c]?.[code];
    if (steps) return { steps, own: false };
  }
  return { steps: [], own: false };
}

/** Something a button may do. */
export interface Choice {
  id: string;
  label: string;
}

/** Everything a button may do: what keys may ask for, and the pad's layers. */
export function choices(all: KeymapDescription | null, pad: Pad | undefined, appName: (id: string) => string): Choice[] {
  const found = new Map<string, string>();
  for (const a of all?.actions ?? []) {
    // An app may have keys of its own for a standard action: that's the same one.
    if (!found.has(a.action)) found.set(a.action, a.app ? `${a.label} (${appName(a.app)})` : a.label);
  }
  const layers = layersOf(pad).map((l) => ({ id: SWITCH_LAYER + l, label: `Switch to the ${l} Layer` }));
  return [...(pad && layers.length > 1 ? layers : []), ...[...found].map(([id, label]) => ({ id, label }))];
}

/** The choices whose name has every word of `search`, the first `most` of them. */
export function matching(all: readonly Choice[], search: string, most: number): Choice[] {
  const words = search.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [];
  return all.filter((c) => words.every((w) => c.label.toLowerCase().includes(w))).slice(0, most);
}

/** `Copy, then Next Window`. */
export function stepsText(steps: readonly string[], all: readonly Choice[]): string {
  if (steps.length === 0) return "Nothing";
  return steps.map((s) => all.find((c) => c.id === s)?.label ?? s).join(", then ");
}

/** A keyboard or pad in the list: plugged in, or only set up before. */
export interface Listed {
  id: string;
  name: string;
  connected: boolean;
}

/** The devices plugged in, then the others there are settings for. */
export function listed(connected: readonly InputDevice[], saved: readonly { id: string; value: unknown }[]): Listed[] {
  const here = connected.map((d) => ({ id: d.id, name: deviceFrom(saved.find((s) => s.id === d.id)?.value, d.name).name, connected: true }));
  const away = saved
    .filter((s) => !connected.some((d) => d.id === s.id))
    .map((s) => ({ id: s.id, name: deviceFrom(s.value, s.id).name, connected: false }));
  const byName = (a: Listed, b: Listed) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id);
  return [...here.sort(byName), ...away.sort(byName)];
}
