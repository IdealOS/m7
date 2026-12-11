// timePicker: A ready-made dialog for choosing a time of day. Put its node last in the window.
import { button, signal, timePicker, vstack } from "@idealos/sdk";

export const height = 300;

export default () => {
  const [time, setTime] = signal("09:30");
  const picker = timePicker({ title: "Starts", step: 15 });
  picker.open(time(), setTime);
  return vstack({ padding: 16, grow: 1 },
    button({ icon: "clock", label: () => time(), onClick: () => picker.open(time(), setTime) }),
    picker.node);
};
