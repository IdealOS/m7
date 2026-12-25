// toolbar: A row of controls on a bar, for the top of a window.
import { button, hstack, label, textField, toolbar, vstack } from "@idealos/sdk";

export default () =>
  vstack({},
    toolbar({ padding: 8, gap: 8 },
      button({ icon: "plus" }),
      textField({ search: true, placeholder: "Search", grow: 1 }),
      button({ icon: "settings" })),
    hstack({ padding: 16 }, label({ text: "The rest of the window", color: "$muted" })));
