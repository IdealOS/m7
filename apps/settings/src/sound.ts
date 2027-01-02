// The Sound section's choices, apart from the widgets so they can be tested:
// which output to play to, which microphone to listen with, and how to level
// loudness. Each is a Setting document audiod follows (`audio.output`,
// `audio.input`, `audio.leveling`).

import type { InputsResult, Leveling, OutputDevice, OutputKind } from "moxonkit";

/** The choice that leaves the output to the system. */
export const AUTOMATIC = "Automatic";

/** An output or microphone to offer: what the list says, and the setting's value for it. */
export interface SoundChoice {
  label: string;
  id: string | null;
  /** The icon to show beside it (Lucide's name). */
  icon: string;
}

/** The icon for an output that plays through a `kind` of thing. */
export function outputIcon(kind: OutputKind | undefined): string {
  switch (kind) {
    case "hdmi":
      return "monitor-speaker";
    case "headphones":
    case "bluetooth":
      return "headphones";
    case "usb":
      return "usb";
    default:
      return "speaker";
  }
}

/** The icon for Automatic. */
export const AUTOMATIC_ICON = "sparkles";

/**
 * The outputs to choose from: Automatic, then each there is now. Two with one
 * name are told apart by their ids. A chosen output that isn't there now (a USB
 * DAC unplugged, say) stays on the list, so choosing again isn't the only way
 * to see what's set.
 */
export function outputChoices(outputs: OutputDevice[], chosen: string | null): SoundChoice[] {
  return choicesOf(outputs, chosen, outputIcon);
}

/** A microphone, as `inputs` lists them. */
export type Microphone = InputsResult["inputs"][number];

/** The icon for a microphone that is a `kind` of thing. */
export function inputIcon(kind: OutputKind | undefined): string {
  return kind === "headphones" || kind === "bluetooth" ? "headphones" : kind === "usb" ? "usb" : "mic";
}

/** The microphones to choose from, as [`outputChoices`] has the outputs. */
export function inputChoices(inputs: Microphone[], chosen: string | null): SoundChoice[] {
  return choicesOf(inputs, chosen, inputIcon);
}

/** What the Sound section says under the microphones: which one is listened with. */
export function inputNote(inputs: Microphone[], current: string | null): string {
  const used = inputs.find((i) => i.id === current);
  if (used) return `Listens with ${used.name}.`;
  return inputs.length > 0 ? "The microphone chosen isn't connected, so nothing can listen." : "No microphone is connected.";
}

function choicesOf<D extends { id: string; name: string; kind?: OutputKind }>(
  outputs: D[],
  chosen: string | null,
  iconOf: (kind: OutputKind | undefined) => string,
): SoundChoice[] {
  const named = (o: D) => (outputs.filter((x) => x.name === o.name).length > 1 ? `${o.name} (${o.id})` : o.name);
  const choices: SoundChoice[] = [
    { label: AUTOMATIC, id: null, icon: AUTOMATIC_ICON },
    ...outputs.map((o) => ({ label: named(o), id: o.id, icon: iconOf(o.kind) })),
  ];
  if (chosen !== null && !outputs.some((o) => o.id === chosen)) {
    choices.push({ label: `${chosen} (not connected)`, id: chosen, icon: iconOf(undefined) });
  }
  return choices;
}

/** The value of the `audio.output` or `audio.input` setting: an id, or null for Automatic. */
export function chosenDevice(value: unknown): string | null {
  return typeof value === "string" && value !== "" ? value : null;
}

export const LEVELINGS: [Leveling, string][] = [
  ["off", "Off"],
  ["track", "Each song alike"],
  ["album", "Each album alike"],
];

/** The `audio.leveling` setting's value, as audiod reads it (each song alike when unset). */
export function levelingOf(value: unknown): Leveling {
  return LEVELINGS.find(([l]) => l === value)?.[0] ?? "track";
}

export function levelingLabel(l: Leveling): string {
  return LEVELINGS.find(([x]) => x === l)?.[1] ?? "";
}

export function levelingFrom(label: string): Leveling | undefined {
  return LEVELINGS.find(([, name]) => name === label)?.[0];
}
