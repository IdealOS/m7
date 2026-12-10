// button: A push button, with a label, an icon, or both. `class: "primary"` marks the main action.
import { button, hstack } from "@idealos/sdk";

export default () =>
  hstack({ padding: 16, gap: 8 },
    button({ label: "Cancel", onClick: () => console.log("cancelled") }),
    button({ label: "Save", class: "primary", onClick: () => console.log("saved") }),
    button({ label: "Share", icon: "share" }),
    button({ icon: "trash-2" }));
