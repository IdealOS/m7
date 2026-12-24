// Sample documents for the window run alone in a browser (`npm run dev`), so
// there's something to look at without the app's database.

import { addDays, dayOf } from "../../../apps/todo/src/todo.ts";
import type { Doc } from "./sdk-types.ts";

export function sampleDocs(now: number): Doc[] {
  const today = dayOf(now);
  let n = 0;
  const doc = (type: string, data: Record<string, unknown>): Doc => ({
    id: `0193a0a0-0000-7000-9000-${String(++n).padStart(12, "0")}`,
    type,
    created: now,
    updated: now,
    data,
  });
  const HOUR = 3_600_000;
  const note = (title: string, body: string, hoursAgo: number): Doc => {
    const at = now - hoursAgo * HOUR;
    return { ...doc("TextDocument", { title, body, format: "plain", tags: [] }), created: at, updated: at };
  };
  const home = doc("Area", { title: "Home", order: 1 });
  const garden = doc("Project", { title: "Spring garden", notes: "", area: { $link: home.id }, order: 1 });
  const todo = (title: string, more: Record<string, unknown>) =>
    doc("Todo", { title, notes: "", checklist: [], tags: [], start: "anytime", order: ++n, ...more });
  return [
    home,
    garden,
    todo("Call the plumber about the kitchen sink", { start: "inbox", tags: ["home"] }),
    todo("Renew passport", { start: "inbox", deadline: addDays(today, 9) }),
    todo("Book flights for the holidays", { when: today, tags: ["travel"] }),
    todo("Water the plants", { when: today }),
    todo("Order seeds", { project: { $link: garden.id }, when: today }),
    todo("Plan the raised beds", {
      project: { $link: garden.id },
      checklist: [
        { id: "a", text: "Measure", done: true },
        { id: "b", text: "Buy lumber", done: false },
      ],
    }),
    todo("Dentist appointment", { when: addDays(today, 3) }),
    note(
      "Packing for the coast 🌊",
      `Three nights, so one bag each.

- Rain jackets, even if it looks dry
- 🧦 wool socks
- The good thermos
- Tide table (low tide Saturday is 9:40)

Ask Sam whether the cabin has a kettle.

Stop for smoked fish on the way back. The place by the bridge closes at four.`,
      0,
    ),
    note("Raised beds", "Two beds, 4 by 8 feet, a foot deep.\n\nCedar boards, and a cubic yard and a half of soil.", 5),
    note("Bread, second try", "Less water this time: 340 g for 500 g of flour.\nProof overnight in the fridge.", 26),
    note("Book club questions", "Why does she go back to the house?\nIs the narrator telling the truth?", 74),
    note("Wi-Fi at the cabin", "On the card by the door.", 200),
  ];
}
