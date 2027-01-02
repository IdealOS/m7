// What the "Delete permanently" dialog says.

import assert from "node:assert/strict";
import { test } from "node:test";

import { eraseText } from "../src/erase.ts";

test("it says what goes, that it can't be undone, and what it frees once known", () => {
  const songs = "The songs and their files are";
  assert.equal(eraseText(songs, null), "The songs and their files are deleted from this device and its restore points. This can’t be undone.");
  assert.match(eraseText(songs, 84_200_000), /^The songs and .* This can’t be undone\. It frees 84 MB\.$/);
  assert.match(eraseText("The video and its file are", 7_400_000), /^The video and its file are .* It frees 7\.4 MB\.$/);
  assert.match(eraseText(songs, 0), /It frees no space: something else uses the files too\.$/);
});

test("for what syncs, it says it goes from the other devices too", () => {
  assert.equal(
    eraseText("The video and its file are", 7_400_000, true),
    "The video and its file are deleted from this device now, and from each of your other devices the next time it syncs. " +
      "You can’t undo this on any of them. The sync server removes its encrypted copy of the files after 30 days. Backups you already have on a drive keep theirs. It frees 7.4 MB on this device.",
  );
});
