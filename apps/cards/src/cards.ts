// Playing cards: suits, ranks, decks, and a seeded shuffle, so a game number
// always deals the same cards.

export type Suit = "S" | "H" | "D" | "C";
export const SUITS: readonly Suit[] = ["S", "H", "D", "C"];

/** 1 (ace) to 13 (king). */
export type Rank = number;

export interface Card {
  /** Unique within a deal, also across the two decks Spider uses: "AS", "AS2". */
  readonly id: string;
  readonly suit: Suit;
  readonly rank: Rank;
}

const RANK_NAMES = ["", "A", "2", "3", "4", "5", "6", "7", "8", "9", "10", "J", "Q", "K"];

export function rankName(rank: Rank): string {
  return RANK_NAMES[rank];
}

export function isRed(suit: Suit): boolean {
  return suit === "H" || suit === "D";
}

/** The image file of a card's face (in assets/): "AS.png". */
export function faceFile(card: Card): string {
  return `${rankName(card.rank)}${card.suit}.png`;
}

/** The image every face-down card shows. */
export const BACK_FILE = "back.png";

/** A deck of `suits` (each a full 13), with ids marked by `copy` past the first. */
export function deck(suits: readonly Suit[] = SUITS, copy = 1): Card[] {
  const out: Card[] = [];
  for (const suit of suits) {
    for (let rank = 1; rank <= 13; rank++) {
      out.push({ id: `${rankName(rank)}${suit}${copy > 1 ? copy : ""}`, suit, rank });
    }
  }
  return out;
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

/** `cards` shuffled (Fisher-Yates) by the generator seeded with `seed`. */
export function shuffle<T>(cards: readonly T[], seed: number): T[] {
  const next = random(seed);
  const out = [...cards];
  for (let i = out.length - 1; i > 0; i--) {
    const j = Math.floor(next() * (i + 1));
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out;
}
