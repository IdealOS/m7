// progressBar: How far something has got, from a service's progress or a total of your own.
import { progressBar, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16, gap: 14 },
    progressBar({ value: { done: 1_200_000, total: 4_500_000, unit: "bytes" }, text: true }),
    progressBar({ value: { done: 12, total: 40, unit: "items" }, noun: "files", text: true }),
    progressBar({ value: { done: 3_000_000, unit: "bytes" }, text: true }));
