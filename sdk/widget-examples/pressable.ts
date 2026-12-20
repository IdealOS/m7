// pressable: A card that's one control: click it, or Tab to it and press Enter or Space.
import { label, pressable, signal, vstack } from "@idealos/sdk";

export default () => {
  const [opened, setOpened] = signal("Nothing opened yet");
  const card = (title: string, detail: string) =>
    pressable(
      { label: `${title}, ${detail}`, onClick: () => setOpened(`Opened ${title}`), padding: 12, gap: 4, w: 200 },
      label({ text: title, weight: "bold" }),
      label({ text: detail, size: 12, color: "$muted" }),
    );
  return vstack({ padding: 16, gap: 12 },
    card("Lisbon trip", "Dec 4 – 6"),
    card("Design review", "Tue 3:00 PM"),
    label({ text: opened, color: "$muted" }));
};
