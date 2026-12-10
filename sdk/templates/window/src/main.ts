// {{NAME}}: a window with a count and a button. The label's text is a function
// of the signal, so it follows the count; the compositor draws and runs the
// button, and the app hears the click.

import { button, label, openWindow, signal, vstack } from "@idealos/sdk";
import style from "./style.css";

const [count, setCount] = signal(0);

await openWindow(
  { title: "{{NAME}}", width: 320, height: 160, style, menu: ["Reset"], onMenu: () => setCount(0) },
  () =>
    vstack(
      { padding: 20, gap: 14 },
      label({ text: () => `Clicked ${count()} times`, size: 20, weight: "bold" }),
      button({ label: "Click me", class: "primary", onClick: () => setCount((n) => n + 1) }),
    ),
);
