// English into lolspeak. The dictionary, and the way it's used, are LOLTranslate.js's
// (https://github.com/mediaupstream/LOLTranslate.js), by way of meem makr:
//
// Copyright (C) 2011 by Derek Anderson / Media Upstream
//
// Permission is hereby granted, free of charge, to any person obtaining a copy of this
// software and associated documentation files (the "Software"), to deal in the Software
// without restriction, including without limitation the rights to use, copy, modify, merge,
// publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
// to whom the Software is furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all copies or
// substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
// INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
// PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
// FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
// OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
// DEALINGS IN THE SOFTWARE.

/** What each run of letters becomes, one of several at random. Longer ones come first, as
 * the first that matches is used. */
const DICTIONARY: Record<string, string | readonly string[]> = {
  "i can have": "i can has",
  "oh really": "orly",
  "seriously": "srsly",
  "uestion": "wesjun",

  "unless": "unles",
  "really": ["rly", "rily", "rilly", "rilley"],
  "you're": ["yore", "yr"],
  "buddah": "ceiling cat",
  "kitten": "kitteh",

  "cture": "kshur",
  "esque": "esk",
  "tious": "shus",
  "thank": ["fank", "tank", "thx", "thnx"],
  "world": ["wurrld", "whirld", "wurld", "wrld"],
  "hello": "oh hai",
  "howdy": "oh hai",
  "allah": "ceiling cat",
  "diety": "ceiling cat",
  "kitty": "kitteh",

  "this": "thiz",
  "eady": "eddy",
  "what": ["wut", "whut"],
  "more": "moar",
  "sion": "shun",
  "just": "jus",
  "want": "waants",
  "eese": "eez",
  "ucke": ["ukki", "ukke"],
  "like": ["likes", "liek"],
  "love": ["loves", "lub", "lubs", "luv"],
  "outh": "owf",
  "scio": "shu",
  "ture": "chur",
  "sure": "shur",
  "were": "was",
  "ease": "eez",
  "have": ["has", "hav", "haz a"],
  "your": ["yur", "ur", "yore", "yoar"],
  "good": ["gud", "goed", "guud", "gude", "gewd"],
  "ight": "ite",
  "tion": "shun",

  "ome": "um",
  "are": ["r", "is", "ar"],
  "you": ["yu", "yous", "yoo", "u"],
  "the": "teh",
  "ose": "oze",
  "ead": "edd",
  "eak": "ekk",
  "age": "uj",
  "dog": "slowpaw",
  "who": "hoo",
  "ese": "eez",
  "too": ["to", "2"],
  "tty": "tteh",
  "thy": "fee",
  "que": "kwe",
  "oth": "udd",
  "ing": ["in", "ins", "ng", "ing"],
  "ove": ["oov", "ove", "uuv", "uv", "oove"],
  "for": ["fore", "4", "fr", "fur", "for", "foar"],
  "i'm": "im",
  "hey": "oh hai",
  "god": "ceiling cat",
  "cat": "kitteh",

  "ph": "f",
  "as": "az",
  "my": ["muh", "mah"],
  "er": "r",
  "of": ["of", "ov", "of"],
  "is": ["ar teh", "ar"],
  "nd": "n",
  "ok": ["k", "kay"],
  "ym": "im",
  "ly": "li",
};

const PATTERN = new RegExp(Object.keys(DICTIONARY).join("|"), "g");

/** `text` in lolspeak. `random` picks among a word's spellings, from 0 up to 1. */
export function lolspeak(text: string, random: () => number = Math.random): string {
  return text.toLowerCase().replace(PATTERN, (found) => {
    const to = DICTIONARY[found] ?? found;
    return typeof to === "string" ? to : (to[Math.floor(random() * to.length)] ?? found);
  });
}
