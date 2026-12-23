// The text half of the `heart` voice: what the engine (heart.rs) runs in
// QuickJS, over the voice's own scripts in third_party/heart.
//
// The host gives `lexicon` (us.plx2's bytes) and `vocabulary` (tokenizer.json's
// text), and what heart-host.js uses.

import "./heart-host.js"; // first: the scripts use it as they load
import { parsePlx2 } from "./plx2.mjs";
import { loadTokenizer, tokenize } from "./tokenizer.mjs";
import { setEspeak } from "./espeak_chain.mjs";
import { useFullLexicon, g2p } from "./misaki_lite.mjs";

/** The most sounds the voice says at once: 512, less one at each end and some room. */
const MOST = 500;

await loadTokenizer(JSON.parse(vocabulary));
// A word no rule and no list covers is left as it is; the tokenizer drops what isn't a sound.
setEspeak(async () => ({ phonemize: async (text) => text }));
const nothing = { get: () => undefined, has: () => false, raw: () => undefined };
useFullLexicon(parsePlx2(lexicon, { wasmBytes: new Uint8Array(1) }), nothing);

/** `sounds` in parts of at most MOST, cut after a pause, else between words. */
function parts(sounds) {
  const out = [];
  let rest = Array.from(sounds);
  while (rest.length > MOST) {
    const head = rest.slice(0, MOST);
    let cut = head.findLastIndex((c, i) => i > MOST / 3 && c === " " && ",;:—…".includes(head[i - 1]));
    if (cut <= 0) cut = head.lastIndexOf(" ");
    if (cut <= 0) cut = MOST;
    out.push(head.slice(0, cut).join(""));
    rest = rest.slice(cut);
  }
  out.push(rest.join(""));
  return out;
}

/** The sounds of a sentence as the numbers the voice takes, a list for each part. */
export async function sounds(sentence) {
  return parts(await g2p(sentence)).map((p) => Array.from(tokenize(p.trim())));
}
