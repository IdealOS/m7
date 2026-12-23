// How to play: the game's rules, then how it's played in this app.

export const RULES: readonly string[] = [
  "Some of the cells hide mines. Open every cell that doesn't to win; open a mine and the game is lost.",
  "An opened cell shows how many mines are in the cells round it. One with none is blank, and opens the cells round it too.",
  "The first cell you open is always safe, and so are the ones round it.",
  "Work out where the mines are from the numbers, and put a flag on them so you don't open them. A 1 with a single closed cell beside it has its mine there. A number with all its mines flagged has only safe cells left round it.",
  "With No guessing on, every board can be cleared by logic from your first click: you never have to guess. (A custom board packed with mines may not allow it; the bar says so when a board may need a guess.)",
  "On a hexagonal board each cell has six cells round it instead of eight. The rest is the same.",
  "A wrap-around board has no edges: a number at one side also counts mines at the other. The faded strip round the board shows the cells that come next.",
  "On a multi-mine board a cell can hold two or three mines, and the numbers count every one. The mines left to find count them too, not the cells.",
  "On a liar board, one number in each outlined block of 4 by 4 cells is a lie: one more than the mines round it, or one less. Blank cells are always true. A block with no numbers has no lie. When the game is over the liars are shown, each with the true number in its corner. These boards may need a guess, and there's no hint.",
  "The daily puzzle is one board a day, the same on every device, begun from the outlined cell. Your first finished try sets the day's result; more tries are practice. Solve it day after day, without help, for a run: a day missed or lost ends it.",
];

/** Playing in this app, with the mouse and with the keys. */
export const CONTROLS: readonly string[] = [
  "Click a cell to open it. Right-click one (or Control-click on a Mac) to put a flag on it or take it off.",
  "On a multi-mine board, flag a cell again for a second flag, and a third, and once more to clear it.",
  "On a liar board, right-click a number to mark it as a suspect. Clicking a number still opens the rest round it when it has that many flags, so be sure it's telling the truth.",
  "Hint (or H) outlines a cell you could work out: green is safe to open, red is a mine.",
  "Click a number that has all its mines flagged (as many flags as mines) to open the rest of the cells round it at once. If a flag is wrong, that can open a mine.",
  "The face starts another game of the same size; New Game lets you choose the size, and whether boards may need a guess.",
  "Undo takes back a move, even the one that lost. A game won after taking back an opening, or with a hint, counts as won with help: not for your best time or your run of wins. Turn Off Undo, in the window's menu, takes the temptation away.",
  "Drag a wrap-around board to move it round, so any cell can be in the middle. The arrow keys move it too, when the outline goes past an edge.",
  "Keys: the arrows move the outline from cell to cell, Space opens the cell in it, F flags it, and Enter or Space on a number opens the rest round it. On a hexagonal board, up and down zigzag between the rows. N starts another game, Command-Z undoes and Shift-Command-Z redoes.",
];

/** Night Garden, which has rules of its own. */
export const GARDEN: readonly string[] = [
  "The garden is overrun, and you're out with a lantern to send everyone home. Its cells hide creatures of eight levels, from aphids (1) to one badger (8), and an opened cell shows the levels of the creatures round it, added up. A 5 may be a toad, or an ant and a snail.",
  "Open a cell to send its creature home. One at or below your own level goes for nothing. A bigger one goes too, but the fright costs you as many hearts as its level. The cell of a creature that has left shows its number as well, in the corner.",
  "Each creature gives its level in experience. A new level makes room for one more heart and brings two back, and more of the garden can be opened for nothing.",
  "Four cells hide a flask of tea, which goes in your bag. Drink Tea (or T) gives back three hearts, whenever you like. Tea adds nothing to the numbers.",
  "Send everyone home to win. Run out of hearts, and the night is lost.",
  "Right-click a cell (or Control-click on a Mac) to mark what you think it holds. With the arrow keys, 1 to 8 mark the cell in the outline, 0 clears it, and F shows the choice. A cell marked above your level can't be opened by mistake.",
  "Click a number when your marks and the creatures already met round it add up to it, to open the rest of the cells there. If a mark is wrong, that can cost you hearts.",
  "Hint (or H) outlines a cell that's certain to cost you nothing at your level. There isn't always one: a careful player still has to take a small fright now and then, best early on when small creatures are about.",
];
