// Synthesized sounds, through the `synth` service (it needs the `service:synth`
// grant): sound effects and alarms that synthd makes and audiod mixes over
// whatever plays, at the volume.
//
//   await sound.play("success");                 // by name
//   await sound.play({ sound: { nodes: [...], length: 0.2 } });
//
// A name is looked up in the app's own sounds first (`define`), then in the
// saved `Sound` documents, then among synthd's starter sounds
// (SYNTH_STARTER_SOUNDS: notification, alarm, success, error, click). An app
// ships its own sounds as JSON imported into its bundle:
//
//   import sounds from "./sounds.json" with { type: "json" };
//   sound.define(sounds);

import { request } from "./bus.ts";
import type { SynthMelody, SynthPlayParams, SynthPlayResult, SynthSound } from "./protocol.ts";

/** Something to play: a sound (an oscillator, filters and gains), or a melody
 * (a voice and its notes). */
export type Playable = { sound: SynthSound } | { melody: SynthMelody };

const own = new Map<string, Playable>();

/** Name the app's own sounds, for `play` to find before any saved or starter
 * sound of the same name. A later `define` of a name replaces it. */
export function define(sounds: Record<string, Playable>): void {
  for (const [name, p] of Object.entries(sounds)) {
    if (!("sound" in p) && !("melody" in p)) throw new Error(`sound "${name}" has neither a sound nor a melody`);
    own.set(name, p);
  }
}

/** Forget the app's own sounds (for tests). */
export function undefineAll(): void {
  own.clear();
}

export interface PlayOptions {
  /** Play it as an alarm: music quiets under it, and with the "Play alarms
   * when the volume is zero" setting on, it's heard at volume 0. A saved sound
   * (such as the `alarm` starter) can be an alarm itself. */
  alarm?: boolean;
}

/** What `play(what)` sends synthd: the app's own sound by that name, a
 * name for synthd to look up, or the sound or melody itself. */
export function playParams(what: string | Playable, options: PlayOptions = {}): SynthPlayParams {
  const p: SynthPlayParams = typeof what !== "string" ? { ...what } : { ...(own.get(what) ?? { name: what }) };
  if (options.alarm) p.alarm = true;
  return p;
}

/** Play `what` now, over anything playing. Resolves as it starts, with the id
 * `stop` takes and how long it plays (its release included), in seconds. */
export function play(what: string | Playable, options?: PlayOptions): Promise<SynthPlayResult> {
  return request<SynthPlayResult>("synth", "play", playParams(what, options));
}

/** Stop sound `id` early: it fades over its release. */
export async function stop(id: string): Promise<void> {
  await request("synth", "stop", { id });
}
