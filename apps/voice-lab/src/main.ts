// Voice Lab: try the text-to-speech voices speechd speaks with. Pick a voice,
// type something, and Speak: speechd makes the speech with the voice's model on
// the CPU and audiod plays it. The lab shows how long making it took, with and
// without loading the model, and the real-time factor (under 1 is faster than
// it's spoken), and keeps the runs so far to compare the voices.
//
// The voices aren't in the image: tools/install-voices puts them on a device
// (or, with --local, on this Mac for make mac). A voice not there is listed as
// not installed.

import style from "./style.css";
import { button, each, hstack, label, openWindow, request, scroll, select, signal, stream, textArea, toolbar, vstack, type RequestError, type SpeakPart, type SpeakResult, type Voice, type VoicesResult } from "@idealos/sdk";
import { addRun, errorText, firstVoice, onPart, phaseText, runText, SAMPLE, speedText, voiceFor, voiceLabel, type Phase, type Run } from "./lab.ts";

const [voices, setVoices] = signal<Voice[]>([]);
const [voiceId, setVoiceId] = signal<string>("");
const [text, setText] = signal(SAMPLE);
const [phase, setPhase] = signal<Phase>({ kind: "idle" });
const [runs, setRuns] = signal<Run[]>([]);
let count = 0;
/** Cancels the streamed `speak` under way. */
let cancel: (() => void) | undefined;

const voiceName = (id: string) => voices().find((v) => v.id === id)?.name ?? id;
const current = () => voices().find((v) => v.id === voiceId());

function loadVoices() {
  request<VoicesResult>("speech", "voices").then(
    (r) => {
      setVoices(r.voices);
      if (!r.voices.some((v) => v.id === voiceId())) setVoiceId(firstVoice(r.voices)?.id ?? "");
    },
    (e: RequestError) => setPhase({ kind: "failed", message: errorText(e.code, e.message) }),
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

function stop() {
  void request("speech", "stop").catch(() => {});
}

loadVoices();

await openWindow({ title: "Voice Lab", width: 640, height: 520, style, menu: ["Reload voices"], onMenu: loadVoices }, () =>
  vstack(
    { grow: 1, gap: 0 },
    toolbar(
      { gap: 8, padding: [8, 12], align: "center" },
      label({ text: "Voice" }),
      select({
        options: () => voices().map(voiceLabel),
        value: () => (current() ? voiceLabel(current()!) : ""),
        onChange: (l) => setVoiceId(voiceFor(voices(), l)?.id ?? voiceId()),
      }),
      hstack({ grow: 1 }),
      button({ label: "Stop", icon: "square", onClick: stop }),
      button({ label: "Speak", icon: "audio-lines", class: "primary", onClick: speak }),
    ),
    vstack(
      { grow: 1, gap: 10, padding: 12 },
      label({ class: "note", text: () => current()?.description ?? "No voices yet." }),
      label({
        class: "note",
        text: () => {
          const v = current();
          if (!v) return "Run tools/install-voices with the device's address to install them.";
          return v.installed ? `License: ${v.license}` : "Not installed: run tools/install-voices with the device's address.";
        },
      }),
      textArea({ value: text(), onChange: setText, h: 140, placeholder: "Something to say" }),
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
    ),
  ),
);
