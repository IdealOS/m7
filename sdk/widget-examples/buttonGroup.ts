// buttonGroup: Buttons joined in a row, as a segmented control, with one outline round them all.
import { buttonGroup, signal, vstack } from "@idealos/sdk";

export default () => {
  const [view, setView] = signal("Week");
  const pick = (label: string) => ({ label, onClick: () => setView(label), class: () => (view() === label ? "primary" : "") });
  return vstack({ padding: 16, gap: 12 },
    buttonGroup({}, pick("Day"), pick("Week"), pick("Month")),
    buttonGroup({}, { icon: "align-left" }, { icon: "align-center" }, { icon: "align-right" }));
};
