// toggle: A switch for a setting that takes effect at once.
import { toggle, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16, gap: 10 },
    toggle({ label: "Wi-Fi", checked: true, onChange: (on) => console.log("Wi-Fi", on) }),
    toggle({ label: "Bluetooth", checked: false }));
