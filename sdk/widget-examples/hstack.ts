// hstack: Children in a row. `grow` gives a child the space left over.
import { button, hstack, label } from "@idealos/sdk";

export default () =>
  hstack({ padding: 16, gap: 8, align: "center" },
    label({ text: "Dune", grow: 1 }),
    button({ label: "Edit" }),
    button({ icon: "trash-2" }));
