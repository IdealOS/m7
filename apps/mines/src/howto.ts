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
  "In Night Garden the cells hide creatures, from an aphid (1) to a badger (8), and a number adds up the levels of those round it. Open a cell to send its creature home. One at or below your own level goes for nothing; a bigger one costs as many hearts as its level. Each gives its level in experience, and a new level brings hearts back. Win by sending everyone home before your hearts run out.",
  "The daily puzzle is one board a day, the same on every device, begun from the outlined cell. Your first finished try sets the day's result; more tries are practice. Solve it day after day, without help, for a run: a day missed or lost ends it.",
];

/** Playing in this app, with the mouse and with the keys. */
export const CONTROLS: readonly string[] = [
  "Click a cell to open it. Right-click one (or Control-click on a Mac) to put a flag on it or take it off.",
  "On a multi-mine board, flag a cell again for a second flag, and a third, and once more to clear it.",
  "In Night Garden, a right-click marks the level you think a cell holds, one more each time. You can still open a cell marked at or below your level. Drink Tea (or T) spends a flask you've found to get back 3 hearts.",
  "Hint (or H) outlines a cell you could work out: green is safe to open, red is a mine.",
  "Click a number that has all its mines flagged (as many flags as mines) to open the rest of the cells round it at once. If a flag is wrong, that can open a mine.",
  "The face starts another game of the same size; New Game lets you choose the size, and whether boards may need a guess.",
  "Undo takes back a move, even the one that lost. A game won after taking back an opening, or with a hint, counts as won with help: not for your best time or your run of wins. Turn Off Undo, in the window's menu, takes the temptation away.",
  "Drag a wrap-around board to move it round, so any cell can be in the middle. The arrow keys move it too, when the outline goes past an edge.",
  "Keys: the arrows move the outline from cell to cell, Space opens the cell in it, F flags it, and Enter or Space on a number opens the rest round it. On a hexagonal board, up and down zigzag between the rows. N starts another game, Command-Z undoes and Shift-Command-Z redoes.",
];
