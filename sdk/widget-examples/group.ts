// group: Children placed by their own x and y, later ones on top, which can be turned and scaled together.
import { group, label, rect } from "@idealos/sdk";

export default () =>
  group({ w: 300, h: 140 },
    rect({ x: 20, y: 20, w: 120, h: 80, color: "#93c5fd", radius: 8 }),
    rect({ x: 70, y: 45, w: 120, h: 80, color: "#fca5a5", radius: 8 }),
    group({ x: 200, y: 30, w: 80, h: 80, rotate: 20 },
      rect({ w: 80, h: 80, color: "$accent", radius: 8 }),
      label({ x: 0, y: 30, w: 80, h: 20, text: "Turned", align: "center", color: "#ffffff" })));
