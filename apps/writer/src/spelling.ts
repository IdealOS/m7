// Which words of a document are misspelled. spelld does the checking; this keeps what it
// said by paragraph, asks again only about those that changed, and moves the marks in one
// that's being typed in until the answer comes. So typing never waits for it.

import { effect, signal, untrack } from "moxonkit";
import type { Misspelling } from "../../../sdk/src/spelling.ts";
import { chars, cut, lengthOf, type Para, type Paras, textOf } from "./model.ts";

/** From one character to another. */
export type Range = readonly [number, number];

/** How long typing has to stop for before what was typed is checked. */
const PAUSE = 300;
/** How long before it's asked again, when it couldn't answer. */
const AGAIN = 10_000;
/** The most asked about at once, in UTF-16 units: under spelld's limit, whatever the letters. */
const MOST = 200_000;

/** `found`, in UTF-16 units, in characters as a text area counts them. */
export function inChars(text: string, found: readonly Misspelling[]): Range[] {
  let [seen, at] = [0, 0];
  const to = (unit: number) => {
    at += chars(text.slice(seen, unit));
    seen = unit;
    return at;
  };
  return found.map((m) => [to(m.start), to(m.end)]);
}

/** Where `ranges` of `was` are in `now`, without those in the part that changed. */
export function moved(was: string, now: string, ranges: readonly Range[]): Range[] {
  if (ranges.length === 0 || was === now) return [...ranges];
  const [a, b] = [Array.from(was), Array.from(now)];
  const most = Math.min(a.length, b.length);
  let start = 0;
  while (start < most && a[start] === b[start]) start++;
  let end = 0;
  while (end < most - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const by = b.length - a.length;
  return ranges.flatMap(([from, to]): Range[] => {
    // One that touches the change may be part of a longer word now.
    if (to < start) return [[from, to]];
    return from > a.length - end ? [[from + by, to + by]] : [];
  });
}

export interface SpellerOptions {
  /** The language to check in, or null not to. */
  language: () => string | null;
  /** All there is to check. */
  paras: () => Iterable<Para>;
  /** Words to say nothing of. */
  ignored: () => ReadonlySet<string>;
  /** Where the misspelled words are in each text: spelld's `check`. */
  check: (language: string, texts: string[]) => Promise<Misspelling[][]>;
}

export interface Speller {
  /** Where the misspelled words of `paras` are, in characters of all of it. */
  marks: (paras: Paras) => Range[];
  /** `word` is right from now on. */
  learned: (word: string) => void;
  /** Check it all again: what's right has changed. */
  again: () => void;
  /** Why it can't be checked, or nothing. */
  problem: () => string;
}

/** Make one in a component: it stops with it. */
export function speller(o: SpellerOptions): Speller & { stop: () => void } {
  /** What each text's misspellings are, in the language it's all being checked in. */
  let known = new Map<string, readonly Range[]>();
  /** Each paragraph's text when it was last known, by its id. */
  let last = new Map<string, { text: string; at: readonly Range[] }>();
  /** Words learned here, that `known` may still have. */
  const right = new Set<string>();
  /** How many times something more has been known. */
  const [round, setRound] = signal(0);
  const [problem, setProblem] = signal("");
  let timer: ReturnType<typeof setTimeout> | null = null;
  /** Counts the languages: an answer in an old one is no use. */
  let era = 0;
  let asking = false;

  const later = (ms: number) => {
    if (timer !== null) clearTimeout(timer);
    timer = setTimeout(() => void ask(), ms);
  };

  const ask = async () => {
    const language = untrack(o.language);
    if (asking || language === null) return;
    const mine = era;
    const texts = new Set<string>();
    const all = new Set<string>();
    for (const p of untrack(o.paras)) {
      const text = textOf(p);
      all.add(text);
      if (!known.has(text) && text.trim() !== "") texts.add(text);
    }
    // What's no longer in it is forgotten, once that's most of what's known.
    if (known.size > 2 * all.size + 100) known = new Map([...known].filter(([t]) => all.has(t)));
    asking = true;
    try {
      while (texts.size > 0 && mine === era) {
        const some: string[] = [];
        let size = 0;
        for (const t of texts) {
          if (some.length > 0 && size + t.length > MOST) break;
          some.push(t);
          size += t.length;
          texts.delete(t);
        }
        const found = await o.check(language, some);
        if (mine !== era) break;
        some.forEach((t, i) => known.set(t, inChars(t, found[i] ?? [])));
        setProblem("");
        setRound((n) => n + 1);
      }
    } catch (e) {
      const { code, message } = e as Error & { code?: string };
      if (mine === era) setProblem(code === "no_language" ? "There’s no dictionary for this language." : `Spelling can’t be checked now: ${message}`);
      if (code !== "no_language") later(AGAIN);
    } finally {
      asking = false;
    }
    // Asked for something else meanwhile.
    if (mine !== era) later(0);
  };

  const again = () => {
    era++;
    known = new Map();
    later(0);
  };
  effect(() => {
    o.language();
    untrack(() => {
      last = new Map();
      setProblem("");
      again();
      setRound((n) => n + 1);
    });
  });
  let first = true;
  effect(() => {
    o.paras();
    if (!first) later(PAUSE);
    first = false;
  });

  const inPara = (p: Para): readonly Range[] => {
    const text = textOf(p);
    const now = known.get(text);
    const was = last.get(p.id);
    if (now) {
      if (was?.text !== text || was.at !== now) last.set(p.id, { text, at: now });
      return now;
    }
    return was ? moved(was.text, text, was.at) : [];
  };
  const marks = (paras: Paras): Range[] => {
    round();
    if (o.language() === null) return [];
    const ignored = o.ignored();
    const out: Range[] = [];
    let start = 0;
    for (const p of paras) {
      for (const [from, to] of inPara(p)) {
        const word = wordIn(cut(textOf(p), from, to));
        if (!ignored.has(word) && !right.has(word)) out.push([start + from, start + to]);
      }
      start += lengthOf(p) + 1;
    }
    return out;
  };

  return {
    marks,
    learned: (word) => {
      right.add(word);
      setRound((n) => n + 1);
      again();
    },
    again: () => {
      right.clear();
      again();
    },
    problem,
    stop: () => {
      era++;
      if (timer !== null) clearTimeout(timer);
    },
  };
}

/** A misspelled word as it's added to a dictionary or ignored: without a possessive's end. */
export function wordIn(marked: string): string {
  return marked.replace(/['’]s$/u, "");
}

/** The language for one who reads `locale`, of those there are. Another place's spellings
 * would be wrong, so it's that very one or one for every place, or none. */
export function languageFor(locale: string, all: readonly string[]): string | null {
  return all.find((l) => l === locale) ?? all.find((l) => l === locale.split("-")[0]) ?? null;
}

/** Languages there are Hunspell dictionaries for: the app runtime's Intl has no names. */
const NAMES: Readonly<Record<string, string>> = {
  ca: "Catalan", cs: "Czech", da: "Danish", de: "German", el: "Greek", en: "English", es: "Spanish", fr: "French", hr: "Croatian", hu: "Hungarian", it: "Italian", nb: "Norwegian Bokmål",
  nl: "Dutch", nn: "Norwegian Nynorsk", pl: "Polish", pt: "Portuguese", ro: "Romanian", ru: "Russian", sk: "Slovak", sl: "Slovenian", sv: "Swedish", tr: "Turkish", uk: "Ukrainian", vi: "Vietnamese",
};
const PLACES: Readonly<Record<string, string>> = {
  AT: "Austria", AU: "Australia", BE: "Belgium", BR: "Brazil", CA: "Canada", CH: "Switzerland", DE: "Germany", ES: "Spain", FR: "France", GB: "UK", IE: "Ireland", IN: "India", MX: "Mexico", NZ: "New Zealand", PT: "Portugal", US: "US", ZA: "South Africa",
};
/** What to call a language: "English (US)". One it has no name for is its tag. */
export function languageName(tag: string): string {
  const [language, place, ...rest] = tag.split("-");
  const name = NAMES[language!];
  if (!name || rest.length > 0) return tag;
  return place === undefined ? name : `${name} (${PLACES[place] ?? place})`;
}
