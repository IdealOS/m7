// dialog: A panel over its window, which takes all the window's input while it shows.
import { button, dialog, hstack, label, signal, vstack } from "@idealos/sdk";

export const height = 200;

export default () => {
  const [asking, setAsking] = signal(true);
  return vstack({ padding: 16, grow: 1 },
    button({ label: "Delete…", onClick: () => setAsking(true) }),
    dialog({ hidden: () => !asking(), padding: 16, gap: 12, onCancel: () => setAsking(false) },
      label({ text: "Delete this book?", weight: "bold" }),
      label({ text: "You can undo this from the Edit menu.", color: "$muted" }),
      hstack({ gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setAsking(false) }),
        button({ label: "Delete", class: "primary", onClick: () => setAsking(false) }))));
};
