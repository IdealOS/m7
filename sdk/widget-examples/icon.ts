// icon: A Lucide icon (lucide.dev), by name, drawn like a character of text.
import { hstack, icon } from "@idealos/sdk";

export default () =>
  hstack({ padding: 16, gap: 16, align: "center" },
    icon({ name: "book-open", size: 24 }),
    icon({ name: "star", size: 24, color: "$accent" }),
    icon({ name: "heart", size: 24, color: "$danger" }),
    icon({ name: "music", size: 24, color: "$muted" }));
