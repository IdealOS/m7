# Heart, a small text-to-speech voice

speechd's `heart` voice (`crates/speechd/src/heart.rs`), built into it. These are
files of the `paradee-web-v3` bundle from <https://mesmer.tools/free-tools/tts-generator>,
unchanged, as fetched on 2026-12-22 from `https://mesmer.tools/paradee/v3/` and checked
against its `SHA256SUMS`; the ones here are in `SHA256SUMS`, and match. Apache-2.0
(`LICENSE`; `LICENSES.md` is the bundle's own account of each file).

| File | What it is |
| --- | --- |
| `v4.pdn` | the voice: Heart v4's weights (`models/v4.pdn`) |
| `pdn_r.wasm` | what makes speech with them, for relaxed SIMD (`engine/`) |
| `misaki_lite.mjs`, `plx2.mjs`, `tokenizer.mjs`, `tokenizer.json` | text to the sounds the voice is given, and their numbers (`frontend/`) |
| `us.plx2` | the US English word list |
| `plx2_nn.wasm` | the small net that says how a word sounds: most of the list is kept as differences from its guess, so it runs for most words |
| `espeak_chain.mjs`, `misaki.js` | a fallback on eSpeak NG that `misaki_lite.mjs` imports; not used, and eSpeak NG (GPL-3.0) isn't here |

To take a newer one, replace the files, make `SHA256SUMS` again, and run speechd's
tests: one checks the sounds of the bundle's own reference sentences.
