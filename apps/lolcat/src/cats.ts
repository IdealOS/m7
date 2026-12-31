// The cats the app comes with.

import { asset } from "moxonkit";
import type { Picture } from "../../../sdk/src/picture.ts";

const WIDE = { w: 1280, h: 960 };
const TALL = { w: 960, h: 1280 };

const cat = (file: string, name: string, size: { w: number; h: number }) => ({ name, picture: (): Picture => ({ blob: asset(`${file}.jpg`), ...size, turn: 0 }) });
export type Cat = ReturnType<typeof cat>;

export const CATS: readonly { name: string; cats: readonly Cat[] }[] = [
  {
    name: "Lucky",
    cats: [
      cat("lucky-sad", "Lucky, sad", TALL),
      cat("lucky-stern", "Lucky, stern", TALL),
      cat("lucky-adorable", "Lucky, adorable", WIDE),
      cat("lucky-closeup", "Lucky, close up", TALL),
      cat("lucky-frootloops", "Lucky and Froot Loops", WIDE),
      cat("lucky-n-gin", "Lucky and Gin", TALL),
    ],
  },
  {
    name: "Sprigy",
    cats: [
      cat("sprigy-guitar", "Sprigy and a guitar", WIDE),
      cat("sprigy-sink-above", "Sprigy in the sink, from above", WIDE),
      cat("sprigy-sink-front", "Sprigy in the sink", WIDE),
      cat("sprigy-snow", "Sprigy in the snow", TALL),
      cat("sprigy-yell", "Sprigy, yelling", TALL),
      cat("sprigy-stretch", "Sprigy, stretching", WIDE),
    ],
  },
];
