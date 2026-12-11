import assert from "node:assert/strict";
import { test } from "node:test";

import { untemplate, withSource } from "./html-corpus-import.ts";

test("template syntax is taken out", () => {
  assert.equal(untemplate("<p>Hi {{ name }}!</p>"), "<p>Hi Sample!</p>");
  assert.equal(untemplate("{% if x %}<b>a</b>{% endif %}"), "<b>a</b>");
  assert.equal(untemplate("{{#each items}}<li>{{title}}</li>{{/each}}"), "<li>Sample</li>");
  assert.equal(untemplate("{{{ raw }}} *|FNAME|*"), "Sample Sample");
});

test("sources are kept one row per file, in order", () => {
  let text = "file\tsource\tlicense\n";
  text = withSource(text, ["b.html", "x", "MIT"]);
  text = withSource(text, ["a.html", "y", "MIT"]);
  text = withSource(text, ["b.html", "z", "Apache-2.0"]);
  assert.equal(text, "file\tsource\tlicense\na.html\ty\tMIT\nb.html\tz\tApache-2.0\n");
  assert.throws(() => withSource(text, ["c.html", "a\tb", "MIT"]));
});
