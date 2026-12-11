// virtualList: A long list that makes nodes only for the rows on screen, with selection by mouse and keyboard.
import { hstack, label, signal, virtualList } from "@idealos/sdk";

const BOOKS = ["Middlemarch", "Dune", "Beloved", "Ulysses", "Emma", "Persuasion", "Rebecca", "Possession"];

export default () => {
  const [selected, setSelected] = signal<readonly number[]>([1]);
  return virtualList(
    { count: BOOKS.length, rowHeight: 28, selectable: "single", selected, onSelectionChange: setSelected, h: 150 },
    (row) => hstack({ padding: [0, 12], align: "center" }, label({ text: BOOKS[row] ?? "" })),
  );
};
