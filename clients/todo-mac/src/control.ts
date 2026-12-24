// Sharing the mouse and keyboard with a device: how it stands, in words.

import { useEffect, useState } from "react";
import type { Backend, ControlChange, ControlStatus, Edge } from "./backend.ts";
import { errorText } from "./hooks.ts";

export interface ControlState {
  /** Null until it's known, and where there's nothing to share. */
  status: ControlStatus | null;
  error: string | null;
  set(change: ControlChange): Promise<void>;
  /** Show where macOS lets this app have the mouse and keyboard. */
  ask(): Promise<void>;
}

export function useControl(backend: Backend): ControlState {
  const [status, setStatus] = useState<ControlStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    let told = false;
    const stop = backend.onControlStatus((s) => {
      told = true;
      if (live) setStatus(s);
    });
    backend.control().then(
      // What it was asked first may arrive after something newer.
      (s) => live && !told && setStatus(s),
      () => {},
    );
    return () => {
      live = false;
      stop();
    };
  }, [backend]);
  const act = async (f: () => Promise<void>) => {
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(errorText(e));
    }
  };
  return {
    status,
    error,
    set: (change) => act(() => backend.setControl(change)),
    ask: () => act(() => backend.askForControl()),
  };
}

export const EDGES: { edge: Edge; name: string }[] = [
  { edge: "left", name: "Left" },
  { edge: "right", name: "Right" },
  { edge: "top", name: "Top" },
  { edge: "bottom", name: "Bottom" },
];

/** How it stands, and what to do about it if anything. */
export function controlLine({ stage, device, edge }: ControlStatus): { title: string; text: string } {
  const name = device?.name ?? "the device";
  switch (stage) {
    case "off":
      return { title: "Off", text: "" };
    case "join":
      return {
        title: "This Mac hasn't joined your vault",
        text: "Devices only let in computers of the same vault, so join it first.",
      };
    case "permission":
      return {
        title: "macOS needs your permission",
        text: "In System Settings, under Privacy & Security, then Accessibility, switch on Ideal OS Companion. Sharing starts by itself once you have.",
      };
    case "looking":
      return {
        title: device ? `Looking for ${name}…` : "Looking for devices…",
        text: "On the device, turn on sharing in Settings, under Mouse. It must be on the same network as this Mac.",
      };
    case "choose":
      return { title: "Choose a device", text: "Pick the one to share with below." };
    case "connecting":
      return { title: `Connecting to ${name}…`, text: "" };
    case "waiting":
      return {
        title: `Allow this Mac on ${name}`,
        text: `On ${name}, open Settings, then Mouse, and allow this Mac. That's needed only once.`,
      };
    case "ready":
      return { title: "Ready", text: `Push the pointer past the ${edge} edge of the screen to go to ${name}.` };
    case "controlling":
      return {
        title: `Your mouse and keyboard are on ${name}`,
        text: "Push the pointer back past the edge it came in by to return.",
      };
    case "changed":
      return {
        title: `${name} isn't the device it was`,
        text: `Something calling itself ${name} has a different key. That's expected if you've set the device up again: then choose it again below. If you haven't, don't.`,
      };
    case "refused":
      return { title: `${name} didn't let this Mac in`, text: "It's not in the same vault as this Mac." };
  }
}
