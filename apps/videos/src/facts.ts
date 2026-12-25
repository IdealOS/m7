// What a video's Details say, without any UI: the codes videod and the jellyfin
// service give (a `VideoInfo`) as words. What isn't known has no row.

import type { TrackInfo, VideoInfo } from "@idealos/sdk";
import { byteText } from "../../../sdk/src/bytes.ts";
import { clock } from "./videos.ts";

/** One row: what it is, and a line for each value (each track has its own). */
export interface Fact {
  name: string;
  lines: string[];
}

/** How the video playing gets here from the server; null for a file on this device. */
export interface Served {
  /** The server converts the picture. */
  picture: boolean;
  /** What it converts the sound to, by its code, or null. */
  sound: string | null;
}

const CODECS: Record<string, string> = {
  h264: "H.264",
  avc: "H.264",
  hevc: "H.265 (HEVC)",
  h265: "H.265 (HEVC)",
  av1: "AV1",
  vp8: "VP8",
  vp9: "VP9",
  mpeg1video: "MPEG-1",
  mpeg2video: "MPEG-2",
  mpeg4: "MPEG-4",
  msmpeg4v3: "MPEG-4 (Microsoft)",
  vc1: "VC-1",
  aac: "AAC",
  ac3: "AC-3 (Dolby Digital)",
  eac3: "E-AC-3 (Dolby Digital Plus)",
  truehd: "Dolby TrueHD",
  dts: "DTS",
  dca: "DTS",
  flac: "FLAC",
  alac: "Apple Lossless",
  mp1: "MP1",
  mp2: "MP2",
  mp3: "MP3",
  opus: "Opus",
  vorbis: "Vorbis",
  subrip: "SRT",
  srt: "SRT",
  ass: "ASS",
  ssa: "SSA",
  webvtt: "WebVTT",
  mov_text: "MP4 text",
  dvdsub: "DVD pictures",
  dvd_subtitle: "DVD pictures",
  pgssub: "Blu-ray pictures",
  hdmv_pgs_subtitle: "Blu-ray pictures",
  dvbsub: "DVB pictures",
};

/** A codec's name; one not known here by its code in capitals. */
export function codecName(code: string): string {
  if (code.startsWith("pcm")) return "PCM";
  return CODECS[code] ?? code.toUpperCase();
}

/** A container's name. Jellyfin says an MP4 is `mov,mp4,m4a,3gp,3g2,mj2`. */
export function containerName(code: string): string {
  const all = code.split(",");
  if (all.includes("mp4")) return "MP4";
  const first = all[0]!;
  const names: Record<string, string> = { mkv: "Matroska (MKV)", matroska: "Matroska (MKV)", webm: "WebM", mov: "QuickTime", ts: "MPEG-TS", mpegts: "MPEG-TS" };
  return names[first] ?? first.toUpperCase();
}

// ISO 639-2 has two codes for some languages, and files use either, or 639-1's.
const LANGUAGES: Record<string, string> = {};
for (const [name, codes] of [
  ["Arabic", "ar ara"],
  ["Bulgarian", "bg bul"],
  ["Catalan", "ca cat"],
  ["Chinese", "zh zho chi"],
  ["Croatian", "hr hrv"],
  ["Czech", "cs ces cze"],
  ["Danish", "da dan"],
  ["Dutch", "nl nld dut"],
  ["English", "en eng"],
  ["Estonian", "et est"],
  ["Finnish", "fi fin"],
  ["French", "fr fra fre"],
  ["German", "de deu ger"],
  ["Greek", "el ell gre"],
  ["Hebrew", "he heb"],
  ["Hindi", "hi hin"],
  ["Hungarian", "hu hun"],
  ["Icelandic", "is isl ice"],
  ["Indonesian", "id ind"],
  ["Italian", "it ita"],
  ["Japanese", "ja jpn"],
  ["Korean", "ko kor"],
  ["Latvian", "lv lav"],
  ["Lithuanian", "lt lit"],
  ["Malay", "ms msa may"],
  ["Norwegian", "no nor nb nob nn nno"],
  ["Persian", "fa fas per"],
  ["Polish", "pl pol"],
  ["Portuguese", "pt por"],
  ["Romanian", "ro ron rum"],
  ["Russian", "ru rus"],
  ["Serbian", "sr srp"],
  ["Slovak", "sk slk slo"],
  ["Slovenian", "sl slv"],
  ["Spanish", "es spa"],
  ["Swedish", "sv swe"],
  ["Tamil", "ta tam"],
  ["Telugu", "te tel"],
  ["Thai", "th tha"],
  ["Turkish", "tr tur"],
  ["Ukrainian", "uk ukr"],
  ["Vietnamese", "vi vie"],
] as const)
  for (const code of codes.split(" ")) LANGUAGES[code] = name;

/** A language's name from its code (`eng`, `en-GB`); one not known here by the code. */
export function languageName(code: string): string {
  return LANGUAGES[code.toLowerCase().split("-")[0]!] ?? code;
}

function channelText(n: number): string {
  return n === 1 ? "mono" : n === 2 ? "stereo" : n === 6 ? "5.1" : n === 8 ? "7.1" : `${n} channels`;
}

/** Bits a second: "16.1 Mbit/s", "192 kbit/s". */
export function bitrateText(bits: number): string {
  return bits >= 1e6 ? `${(bits / 1e6).toFixed(1)} Mbit/s` : `${Math.round(bits / 1000)} kbit/s`;
}

function rangeText(code: string): string {
  const c = code.toUpperCase();
  const base = c.includes("HDR10PLUS") ? "HDR10+" : c.includes("HDR10") ? "HDR10" : c.includes("HLG") ? "HLG" : c.includes("SDR") ? "SDR" : "";
  if (c.startsWith("DOVI")) return base ? `HDR (Dolby Vision, ${base})` : "HDR (Dolby Vision)";
  if (base === "SDR") return "SDR";
  return base ? `HDR (${base})` : c === "HDR" ? "HDR" : code;
}

/** A track in a line: "English, AAC, stereo (Commentary)". */
export function trackText(t: TrackInfo): string {
  const parts: string[] = [];
  if (t.language) parts.push(languageName(t.language));
  if (t.codec) parts.push(codecName(t.codec));
  if (t.channels) parts.push(channelText(t.channels));
  const line = parts.join(", ");
  if (!t.title) return line || "Unknown";
  return line ? `${line} (${t.title})` : t.title;
}

/** How the video playing gets here: `size` is the picture videod plays. */
export function playsText(served: Served | null, size: { width: number; height: number } | null): string {
  if (served?.picture) {
    const at = size ? `, ${size.width}×${size.height}` : "";
    const sound = served.sound ? `, with ${codecName(served.sound)} sound` : "";
    return `Converted by the server to H.264${at}${sound}`;
  }
  if (served?.sound) return `Picture direct from the file; sound converted by the server to ${codecName(served.sound)}`;
  return "Direct from the file";
}

/** The rows of a video's Details, with how it plays first while it's playing. */
export function factsOf(info: VideoInfo, plays: string | null): Fact[] {
  const facts: Fact[] = [];
  const add = (name: string, ...lines: (string | null | undefined)[]) => {
    const said = lines.filter((l): l is string => !!l);
    if (said.length > 0) facts.push({ name, lines: said });
  };
  const p = info.picture;
  add("Playing", plays);
  if (p?.width && p.height) add("Resolution", `${p.width}×${p.height}`);
  if (p?.codec) add("Video", [codecName(p.codec), p.profile, p.bitDepth && `${p.bitDepth}-bit`].filter(Boolean).join(", "));
  // Three decimals tell 23.976 from 24; a whole rate needs none.
  if (p?.frameRate) add("Frame rate", `${Number(p.frameRate.toFixed(3))} fps`);
  if (p?.range) add("Range", rangeText(p.range));
  if (info.bitrate) add("Bitrate", bitrateText(info.bitrate));
  if (info.duration) add("Length", clock(info.duration));
  if (info.size) add("File size", byteText(info.size));
  if (info.container) add("Container", containerName(info.container));
  add("Sound", ...(info.sound ?? []).map(trackText));
  add("Subtitles", ...(info.subtitles ?? []).map(trackText));
  return facts;
}
