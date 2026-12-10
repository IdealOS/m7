// datePicker: A ready-made dialog for choosing a day. Put its node last in the window.
import { button, datePicker, signal, vstack } from "@idealos/sdk";

export const height = 440;

export default () => {
  const [day, setDay] = signal("2026-12-10");
  const picker = datePicker({ title: "Due date", today: () => new Date(2026, 11, 10) });
  picker.open(day(), setDay);
  return vstack({ padding: 16, grow: 1 },
    button({ icon: "calendar", label: () => day(), onClick: () => picker.open(day(), setDay) }),
    picker.node);
};
