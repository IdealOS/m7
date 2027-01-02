// Voice Lab: try the voices speechd speaks with, and the recognizers it listens
// with.
//
// Speak: pick a voice, type something, and Speak: speechd makes the speech with
// the voice's model on the CPU and audiod plays it. With Stream on (the default),
// it's made a sentence or a few at a time and each piece plays as soon as it's
// made, so it starts sooner; off, it plays once all of it is made. The lab shows
// how long making it took, with and without loading the model, the real-time
// factor (under 1 is faster than it's spoken) and how soon it was first heard,
// and keeps the runs so far to compare the voices and the two ways.
//
// Recognize: pick a recognizer, and Listen. It hears the microphone unless told
// otherwise: each thing said is added to the transcript after a short pause, until
// Stop. It can also hear a sample clip, or speech made from the text with the
// chosen voice (a round trip, not played). The lab shows what it heard, how many
// words it got wrong against what was said, and how long hearing it took.
//
// Heart is built into speechd. The other voices and the recognizers aren't in the
// image: while any is missing, a bar
// offers to install them: speechd fetches them from GitHub, showing how far it
// has got (tools/install-voices does the same from a Mac). "Reinstall voices"
// in the menu fetches them again.

import style from "./style.css";
import {
  button,
  buttonGroup,
  checkbox,
  each,
  hstack,
  label,
  openWindow,
  progressBar,
  request,
  requestWithProgress,
  scroll,
  select,
  signal,
  stream,
  textArea,
  toolbar,
  vstack,
  type Clip,
  type ProgressRequest,
  type ListenPart,
  type ListenResult,
  type Recognizer,
  type RecognizersResult,
  type RequestError,
  type SpeakPart,
  type SpeakResult,
  type Voice,
  type VoicesResult,
} from "moxonkit";
import {
  addHeard,
  addListenRun,
  anyMissing,
  addRun,
  clipFor,
  errorsText,
  errorText,
  firstRecognizer,
  firstSoundText,
  firstVoice,
  installText,
  listenPhaseText,
  listenRunText,
  MICROPHONE,
  microphoneErrorText,
  onListenPart,
  onPart,
  phaseText,
  recognitionText,
  recognizerLabel,
  ROUND_TRIP,
  runText,
  SAMPLE,
  showInstall,
  sourceOptions,
  speedText,
  timingText,
  voiceFor,
  voiceLabel,
  type Install,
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
/** Play the speech a piece at a time, as it's made (speechd's `stream`). */
const [streamed, setStreamed] = signal(true);

const [recognizers, setRecognizers] = signal<Recognizer[]>([]);
const [clips, setClips] = signal<Clip[]>([]);
const [recognizerId, setRecognizerId] = signal<string>("");
const [source, setSource] = signal<string>(MICROPHONE);
const [listenPhase, setListenPhase] = signal<ListenPhase>({ kind: "idle" });
const [last, setLast] = signal<ListenRun | undefined>(undefined);
const [listenRuns, setListenRuns] = signal<ListenRun[]>([]);

const [install, setInstall] = signal<Install>({ kind: "idle" });
/** The install under way, to cancel. */
let installing: ProgressRequest<null> | undefined;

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
      if (!sourceOptions(r.clips).includes(source())) setSource(MICROPHONE);
    },
    (e: RequestError) => setListenPhase({ kind: "failed", message: errorText(e.code, e.message) }),
  );
}

function speak() {
  const voice = voiceId();
  const said = text();
  const inPieces = streamed();
  if (!voice || !said.trim()) return;
  // speechd stops the one before when a new one starts; stop hearing about it too.
  cancel?.();
  const n = ++count;
  setPhase({ kind: "synthesizing", voice });
  cancel = stream<SpeakPart, SpeakResult>(
    "speech",
    "speak",
    { voice, text: said, stream: inPieces },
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
        setRuns((r) =>
          addRun(r, { n, voice, chars, timing: result?.timing, firstSound: result?.firstSound, pieces: inPieces ? result?.pieces : undefined }),
        );
      }
    },
  );
}

function recognize() {
  const recognizer = recognizerId();
  const clip = clipFor(clips(), source());
  const voice = voiceId();
  const said = text();
  const live = microphone();
  if (!recognizer || (!clip && !live && (!voice || !said.trim()))) return;
  cancel?.();
  const n = ++count;
  const base: ListenRun = live
    ? { n, recognizer, source: "the microphone", expected: "" }
    : { n, recognizer, source: clip ? clip.name : `${voiceName(voice)}'s speech`, expected: clip ? clip.text : said };
  let transcript = "";
  if (live) setLast(undefined);
  setListenPhase({ kind: live ? "loading" : clip ? "recognizing" : "synthesizing" });
  cancel = stream<ListenPart, ListenResult>(
    "speech",
    "listen",
    { recognizer, source: live ? { kind: "microphone" } : clip ? { kind: "clip", id: clip.id } : { kind: "speech", voice, text: said } },
    (part) => {
      if (n !== count) return;
      setListenPhase((p) => onListenPart(p, part));
      if (part.state === "heard") {
        transcript = addHeard(transcript, part.text);
        setLast({ ...base, heard: transcript });
      }
    },
    (error, result) => {
      if (n !== count) return;
      cancel = undefined;
      let run: ListenRun;
      if (error || !result) {
        const message = (live ? microphoneErrorText : errorText)(error?.code, error?.message);
        setListenPhase(error?.code === "stopped" ? { kind: "idle" } : { kind: "failed", message });
        run = { ...base, heard: transcript || undefined, error: message };
      } else {
        setListenPhase({ kind: "idle" });
        run = { ...base, heard: result.text, timing: result.timing, speech: result.speech ?? undefined };
      }
      setLast(run);
      setListenRuns((r) => addListenRun(r, run));
    },
  );
}

const missing = () => anyMissing(voices(), recognizers(), clips());

function installVoices() {
  if (installing) return;
  setInstall({ kind: "installing", progress: null });
  const req = requestWithProgress<null>("speech", "install", null, (p) => setInstall({ kind: "installing", progress: p }));
  installing = req;
  req.result.then(
    () => {
      installing = undefined;
      setInstall({ kind: "done" });
      load();
    },
    (e: RequestError) => {
      installing = undefined;
      setInstall(e.code === "stopped" ? { kind: "idle" } : { kind: "failed", message: errorText(e.code, e.message) });
      load();
    },
  );
}

/** Stop installing: speechd stops, and leaves the voices there as they were. */
function cancelInstall() {
  installing?.cancel();
  installing = undefined;
  setInstall({ kind: "idle" });
}

function stop() {
  // The microphone closes, and the last words come.
  setListenPhase((p) => (p.kind === "listening" ? { kind: "finishing" } : p));
  void request("speech", "stop").catch(() => {});
}

load();

const voiceMenu = () =>
  select({
    options: () => voices().map(voiceLabel),
    value: () => (current() ? voiceLabel(current()!) : ""),
    onChange: (l) => setVoiceId(voiceFor(voices(), l)?.id ?? voiceId()),
  });

const microphone = () => source() === MICROPHONE;
const roundTrip = () => source() === ROUND_TRIP;
const speaking = () => tab() === "speak";

// The text box is shared: what's typed to speak is also what a round trip says.
const speakHead = () =>
  vstack(
    { gap: 10, hidden: () => !speaking() },
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Voice" }),
      voiceMenu(),
      hstack({ grow: 1 }),
      checkbox({ label: "Stream: play each sentence as it's made", checked: streamed, onChange: setStreamed }),
    ),
    label({ class: "note", text: () => current()?.description ?? "No voices yet." }),
    label({
      class: "note",
      text: () => {
        const v = current();
        if (!v) return "Install the voices to use them.";
        return v.installed ? `License: ${v.license}` : "Not installed yet.";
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
    label({ class: "note", text: () => currentRecognizer()?.description ?? "No recognizers yet." }),
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Hear" }),
      select({ options: () => sourceOptions(clips()), value: source, onChange: setSource }),
      label({ text: "spoken by", hidden: () => !roundTrip() }),
      hstack({ hidden: () => !roundTrip() }, voiceMenu()),
    ),
    label({ class: "note", hidden: () => !microphone(), text: "Choose the microphone in Settings, Sound. What you say stays on this device, and isn't kept." }),
    label({
      class: "note",
      hidden: () => roundTrip() || microphone(),
      text: () => {
        const c = clipFor(clips(), source());
        return c ? `Said: “${c.text}”` : "";
      },
    }),
  );

// Above both tabs, while anything is missing or an install is under way.
const installBar = () =>
  vstack(
    { gap: 8, padding: [10, 12], class: "install", hidden: () => !showInstall(install(), missing()) },
    hstack(
      { gap: 8, align: "center" },
      hstack({ grow: 1 }, label({ class: () => (install().kind === "failed" ? "failed" : ""), text: () => installText(install(), missing()) })),
      button({
        label: () => (install().kind === "failed" ? "Try again" : "Install voices"),
        icon: "download",
        class: "primary",
        hidden: () => install().kind === "installing" || (install().kind !== "failed" && !missing()),
        onClick: installVoices,
      }),
      button({ label: "Cancel", hidden: () => install().kind !== "installing", onClick: cancelInstall }),
    ),
    progressBar({
      value: () => {
        const i = install();
        return i.kind === "installing" ? (i.progress ?? { done: 0 }) : null;
      },
      hidden: () => install().kind !== "installing",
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
            label({ class: "note", text: () => [firstSoundText(r()), speedText(r().timing?.rtf ?? 0)].filter((t) => t).join(", ") }),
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
      label({ class: "speed", hidden: () => !last()?.expected, text: () => errorsText(last()?.expected ?? "", last()?.heard ?? "") }),
      label({ class: "note", hidden: () => !last()?.timing, text: () => (last()?.timing ? recognitionText(last()!.timing!) : "") }),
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

await openWindow({ title: "Voice Lab", width: 640, height: 560, style, menu: ["Reload voices", "Reinstall voices"], onMenu: (item) => (item === "Reinstall voices" ? installVoices() : load()) }, () =>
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
    installBar(),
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
