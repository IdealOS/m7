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
  ];
}
