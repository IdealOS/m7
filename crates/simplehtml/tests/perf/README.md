# HTML email performance corpus

Common shapes of real-world HTML mail, for timing what an email costs to
normalize, lay out, resize and draw. `tools/gen-email-corpus` writes them from
templates with made-up names, sites and text. To change one, edit the script,
run it again and commit what it writes.

| email | shape |
|---|---|
| marketing | An email builder's promotion: tables nested 5–6 deep in a 600px frame, spacer cells, font tags, bgcolor, and a 3-across product grid |
| responsive | A fluid 640px newsletter whose two-column stories stack under 480px by media query |
| reply-chain | A reply chain quoting each reply in a blockquote, 12 deep, with signatures |
| statement | A receipt with 150 line items in one table |
| digest | About 37 KB of paragraphs, headings and lists in one column, which is mostly text wrapping |
| photos | 60 pictures with sizes, 3 across in a 600px table |
| mixed | Arabic and Hebrew (right to left), Japanese, Greek and emoji, which use font fallback |
| nested | Tables nested 15 deep around an unbreakable 300-character URL |
| stories-40 | 40 stories in a 600px table (drag-bench's default email) |
| stories-400 | The same with 400 stories, about 180 KB |
| ad-01 … ad-15 | Real advertising mail (retail, software, gaming, streaming, travel, food and loyalty marketing, 18–126 KB, 94–1,477 nodes), anonymized |

The ads are trees, not HTML: simplehtml trees as maild keeps an email (its
HTML already normalized, which is what Mail lays out), so html-bench has no
normalize time for them. They came from a real mailbox and went through
`tools/anonymize-email --tree`, which keeps every node, style and word length
and replaces every word, link, picture and name.

Using them:

- `make html-bench`: every email, step by step. Add `ARGS="--email digest"` for
  only some of them. On the Pi, use `tools/pi-html-bench`.
- `make drag-bench ARGS="--desktop mail --email marketing"`: resizing Mail with
  that email open.
- `simplehtml`'s tests lay out every email, as a check.

Real emails, such as advertising mail from a mailbox, carry their recipient's
address and tracking links. Anonymize them before they go in (and read the
result), or keep them out of the repo: put them in a directory
of their own (on the Pi, under `/data/<branch>/`) and pass
`html-bench --dir DIR` or `drag-bench --html FILE`.
