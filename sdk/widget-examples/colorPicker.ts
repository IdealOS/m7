// colorPicker: A ready-made dialog for choosing a colour. Put its node last in the window.
import { button, colorPicker, signal, vstack } from "@idealos/sdk";

export const height = 380;

export default () => {
  const [colour, setColour] = signal("#3b82f6");
  const picker = colorPicker();
  picker.open(colour(), setColour);
  return vstack({ padding: 16, grow: 1 },
    button({ label: () => colour(), onClick: () => picker.open(colour(), setColour) }),
    picker.node);
};
