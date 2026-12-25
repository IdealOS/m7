// textField: One line of text. `secret` hides it, for a password; `scrub` makes it a number to drag. A double click selects a word, and a triple click all of it.
import { label, signal, textField, vstack } from "@idealos/sdk";

export default () => {
  const [name, setName] = signal("Ada");
  const [size, setSize] = signal("12px");
  return vstack({ padding: 16, gap: 8 },
    textField({ value: name, placeholder: "Your name", onChange: setName, onSubmit: (v) => console.log("hello", v) }),
    textField({ placeholder: "Password", secret: true }),
    textField({ value: size, scrub: { min: 8, max: 72 }, onScrub: setSize, onSubmit: setSize }),
    label({ text: () => `Hello, ${name() || "stranger"}`, color: "$muted" }));
};
