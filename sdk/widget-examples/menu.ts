// menu: A button that opens a menu of actions. Unlike a select, it keeps no value.
import { hstack, menu } from "@idealos/sdk";

export default () =>
  hstack({ padding: 16, gap: 10 },
    menu({ label: "Book", options: ["Mark as read", "Rename…", "Delete"], onChoose: (item) => console.log(item) }),
    menu({ icon: "ellipsis", options: ["Share", "Export"] }));
