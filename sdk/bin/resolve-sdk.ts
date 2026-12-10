// Loaded with `node --import` by `idealos check`, so an app's tests can import
// `@idealos/sdk` (signals, helpers, types) as the bundler does: from this SDK's
// source, with no node_modules. Anything that reaches the bus still needs
// app-host, or a stand-in on globalThis.__idealos (see docs/sdk/testing.md).

import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const INDEX = pathToFileURL(join(dirname(fileURLToPath(import.meta.url)), "..", "src", "index.ts")).href;

registerHooks({
  resolve(specifier, context, nextResolve) {
    return nextResolve(specifier === "@idealos/sdk" ? INDEX : specifier, context);
  },
});
