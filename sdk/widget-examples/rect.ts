// rect: A filled box, for colour and decoration: a solid colour, a gradient, a border.
import { hstack, rect } from "@idealos/sdk";

export default () =>
  hstack({ padding: 16, gap: 12 },
    rect({ w: 64, h: 64, color: "$accent", radius: 8 }),
    rect({ w: 64, h: 64, color: "#f59e0b", gradient: "#dc2626", radius: 32 }),
    rect({ w: 64, h: 64, color: "transparent", border_color: "$border", border_width: 2, radius: 8 }));
