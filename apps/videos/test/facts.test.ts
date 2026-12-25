import assert from "node:assert/strict";
import { test } from "node:test";

import { bitrateText, codecName, containerName, factsOf, languageName, playsText, trackText } from "../src/facts.ts";

const film = {
  container: "mkv",
  duration: 734,
  size: 1_500_000_000,
  bitrate: 16_349_000,
  picture: { codec: "hevc", profile: "Main 10", bitDepth: 10, width: 3840, height: 1608, frameRate: 23.976024, range: "SDR" },
  sound: [
    { language: "eng", codec: "eac3", channels: 6 },
    { language: "eng", codec: "aac", channels: 2, title: "Commentary" },
  ],
  subtitles: [{ language: "ger", codec: "subrip" }],
};

test("a film's details, in order", () => {
  assert.deepEqual(factsOf(film, "Direct from the file"), [
    { name: "Playing", lines: ["Direct from the file"] },
    { name: "Resolution", lines: ["3840×1608"] },
    { name: "Video", lines: ["H.265 (HEVC), Main 10, 10-bit"] },
    { name: "Frame rate", lines: ["23.976 fps"] },
    { name: "Range", lines: ["SDR"] },
    { name: "Bitrate", lines: ["16.3 Mbit/s"] },
    { name: "Length", lines: ["12:14"] },
    { name: "File size", lines: ["1.5 GB"] },
    { name: "Container", lines: ["Matroska (MKV)"] },
    { name: "Sound", lines: ["English, E-AC-3 (Dolby Digital Plus), 5.1", "English, AAC, stereo (Commentary)"] },
    { name: "Subtitles", lines: ["German, SRT"] },
  ]);
});

test("what isn't known is left out", () => {
  assert.deepEqual(factsOf({ sound: [], subtitles: [] }, null), []);
  assert.deepEqual(
    factsOf({ size: 940, picture: { codec: "h264", frameRate: 30 }, sound: [], subtitles: [] }, null).map((f) => f.lines),
    [["H.264"], ["30 fps"], ["940 bytes"]],
  );
});

test("how it plays: direct, or what the server converts it into", () => {
  const size = { width: 1920, height: 804 };
  assert.equal(playsText(null, size), "Direct from the file");
  assert.equal(playsText({ picture: false, sound: null }, size), "Direct from the file");
  assert.equal(playsText({ picture: false, sound: "mp3" }, size), "Picture direct from the file; sound converted by the server to MP3");
  assert.equal(playsText({ picture: true, sound: "mp3" }, size), "Converted by the server to H.264, 1920×804, with MP3 sound");
  assert.equal(playsText({ picture: true, sound: null }, null), "Converted by the server to H.264");
});

test("codes as words, and unknown ones as they are", () => {
  assert.equal(codecName("pcm_s16le"), "PCM");
  assert.equal(codecName("wmav2"), "WMAV2");
  assert.equal(containerName("mov,mp4,m4a,3gp,3g2,mj2"), "MP4");
  assert.equal(containerName("avi"), "AVI");
  assert.equal(languageName("fre"), "French");
  assert.equal(languageName("en-GB"), "English");
  assert.equal(languageName("tlh"), "tlh");
  assert.equal(bitrateText(192_000), "192 kbit/s");
  assert.equal(trackText({ codec: "aac", channels: 1 }), "AAC, mono");
  assert.equal(trackText({}), "Unknown");
});

test("the range says which HDR", () => {
  const range = (r: string) => factsOf({ picture: { range: r }, sound: [], subtitles: [] }, null)[0]?.lines[0];
  assert.equal(range("HDR10"), "HDR (HDR10)");
  assert.equal(range("HDR10Plus"), "HDR (HDR10+)");
  assert.equal(range("HLG"), "HDR (HLG)");
  assert.equal(range("DOVIWithHDR10"), "HDR (Dolby Vision, HDR10)");
  assert.equal(range("DOVI"), "HDR (Dolby Vision)");
  assert.equal(range("HDR"), "HDR");
});
