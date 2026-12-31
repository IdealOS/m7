import assert from "node:assert/strict";
import { test } from "node:test";

import { appsOpening } from "../src/opens.ts";

test("Open with offers the apps that open a type, by name", () => {
  const apps = [
    { data: { id: "org.moxon-os.reader", name: "Reader", opens: ["Document"] } },
    { data: { id: "org.moxon-os.mail", name: "Mail", opens: ["Email"] } },
    { data: { id: "org.x.annotate", name: "Annotate", opens: ["Document", "Image"] } },
    { data: { id: "org.x.nameless", opens: ["Document"] } },
    { data: { id: "org.moxon-os.reader", name: "Reader", opens: ["Document"] } },
    { data: { name: "No id", opens: ["Document"] } },
    { data: { id: "org.x.nothing" } },
  ];
  assert.deepEqual(appsOpening(apps, "Document"), [
    { id: "org.x.annotate", name: "Annotate" },
    { id: "org.x.nameless", name: "org.x.nameless" },
    { id: "org.moxon-os.reader", name: "Reader" },
  ]);
  assert.deepEqual(appsOpening(apps, "Email"), [{ id: "org.moxon-os.mail", name: "Mail" }]);
  assert.deepEqual(appsOpening(apps, "Track"), []);
});
