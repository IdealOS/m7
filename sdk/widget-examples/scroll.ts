// scroll: A column that scrolls when its content is taller than its box.
import { label, scroll } from "@idealos/sdk";

export default () =>
  scroll({ padding: 12, gap: 6, h: 120 },
    ...Array.from({ length: 20 }, (_, i) => label({ text: `Chapter ${i + 1}` })));
