// split: Two panes with a divider the user can drag.
import { label, split, vstack } from "@idealos/sdk";

export default () =>
  split({ ratio: 0.35, h: 140, onChange: (r) => console.log("ratio", r) },
    vstack({ padding: 12, gap: 6, class: "sidebar" }, label({ text: "Library", weight: "bold" }), label({ text: "To read" }), label({ text: "Read" })),
    vstack({ padding: 12 }, label({ text: "Pick a list on the left." })));
