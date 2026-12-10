// table: A virtual list with column headers the user can resize and click to sort.
import { hstack, label, nextSort, signal, table, type Sort } from "@idealos/sdk";

const BOOKS = [
  { title: "Middlemarch", author: "George Eliot", year: 1871 },
  { title: "Dune", author: "Frank Herbert", year: 1965 },
  { title: "Beloved", author: "Toni Morrison", year: 1987 },
  { title: "Emma", author: "Jane Austen", year: 1815 },
];

export default () => {
  const [sort, setSort] = signal<Sort | undefined>({ key: "year", dir: "asc" });
  const rows = () => [...BOOKS].sort((a, b) => (a.year - b.year) * (sort()?.dir === "desc" ? -1 : 1));
  return table(
    {
      columns: [
        { key: "title", title: "Title", width: 140, grow: 1 },
        { key: "author", title: "Author", width: 140 },
        { key: "year", title: "Year", width: 60, align: "right", sortable: true },
      ],
      sort,
      onSort: (key) => setSort(nextSort(sort(), key)),
      count: BOOKS.length,
      rowHeight: 26,
      striped: true,
      h: 140,
    },
    (i) => hstack({},
      label({ text: () => rows()[i]?.title ?? "", truncate: true }),
      label({ text: () => rows()[i]?.author ?? "", truncate: true }),
      label({ text: () => String(rows()[i]?.year ?? ""), align: "right" })),
  );
};
