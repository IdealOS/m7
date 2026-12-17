# Loading apps from their sources

Apps run from their TypeScript. `tools/build-app.ts` packs an app's files and
the SDK's, as written, into `dist/sources.json`; `app-host` gives QuickJS each
one as a module when an import reaches it, with its types blanked out in place
by SWC's strip-only mode (`crates/app-host/src/modules.rs`). Lines and columns
stay where they were, so stack traces and the Inspector's Save point straight
into the `.ts` files, with no source map.

Before December 2026, esbuild bundled each app into one JavaScript file. That
starts faster, since the types are gone already, unused SDK code is left out and
there's one file to parse. `make load-bench` compares the two
(`tools/load-bench.ts`, `crates/app-host/examples/load-bench.rs`). Measured
2026-12-17, medians of 5 runs on a Raspberry Pi 4 and 9 on an Apple silicon Mac,
release builds, in milliseconds from opening the file to the app's modules all
evaluated (not its window drawn). "Types" is the part of it spent stripping them.

| App | Modules | Pi: source (types) | Pi: bundle | Mac: source (types) | Mac: bundle |
|---|--:|--:|--:|--:|--:|
| terminal | 30 | 51.0 (23.8) | 7.9 | 7.0 (2.7) | 1.1 |
| mail | 35 | 70.0 (31.0) | 24.7 | 9.8 (3.6) | 3.8 |
| cards | 50 | 75.3 (32.5) | 22.8 | 10.6 (3.9) | 3.7 |
| inspector | 51 | 86.7 (31.8) | 35.2 | 12.3 (3.9) | 5.2 |
| styles | 55 | 120.1 (50.2) | 55.0 | 16.3 (5.7) | 7.9 |
| settings | 49 | 132.3 (44.3) | 75.5 | 16.7 (5.0) | 9.3 |
| **Mean of 28 apps** | 38 | 69.0 (29.3) | 22.0 | 9.6 (3.4) | 3.2 |

The same, in memory and size:

| Mean of 28 apps | Source | Bundle |
|---|--:|--:|
| QuickJS heap once loaded, Pi | 0.9 MiB | 0.5 MiB |
| Peak memory while loading, Pi | 12.6 MiB | 9.0 MiB |
| Peak memory while loading, Mac | 11.3 MiB | 6.7 MiB |
| The app's code in the database | 387 KiB | 66 KiB |

`app-host` itself grew from 13.5 to 20.2 MB (Mac, release) with SWC in it. It's
one file that every app's process shares.

Most of the difference is the SDK: 29 of each app's modules are its, and
every app strips and parses them again. If starting apps needs to be faster,
keep the stripped modules, or QuickJS bytecode, from one start to the next.
