// Text that goes on several lines in its cell. An app can't measure text, so this goes by
// how wide each letter is in the widest of the fonts there are. What's broken here is the
// same on the screen and on paper, and how tall it makes a row is known before it's drawn.

/** How wide each character from a space to `~` is at 13 px, in tenths of a pixel. */
const WIDTHS = [
  37, 37, 61, 82, 83, 128, 84, 39, 48, 48, 67, 86, 37, 60, 37, 47, 83, 53, 79, 80, 84, 78, 81, 74, 82, 81, 37, 39, 86, 86, 86, 76, 134, 90, 86, 95, 94, 78, 77, 97, 97, 35, 76, 87, 74, 117, 98, 99, 83,
  99, 84, 83, 84, 97, 90, 128, 89, 88, 82, 47, 47, 47, 81, 81, 42, 75, 84, 78, 84, 78, 58, 84, 80, 31, 31, 71, 31, 114, 80, 81, 84, 84, 49, 69, 60, 79, 73, 106, 77, 79, 72, 55, 43, 55, 86,
];
/** Letters of other alphabets with accents are about this wide, and all after them, such as
 * Chinese and emoji, as wide as a line is tall. */
const ACCENTED = 95;
const WIDE = 150;
const BOLD = 1.08;
/** The most lines of a cell that show. */
export const MOST_LINES = 20;

/** How wide `ch` is at 13 px, in tenths of a pixel. */
export const widthOf = (ch: string): number => {
  const code = ch.codePointAt(0)!;
  return code < 32 ? 0 : (WIDTHS[code - 32] ?? (code < 0x1100 || (code >= 0x1e00 && code < 0x2190) ? ACCENTED : WIDE));
};

/** `text` in lines no wider than `room`, broken between words, or in one that's too long. */
export function wrapped(text: string, room: number, bold = false): string[] {
  const most = (Math.max(1, room) * 10) / (bold ? BOLD : 1);
  const out: string[] = [];
  for (const part of text.split(/\r\n|\r|\n/)) {
    let [line, width] = ["", 0];
    for (const word of part.match(/\s+|[^\s-]+-*|-+/g) ?? []) {
      const wide = [...word].reduce((sum, ch) => sum + widthOf(ch), 0);
      if (width + wide <= most) {
        line += word;
        width += wide;
        continue;
      }
      // Spaces at the end of a line may hang past it.
      if (/^\s/.test(word)) {
        if (line) out.push(line);
        [line, width] = ["", 0];
        if (out.length >= MOST_LINES) return out;
        continue;
      }
      if (line.trim()) out.push(line.trimEnd());
      [line, width] = ["", 0];
      for (const ch of word) {
        if (line && width + widthOf(ch) > most) {
          out.push(line);
          [line, width] = ["", 0];
        }
        line += ch;
        width += widthOf(ch);
        if (out.length >= MOST_LINES) return out.slice(0, MOST_LINES);
      }
    }
    out.push(line.trimEnd());
    if (out.length >= MOST_LINES) return out.slice(0, MOST_LINES);
  }
  return out;
}
