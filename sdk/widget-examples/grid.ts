// grid: Children in equal columns, filling row by row.
import { grid, label, rect, vstack } from "@idealos/sdk";

const COLOURS = ["#ef4444", "#f59e0b", "#10b981", "#3b82f6", "#8b5cf6", "#ec4899"];

export default () =>
  grid({ columns: 3, padding: 16, gap: 10 },
    ...COLOURS.map((c) => vstack({ gap: 4, align: "center" }, rect({ w: 64, h: 40, color: c, radius: 6 }), label({ text: c, size: 12, color: "$muted" }))));
