// vstack: Children in a column, with `gap`, `padding`, `align` and `justify`.
import { button, label, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16, gap: 8, align: "start" },
    label({ text: "Middlemarch", weight: "bold" }),
    label({ text: "George Eliot", color: "$muted" }),
    button({ label: "Open" }));
