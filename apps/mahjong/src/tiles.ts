// The tiles: a set of 144, in 42 kinds. Three suits of nine (dots, bamboo and
// characters), four of each; the four winds and three dragons, four of each;
// and one each of four flowers and four seasons. Two tiles match when they're
// the same kind, or both flowers, or both seasons. Each kind is drawn once, as
// one of the app's images (tools/draw-tiles.ts), which every tile of it shows.

export type Suit = "dots" | "bamboo" | "chars";
export const SUITS: readonly Suit[] = ["dots", "bamboo", "chars"];
export const WINDS = ["east", "south", "west", "north"] as const;
export const DRAGONS = ["red", "green", "white"] as const;
export const FLOWERS = ["flower1", "flower2", "flower3", "flower4"] as const;
export const SEASONS = ["season1", "season2", "season3", "season4"] as const;

/** A kind of tile: `dots3`, `east`, `red`, `flower2`. */
export type Kind = string;

const NUMBERED: Kind[] = SUITS.flatMap((s) => Array.from({ length: 9 }, (_, i) => `${s}${i + 1}`));

/** The kinds there are four of. */
export const FOURS: readonly Kind[] = [...NUMBERED, ...WINDS, ...DRAGONS];
/** Every kind, in the order the images are listed. */
export const KINDS: readonly Kind[] = [...FOURS, ...FLOWERS, ...SEASONS];

/** What a tile matches by: its kind, or "flower" or "season" for those. */
export function family(kind: Kind): string {
  if (kind.startsWith("flower")) return "flower";
  if (kind.startsWith("season")) return "season";
  return kind;
}

export function matches(a: Kind, b: Kind): boolean {
  return family(a) === family(b);
}

/** The image a kind of tile shows. */
export const tileFile = (kind: Kind): string => `${kind}.png`;

/** The full set of 144 as 72 matching pairs: two pairs of each kind there are
 * four of, and the flowers and the seasons two by two. */
export function pairs(): [Kind, Kind][] {
  const out: [Kind, Kind][] = [];
  for (const k of FOURS) out.push([k, k], [k, k]);
  out.push([FLOWERS[0], FLOWERS[1]], [FLOWERS[2], FLOWERS[3]], [SEASONS[0], SEASONS[1]], [SEASONS[2], SEASONS[3]]);
  return out;
}

/** What a kind is called, for the screen reader and the hint line: "3 of Dots". */
export function kindName(kind: Kind): string {
  for (const s of SUITS) {
    if (kind.startsWith(s)) {
      const suit = s === "chars" ? "Characters" : s === "dots" ? "Dots" : "Bamboo";
      return `${kind.slice(s.length)} of ${suit}`;
    }
  }
  const n = kind.slice(-1);
  if (kind.startsWith("flower")) return `Flower ${n}`;
  if (kind.startsWith("season")) return `Season ${n}`;
  if ((DRAGONS as readonly string[]).includes(kind)) return `${kind[0].toUpperCase()}${kind.slice(1)} Dragon`;
  return `${kind[0].toUpperCase()}${kind.slice(1)} Wind`;
}

/** A pseudo-random generator from `seed`: numbers in [0, 1), the same for the same seed. */
export function random(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    // mulberry32
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/** `items` in a random order from `next`. */
export function shuffled<T>(items: readonly T[], next: () => number): T[] {
  const out = [...items];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(next() * (i + 1));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
}
