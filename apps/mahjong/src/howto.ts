// How to play: the game's rules, then how tiles are taken in this app.

export const RULES: readonly string[] = [
  "Clear the table by taking away the tiles in matching pairs.",
  "A tile can be taken only when it's free: no tile lies on it, even partly, and its left or right side is open, with no tile of its own layer against it there. Tiles that are hidden or held in on both sides have to wait.",
  "Two tiles match when they're the same: the same number of the same suit (dots, bamboo or characters), the same wind or the same dragon. Any flower matches any other flower, and any season any other season.",
  "Every deal can be cleared, but not every way of playing it clears it: a pair taken too soon can leave a tile's match under it. Look for pairs that free the most tiles, and take the last tiles of a kind together.",
  "If no pair is free, Shuffle moves the tiles left to new places, so that they can be cleared again.",
];

/** Playing in this app, with the mouse and with the keys. */
export const CONTROLS: readonly string[] = [
  "Click a free tile to pick it, then click its match to take both. Or drag a tile onto its match.",
  "Hint shows a pair worth taking. Undo and Redo take pairs back and make them again; Restart begins the same deal again. New Game lets you choose a layout, and deals it.",
  "Keys: the arrows move the white outline from free tile to free tile, Space or Enter picks the tile in it, Escape puts it back, H shows a hint, S shuffles, Command-Z undoes and Shift-Command-Z redoes.",
];
