// graph: A bar graph of recent values, each 0 to 1, newest on the right.
import { graph, vstack } from "@idealos/sdk";

const LOAD = [0.12, 0.3, 0.22, 0.45, 0.38, 0.6, 0.52, 0.7, 0.41, 0.55, 0.66, 0.8, 0.58, 0.47, 0.62];

export default () =>
  vstack({ padding: 16 },
    graph({ values: LOAD, count: 20, h: 80, color: "$accent" }));
