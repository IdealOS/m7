// textField: One line of text. `secret` hides it, for a password.
import { label, signal, textField, vstack } from "@idealos/sdk";

export default () => {
  const [name, setName] = signal("Ada");
  return vstack({ padding: 16, gap: 8 },
    textField({ value: name, placeholder: "Your name", onChange: setName, onSubmit: (v) => console.log("hello", v) }),
    textField({ placeholder: "Password", secret: true }),
    label({ text: () => `Hello, ${name() || "stranger"}`, color: "$muted" }));
};
