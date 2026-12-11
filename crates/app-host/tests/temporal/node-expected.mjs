// Writes what Node (V8's Temporal) gives for cases.js, the reference
// tests/temporal.rs compares app-host with:
//   node tests/temporal/node-expected.mjs > tests/temporal/expected.json
import { readFileSync } from "node:fs";
const src = readFileSync(new URL("./cases.js", import.meta.url), "utf8");
const temporalCases = new Function(`${src}; return temporalCases;`)();
console.log(JSON.stringify(temporalCases(), null, 2));
