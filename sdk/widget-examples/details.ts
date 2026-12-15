// details: A section that opens and closes under its summary; those with the same `name` open one at a time.
import { details, label, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16, gap: 8 },
    details({ summary: "Ingredients", name: "recipe", open: true, padding: [4, 0, 4, 22], gap: 4 },
      label({ text: "Flour, butter, two eggs" }),
      label({ text: "A pinch of salt", color: "$muted" })),
    details({ summary: "Method", name: "recipe", padding: [4, 0, 4, 22] },
      label({ text: "Rub the butter into the flour." })));
