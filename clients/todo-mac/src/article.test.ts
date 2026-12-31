import { describe, expect, it } from "vitest";
import { hasWords, readArticle } from "./article.ts";
import type { Part } from "./article.ts";
import article from "./article.fixture.json";
import { articleTree } from "./sample.ts";

const block = { display: "Block" };

describe("reading an article's tree", () => {
  it("keeps what a page is made of, and none of how it looked", () => {
    const tree = articleTree(
      { role: { Heading: 1 }, style: { ...block, color: [255, 0, 0, 255] }, in: ["News"] },
      {
        role: "Paragraph",
        style: block,
        in: [
          "The ",
          { style: { font_weight: 700 }, in: ["last ", { style: { font_weight: 700, italic: true }, in: ["tram"] }] },
          { kind: "Break" },
          { role: "Link", link: "https://tram.example/", in: ["home"] },
        ],
      },
      { role: "List", style: block, in: [{ role: "ListItem", style: { list_style: "Decimal" }, in: ["one"] }] },
      { role: "Code", style: block, in: ["let x;\n"] },
    );
    const el = (tag: string, ...parts: unknown[]) => ({ is: "element", tag, parts });
    expect(readArticle(tree)).toEqual([
      // The article's own title is above it.
      el("h2", "News"),
      el(
        "p",
        "The ",
        el("b", el("span", "last ", el("i", el("span", "tram")))),
        el("br"),
        el("span", { is: "link", to: "https://tram.example/", parts: ["home"] }),
      ),
      el("ol", el("li", "one")),
      el("pre", "let x;\n"),
    ]);
  });

  it("reads a tree as simplehtml makes it", () => {
    // From HTML with one of each, which was: normalize_at(html, "https://tram.example/post/").
    const written = (p: Part): string => {
      if (typeof p === "string") return p;
      if (p.is === "picture") return "[picture]";
      if (p.is === "elsewhere") return `[${p.name}${p.to ? ` ${p.to}` : ""}]`;
      const tag = p.is === "link" ? `a ${p.to}` : p.tag;
      const inside = p.parts.map(written).join("");
      // Only there to hold it.
      return ["div", "span"].includes(tag) ? inside : `<${tag}>${inside}</>`;
    };
    expect(readArticle(article).map(written).join("")).toBe(
      [
        "<h2>Big</><p>Hello <b>bold <i>both</></> <em>em</> <code>x = 1</> <a https://tram.example/map>map</>",
        " & <a #fn1>1</><sup>2</></><figure>[Bridge https://tram.example/post/pic.jpg]The bridge</>",
        "<a https://a.example/big>[Picture]</><ol><li>one</><li>two<ul><li>nested</></></></>",
        "<pre><code>let a = 1;\nlet b = 2;</></><blockquote><p>Quote</></><hr></>",
        "<table><caption>Cap</><tbody><tr><th>A</><th>B</></></><tbody><tr><td>wide</></></></>layout only",
        "<dl><dt>Term</><dd>Def</></><details><summary>More</><p>Hidden bit</></>",
        "[Embedded content from video.example][Video from tram.example]",
      ].join(""),
    );
  });

  it("leaves out what's hidden, and pictures that only count readers", () => {
    const image = (src: unknown, more = {}) => ({ role: "Image", kind: { Image: { src, alt: "", ...more } } });
    const parts = readArticle(
      articleTree(
        { style: { display: "None" }, in: ["secret"] },
        image({ Remote: "https://count.example/1.gif" }, { width: 1, height: 1 }),
        image({ Remote: "https://a.example/bg.png" }, { background: true }),
        image("None"),
        image({ Data: { mime: "image/svg+xml", base64: "AAAA" } }),
        image({ Data: { mime: "image/png", base64: "AAAA" } }, { alt: "Dot" }),
        image({ Remote: "https://a.example/b.png" }, { alt: "Bridge" }),
      ),
    );
    expect(parts).toEqual([
      { is: "picture", src: "data:image/png;base64,AAAA", alt: "Dot" },
      { is: "elsewhere", name: "Bridge", to: "https://a.example/b.png" },
    ]);
  });

  it("isn't undone by a damaged tree", () => {
    for (const bad of [null, 7, "x", [], {}, { nodes: {} }, { nodes: [null] }, { nodes: [{ children: [9, -1, "a"] }] }])
      expect(hasWords(readArticle(bad))).toBe(false);
    // Each node names the next twice over, and itself: 2^60 paths through it.
    const nodes = Array.from({ length: 60 }, (_, n) => ({ children: [n, n + 1, n + 1] }));
    const text = { kind: { Text: "end" } };
    expect(JSON.stringify(readArticle({ nodes: [...nodes, text] })).match(/end/g)).toHaveLength(1);
    // Deeper than any real one.
    const deep = Array.from({ length: 50_000 }, (_, n) => ({ children: [n + 1] }));
    expect(hasWords(readArticle({ nodes: [...deep, text] }))).toBe(false);
  });
});
