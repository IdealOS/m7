// path: A vector shape from SVG path data, filled or stroked, sharp at any size.
import { hstack, path } from "@idealos/sdk";

const HEART = "M12 21s-7-4.4-9.5-9C1 8.5 3 5 6.5 5c2 0 3.5 1.2 5.5 3.5C14 6.2 15.5 5 17.5 5 21 5 23 8.5 21.5 12 19 16.6 12 21 12 21z";

export default () =>
  hstack({ padding: 16, gap: 16 },
    path({ d: HEART, view_box: [0, 0, 24, 24], w: 64, h: 64, fill: "$danger" }),
    path({ d: HEART, view_box: [0, 0, 24, 24], w: 64, h: 64, fill: "transparent", stroke: "$accent", stroke_width: 1.5 }));
