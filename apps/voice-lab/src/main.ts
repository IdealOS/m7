// Voice Lab: try the voices speechd speaks with, and the recognizers it listens
// with.
//
// Speak: pick a voice, type something, and Speak: speechd makes the speech with
// the voice's model on the CPU and audiod plays it. The lab shows how long making
// it took, with and without loading the model, and the real-time factor (under 1
// is faster than it's spoken), and keeps the runs so far to compare the voices.
//
// Recognize: pick a recognizer and what it hears, a sample clip or speech made
// from the text with the chosen voice (a round trip, not played), and Listen.
// The lab shows what it heard, how many words it got wrong against what was
// said, and how long hearing it took.
//
// The voices and recognizers aren't in the image: tools/install-voices puts them
// on a device (or, with --local, on this Mac for make mac). One not there is
// listed as not installed.

import style from "./style.css";
import {
  button,
  buttonGroup,
  each,
  hstack,
  label,
  openWindow,
  request,
  scroll,
  select,
  signal,
  stream,
  textArea,
  toolbar,
  vstack,
  type Clip,
  type ListenPart,
  type ListenResult,
  type Recognizer,
  type RecognizersResult,
  type RequestError,
  type SpeakPart,
  type SpeakResult,
  type Voice,
  type VoicesResult,
} from "@idealos/sdk";
import {
  addListenRun,
  addRun,
  clipFor,
  errorsText,
  errorText,
  firstRecognizer,
  firstVoice,
  listenPhaseText,
  listenRunText,
  onListenPart,
  onPart,
  phaseText,
  recognitionText,
  recognizerLabel,
  ROUND_TRIP,
  runText,
  SAMPLE,
  sourceOptions,
  speedText,
  timingText,
  voiceFor,
  voiceLabel,
  type ListenPhase,
  type ListenRun,
  type Phase,
  type Run,
} from "./lab.ts";

type Tab = "speak" | "recognize";
const [tab, setTab] = signal<Tab>("speak");

const [voices, setVoices] = signal<Voice[]>([]);
const [voiceId, setVoiceId] = signal<string>("");
const [text, setText] = signal(SAMPLE);
const [phase, setPhase] = signal<Phase>({ kind: "idle" });
const [runs, setRuns] = signal<Run[]>([]);

const [recognizers, setRecognizers] = signal<Recognizer[]>([]);
const [clips, setClips] = signal<Clip[]>([]);
const [recognizerId, setRecognizerId] = signal<string>("");
const [source, setSource] = signal<string>(ROUND_TRIP);
const [listenPhase, setListenPhase] = signal<ListenPhase>({ kind: "idle" });
const [last, setLast] = signal<ListenRun | undefined>(undefined);
const [listenRuns, setListenRuns] = signal<ListenRun[]>([]);

let count = 0;
/** Cancels the streamed `speak` or `listen` under way. */
let cancel: (() => void) | undefined;

const voiceName = (id: string) => voices().find((v) => v.id === id)?.name ?? id;
const current = () => voices().find((v) => v.id === voiceId());
const recognizerName = (id: string) => recognizers().find((r) => r.id === id)?.name ?? id;
const currentRecognizer = () => recognizers().find((r) => r.id === recognizerId());

function load() {
  const failed = (e: RequestError) => setPhase({ kind: "failed", message: errorText(e.code, e.message) });
  request<VoicesResult>("speech", "voices").then((r) => {
    setVoices(r.voices);
    if (!r.voices.some((v) => v.id === voiceId())) setVoiceId(firstVoice(r.voices)?.id ?? "");
  }, failed);
  request<RecognizersResult>("speech", "recognizers").then(
    (r) => {
      setRecognizers(r.recognizers);
      setClips(r.clips);
      if (!r.recognizers.some((x) => x.id === recognizerId())) setRecognizerId(firstRecognizer(r.recognizers)?.id ?? "");
      if (!sourceOptions(r.clips).includes(source())) setSource(ROUND_TRIP);
    },
    (e: RequestError) => setListenPhase({ kind: "failed", message: errorText(e.code, e.message) }),
  );
}

function speak() {
  const voice = voiceId();
  const said = text();
  if (!voice || !said.trim()) return;
  // speechd stops the one before when a new one starts; stop hearing about it too.
  cancel?.();
  const n = ++count;
  setPhase({ kind: "synthesizing", voice });
  cancel = stream<SpeakPart, SpeakResult>(
    "speech",
    "speak",
    { voice, text: said },
    (part) => setPhase((p) => onPart(p.kind === "idle" || p.kind === "failed" ? { kind: "synthesizing", voice } : p, part)),
    (error, result) => {
      if (n !== count) return;
      cancel = undefined;
      const chars = Array.from(said).length;
      if (error) {
        const message = errorText(error.code, error.message);
        setPhase(error.code === "stopped" ? { kind: "idle" } : { kind: "failed", message });
        setRuns((r) => addRun(r, { n, voice, chars, error: message }));
      } else {
        setPhase({ kind: "idle" });
        setRuns((r) => addRun(r, { n, voice, chars, timing: result?.timing }));
      }
    },
  );
}

function recognize() {
  const recognizer = recognizerId();
  const clip = clipFor(clips(), source());
  const voice = voiceId();
  const said = text();
  if (!recognizer || (!clip && (!voice || !said.trim()))) return;
  cancel?.();
  const n = ++count;
  const base = { n, recognizer, source: clip ? clip.name : `${voiceName(voice)}'s speech`, expected: clip ? clip.text : said };
  setListenPhase({ kind: clip ? "recognizing" : "synthesizing" });
  cancel = stream<ListenPart, ListenResult>(
    "speech",
    "listen",
    { recognizer, source: clip ? { kind: "clip", id: clip.id } : { kind: "speech", voice, text: said } },
    (part) => setListenPhase(onListenPart(part)),
    (error, result) => {
      if (n !== count) return;
      cancel = undefined;
      let run: ListenRun;
      if (error || !result) {
        const message = errorText(error?.code, error?.message);
        setListenPhase(error?.code === "stopped" ? { kind: "idle" } : { kind: "failed", message });
        run = { ...base, error: message };
      } else {
        setListenPhase({ kind: "idle" });
        run = { ...base, heard: result.text, timing: result.timing, speech: result.speech ?? undefined };
      }
      setLast(run);
      setListenRuns((r) => addListenRun(r, run));
    },
  );
}

function stop() {
  void request("speech", "stop").catch(() => {});
}

load();

const voiceMenu = () =>
  select({
    options: () => voices().map(voiceLabel),
    value: () => (current() ? voiceLabel(current()!) : ""),
    onChange: (l) => setVoiceId(voiceFor(voices(), l)?.id ?? voiceId()),
  });

const roundTrip = () => clipFor(clips(), source()) === undefined;
const speaking = () => tab() === "speak";

// The text box is shared: what's typed to speak is also what a round trip says.
const speakHead = () =>
  vstack(
    { gap: 10, hidden: () => !speaking() },
    hstack({ gap: 8, align: "center" }, label({ text: "Voice" }), voiceMenu()),
    label({ class: "note", text: () => current()?.description ?? "No voices yet." }),
    label({
      class: "note",
      text: () => {
        const v = current();
        if (!v) return "Run tools/install-voices with the device's address to install them.";
        return v.installed ? `License: ${v.license}` : "Not installed: run tools/install-voices with the device's address.";
      },
    }),
  );

const recognizeHead = () =>
  vstack(
    { gap: 10, hidden: speaking },
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Recognizer" }),
      select({
        options: () => recognizers().map(recognizerLabel),
        value: () => (currentRecognizer() ? recognizerLabel(currentRecognizer()!) : ""),
        onChange: (l) => setRecognizerId(recognizers().find((r) => recognizerLabel(r) === l)?.id ?? recognizerId()),
      }),
    ),
    label({ class: "note", text: () => currentRecognizer()?.description ?? "No recognizers yet. Run tools/install-voices with the device's address." }),
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Hear" }),
      select({ options: () => sourceOptions(clips()), value: source, onChange: setSource }),
      label({ text: "spoken by", hidden: () => !roundTrip() }),
      hstack({ hidden: () => !roundTrip() }, voiceMenu()),
    ),
    label({
      class: "note",
      hidden: roundTrip,
      text: () => {
        const c = clipFor(clips(), source());
        return c ? `Said: “${c.text}”` : "";
      },
    }),
  );

const speakResults = () =>
  vstack(
    { grow: 1, gap: 10, hidden: () => !speaking() },
    label({ class: "status", text: () => phaseText(phase(), voiceName) }),
    label({
      class: "speed",
      hidden: () => phase().kind !== "speaking",
      text: () => {
        const p = phase();
        return p.kind === "speaking" ? speedText(p.timing.rtf) : "";
      },
    }),
    label({ class: "heading", text: "Runs" }),
    scroll(
      { grow: 1 },
      each(
        runs,
        (r) => String(r.n),
        (r) =>
          vstack(
            { gap: 2, padding: [4, 0] },
            label({ class: () => (r().error ? "run failed" : "run"), text: () => runText(r(), voiceName) }),
            label({ class: "note", text: () => speedText(r().timing?.rtf ?? 0) }),
          ),
        { gap: 4 },
      ),
    ),
  );

const recognizeResults = () =>
  vstack(
    { grow: 1, gap: 10, hidden: speaking },
    label({ class: "status", text: () => listenPhaseText(listenPhase()) }),
    vstack(
      { gap: 4, hidden: () => last()?.heard === undefined },
      label({ class: "heading", text: "Heard" }),
      label({ class: "heard", text: () => last()?.heard || "(nothing)" }),
      label({ class: "speed", text: () => errorsText(last()?.expected ?? "", last()?.heard ?? "") }),
      label({ class: "note", text: () => (last()?.timing ? recognitionText(last()!.timing!) : "") }),
      label({ class: "note", hidden: () => !last()?.speech, text: () => (last()?.speech ? `Speech: ${timingText(last()!.speech!)}` : "") }),
    ),
    label({ class: "heading", text: "Runs" }),
    scroll(
      { grow: 1 },
      each(
        listenRuns,
        (r) => String(r.n),
        (r) => label({ class: () => (r().error ? "run failed" : "run"), text: () => listenRunText(r(), recognizerName) }),
        { gap: 4 },
      ),
    ),
  );

await openWindow({ title: "Voice Lab", width: 640, height: 560, style, menu: ["Reload voices"], onMenu: load }, () =>
  vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { gap: 8, padding: [8, 12], align: "center" },
      buttonGroup(
        {},
        { label: "Speak", class: () => (speaking() ? "segment-on" : ""), onClick: () => setTab("speak") },
        { label: "Recognize", class: () => (tab() === "recognize" ? "segment-on" : ""), onClick: () => setTab("recognize") },
      ),
      hstack({ grow: 1 }),
      button({ label: "Stop", icon: "square", onClick: stop }),
      button({
        label: () => (speaking() ? "Speak" : "Listen"),
        icon: () => (speaking() ? "audio-lines" : "ear"),
        class: "primary",
        onClick: () => (speaking() ? speak() : recognize()),
      }),
    ),
    vstack(
      { grow: 1, gap: 10, padding: 12 },
      speakHead(),
      recognizeHead(),
      textArea({ value: text(), onChange: setText, h: 100, placeholder: "Something to say", hidden: () => !speaking() && !roundTrip() }),
      speakResults(),
      recognizeResults(),
    ),
  ),
);
