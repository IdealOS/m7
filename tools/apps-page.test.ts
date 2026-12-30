// docs/apps.md shows every app: one added, renamed or moved to another
// category must be there too.

import assert from "node:assert/strict";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { SKIPPED } from "./app-shots.ts";

const REPO = new URL("../", import.meta.url);
/** The page's heading for apps whose manifest gives no category. */
const NO_CATEGORY = "Main apps";

interface Entry {
  category: string;
  name: string;
  /** The app's folder in apps/, or on the page, the one its picture is named after. */
  app: string | undefined;
}

const sorted = (entries: Entry[]) =>
  entries.map((e) => `${e.category} / ${e.name}: ${e.app ?? "no picture"}`).sort();

test("the docs' Apps page has every app, in its category, with its picture", () => {
  const apps: Entry[] = readdirSync(new URL("apps/", REPO))
    .filter((app) => existsSync(new URL(`apps/${app}/package.json`, REPO)))
    .map((app) => {
      const { idealos } = JSON.parse(readFileSync(new URL(`apps/${app}/package.json`, REPO), "utf8")) as {
        idealos: { name: string; category?: string };
      };
      // app-shots takes no picture of the apps it skips.
      return { category: idealos.category ?? NO_CATEGORY, name: idealos.name, app: SKIPPED.includes(app) ? undefined : app };
    });

  const page = readFileSync(new URL("docs/apps.md", REPO), "utf8");
  const shown: Entry[] = page.split(/^## /m).slice(1).flatMap((section) => {
    const [heading, ...parts] = section.split(/^### /m);
    return parts.map((part) => ({
      category: heading!.trim(),
      name: part.split("\n")[0]!,
      app: /<img src="screenshots\/apps\/([a-z0-9-]+)\.png"/.exec(part)?.[1],
    }));
  });
  assert.deepEqual(sorted(shown), sorted(apps));
});
