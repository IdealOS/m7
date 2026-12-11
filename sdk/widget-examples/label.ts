// label: Text in one style, or rich text in several (`runs`).
import { label, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16, gap: 8 },
    label({ text: "Reading List", size: 20, weight: "bold" }),
    label({ text: "Three books to read this winter", color: "$muted" }),
    label({ runs: [{ text: "Rich text " }, { text: "in runs", weight: "bold", color: "$accent" }, { text: " that wrap together." }] }),
    label({ text: "A long title that doesn't fit is cut short with an ellipsis", truncate: true, w: 260 }));
