// Synth Lab: design voices and short sounds, and save them to the sound
// library that apps play from by name (synthd's `Sound` documents).
//
// A design is a voice (a waveform, a filter, and an envelope on its gain)
// and a melody of note names played in it. Moving a slider plays a note in
// the voice as it is, so changes are heard as they're made; the keyboard
// plays any note; Play plays the melody. Randomize makes a blip as sfxr does
// (a coin, a jump, a laser, a hit) to start from. Save keeps the design as a
// Sound document under its name, which `sound.play(name)` then finds, and
// Copy JSON puts what an app ships for `sound.define` on the clipboard.

import style from "./style.css";
import {
  button,
  buttonGroup,
  checkbox,
  db,
  each,
  hstack,
  label,
  openWindow,
  scroll,
  select,
  setClipboard,
  signal,
  slider,
  sound,
  textField,
  toolbar,
  vstack,
  type Doc,
  type RequestError,
} from "@idealos/sdk";
import {
  BLIPS,
  DEFAULT_DESIGN,
  designOf,
  exportJson,
  FILTERS,
  keys,
  melodyOf,
  noteSound,
  PARAMS,
  paramText,
  RANGES,
  randomize,
  savedData,
  setParam,
  STEP,
  uniqueName,
  WAVES,
  type Blip,
  type Design,
  type Filter,
  type Param,
} from "./lab.ts";

const sounds = db.live({ type: "Sound", orderBy: [["name", "asc"]] });

const [design, setDesign] = signal<Design>(DEFAULT_DESIGN);
const [name, setName] = signal("Untitled");
const [selected, setSelected] = signal<string | undefined>(undefined);
const [status, setStatus] = signal("");
const [octave, setOctave] = signal(4);
// What the text fields show: changed only when a design is loaded or made,
// so typing isn't replaced as it goes.
const [shownName, setShownName] = signal("Untitled");
const [shownMelody, setShownMelody] = signal(DEFAULT_DESIGN.melody);

const voice = () => design().voice;
const names = () => sounds().map((d) => String(d.data.name ?? ""));
const failed = (e: RequestError) => setStatus(e.code === "no_output" ? "No sound output yet: is audiod running?" : e.message);

/** Show `d` as the design, called `n`. */
function load(d: Design, n: string, id: string | undefined) {
  setDesign(d);
  setName(n);
  setShownName(n);
  setShownMelody(d.melody);
  setSelected(id);
  setStatus("");
}

function open(doc: Doc) {
  load(designOf(doc.data), String(doc.data.name ?? ""), doc.id);
}

let lastPlayed: string | undefined;
function play(what: Parameters<typeof sound.play>[0]) {
  sound.play(what, { alarm: design().alarm }).then((r) => {
    lastPlayed = r.id;
  }, failed);
}

function playMelody() {
  const m = melodyOf(design());
  if ("error" in m) return setStatus(m.error);
  setStatus("");
  play(m);
}

function stop() {
  if (lastPlayed) void sound.stop(lastPlayed).catch(() => {});
}

// Live preview: a note in the voice as it's changed, at most every PREVIEW ms,
// and once more after the last change.
const PREVIEW = 200;
let previewAt = 0;
let previewTimer: ReturnType<typeof setTimeout> | undefined;
function preview() {
  const now = Date.now();
  if (previewTimer !== undefined) clearTimeout(previewTimer);
  if (now - previewAt >= PREVIEW) {
    previewAt = now;
    play({ sound: noteSound(voice(), (octave() + 2) * 12, 0.25) });
  } else {
    previewTimer = setTimeout(preview, PREVIEW - (now - previewAt));
  }
}

function editVoice(change: (d: Design) => Design) {
  setDesign(change);
  preview();
}

function make(kind: Blip) {
  load(randomize(kind), uniqueName(names(), kind[0].toUpperCase() + kind.slice(1)), undefined);
  playMelody();
}

async function save() {
  const n = name().trim();
  if (!n) return setStatus("Give the sound a name to save it.");
  const data = savedData(n, design());
  if ("error" in data) return setStatus(data.error);
  const same = sounds().find((d) => d.data.name === n && d.id !== selected());
  try {
    const id = selected();
    const doc = id ? await db.update(id, data) : await db.put("Sound", data);
    setSelected(doc.id);
    setStatus(same ? `Saved. Another sound is called “${n}” too: apps get the one saved last.` : `Saved as “${n}”: apps play it with sound.play("${n}").`);
  } catch (e) {
    setStatus(`Couldn't save: ${(e as Error).message}`);
  }
}

async function remove() {
  const id = selected();
  if (!id) return;
  try {
    await db.remove(id);
    load(design(), name(), undefined);
    setStatus("Deleted. Save puts it back as a new sound.");
  } catch (e) {
    setStatus(`Couldn't delete: ${(e as Error).message}`);
  }
}

function copyJson() {
  const json = exportJson(design());
  if (typeof json !== "string") return setStatus(json.error);
  setClipboard(json).then(() => setStatus(`Copied the JSON: ship it in an app and name it with sound.define({ "${name().trim()}": ... }).`), failed);
}

const heading = (text: string) => label({ class: "heading", text });

const paramRow = (p: Param) =>
  hstack(
    { gap: 8, align: "center", hidden: () => (p === "cutoff" || p === "q") && voice().filter === "none" },
    label({ text: RANGES[p].label, w: 70 }),
    slider({
      grow: 1,
      min: RANGES[p].min,
      max: RANGES[p].max,
      step: RANGES[p].step,
      value: () => voice()[p],
      onChange: (v) => editVoice((d) => ({ ...d, voice: setParam(d.voice, p, v) })),
    }),
    label({ class: "value", w: 80, text: () => paramText(p, voice()[p]) }),
  );

const keyboard = () =>
  hstack(
    { gap: 8, align: "center" },
    select({ options: ["2", "3", "4", "5", "6"].map((o) => `Octave ${o}`), value: () => `Octave ${octave()}`, onChange: (o) => setOctave(Number(o.split(" ")[1])) }),
    // An octave's keys are the same at every octave: only the notes they play change.
    hstack(
      { gap: 2 },
      ...keys(4).map((k, i) =>
        button({
          label: k.label.replace(/-?\d+$/, ""),
          class: k.black ? "black-key" : "key",
          w: 36,
          onClick: () => play({ sound: noteSound(voice(), keys(octave())[i].midi, 0.4) }),
        }),
      ),
    ),
  );

const library = () =>
  vstack(
    { w: 190, gap: 8, padding: 12, class: "library" },
    heading("SOUNDS"),
    scroll(
      { grow: 1 },
      each(
        () => sounds(),
        (d) => d.id,
        (d) =>
          button({
            label: () => String(d().data.name ?? "(no name)"),
            icon: () => (d().data.alarm === true ? "alarm-clock" : "music"),
            class: () => (d().id === selected() ? "sound-on" : "sound"),
            onClick: () => open(d()),
          }),
        { gap: 2 },
      ),
    ),
    label({ class: "note", hidden: () => sounds().length > 0, text: "Saved sounds show here. Apps can play the five starters too: notification, alarm, success, error, click." }),
    hstack(
      { gap: 6 },
      button({ label: "New", icon: "plus", onClick: () => load(DEFAULT_DESIGN, uniqueName(names(), "Untitled"), undefined) }),
      button({ label: "Delete", icon: "trash-2", hidden: () => selected() === undefined, onClick: () => void remove() }),
    ),
  );

const editor = () =>
  scroll(
    { grow: 1 },
    vstack(
      { gap: 10, padding: 12 },
      hstack(
        { gap: 8, align: "center" },
        textField({ grow: 1, value: shownName, onChange: setName, placeholder: "Name", onSubmit: () => void save() }),
        button({ label: "Save", icon: "save", class: "primary", onClick: () => void save() }),
        button({ label: "Copy JSON", icon: "copy", onClick: copyJson }),
      ),
      label({ class: "status", hidden: () => status() === "", text: status }),
      heading("VOICE"),
      hstack(
        { gap: 8, align: "center" },
        label({ text: "Wave", w: 70 }),
        select({ options: WAVES, value: () => voice().wave, onChange: (w) => editVoice((d) => ({ ...d, voice: { ...d.voice, wave: w as Design["voice"]["wave"] } })) }),
        label({ text: "Filter" }),
        select({ options: FILTERS, value: () => voice().filter, onChange: (f) => editVoice((d) => ({ ...d, voice: { ...d.voice, filter: f as Filter } })) }),
      ),
      ...PARAMS.map(paramRow),
      heading("KEYBOARD"),
      keyboard(),
      heading("MELODY"),
      textField({
        value: shownMelody,
        onChange: (m) => setDesign((d) => ({ ...d, melody: m })),
        onSubmit: playMelody,
        placeholder: "C5 E5 G5 C6__",
      }),
      label({ class: "note", text: "Note names (C4 is middle C, F#5, Bb3) a step apart: . rests a step, _ holds the note one more (C6__ lasts three)." }),
      hstack(
        { gap: 8, align: "center" },
        label({ text: "Step", w: 70 }),
        slider({ grow: 1, min: STEP.min, max: STEP.max, step: STEP.step, value: () => design().step, onChange: (s) => setDesign((d) => ({ ...d, step: s })) }),
        label({ class: "value", w: 80, text: () => `${design().step.toFixed(3)} s` }),
      ),
      checkbox({
        label: "Plays as an alarm: music quiets under it, and it can be heard at volume 0",
        checked: () => design().alarm,
        onChange: (on) => setDesign((d) => ({ ...d, alarm: on })),
      }),
    ),
  );

await openWindow({ title: "Synth Lab", width: 860, height: 660, style }, () =>
  vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { gap: 8, padding: [8, 12], align: "center" },
      label({ text: "Randomize" }),
      buttonGroup({}, ...BLIPS.map((b) => ({ label: b[0].toUpperCase() + b.slice(1), icon: "dices", onClick: () => make(b) }))),
      hstack({ grow: 1 }),
      button({ label: "Stop", icon: "square", onClick: stop }),
      button({ label: "Play", icon: "play", class: "primary", onClick: playMelody }),
    ),
    hstack({ grow: 1, gap: 0, align: "stretch" }, library(), editor()),
  ),
);
