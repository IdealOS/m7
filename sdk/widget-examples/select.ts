// select: A button that opens a menu of options and keeps the one chosen.
import { hstack, label, select, signal } from "@idealos/sdk";

export default () => {
  const [sort, setSort] = signal("Title");
  return hstack({ padding: 16, gap: 10, align: "center" },
    label({ text: "Sort by" }),
    select({ options: ["Title", "Author", "Date added"], value: sort, onChange: setSort }));
};
