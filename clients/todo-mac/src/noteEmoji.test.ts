import { expect, it } from "vitest";
import { emojiMatching } from "./noteEmoji.ts";

it("lists the names that start with what's typed first, each emoji once", () => {
  expect(emojiMatching("tad")[0]).toEqual(["tada", "🎉"]);
  expect(emojiMatching("s", 3)[0]).toEqual(["smile", "😄"]);
  const hearts = emojiMatching("heart");
  expect(hearts[0][0]).toBe("heart");
  expect(new Set(hearts.map((h) => h[1])).size).toBe(8);
  expect(emojiMatching("qqq")).toEqual([]);
});
