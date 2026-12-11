// progress: A bare progress bar, drawn by the compositor and themed by style sheets.
import { progress, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16, gap: 14 },
    progress({ value: 0.25 }),
    progress({ value: 0.7, h: 10 }),
    // No value: there's no telling how far, so it shows a soft stripe.
    progress({ value: null }));
