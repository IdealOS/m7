import { ImageOff } from "lucide-react";
import { createElement, memo } from "react";
import type { ReactNode } from "react";
import type { Part } from "./article.ts";
import { webAddress } from "./webAddress.ts";
import { WebLink } from "./WebLink.tsx";

interface Props {
  parts: readonly Part[];
  onOpenLink(url: string): void;
}

/** An article's text. Pictures on the web are only linked to: loading one would tell its
 * site who is reading, and when. */
export const Article = memo(function Article({ parts, onOpenLink }: Props) {
  const draw = (all: readonly Part[]): ReactNode[] => all.map((p, n) => drawPart(p, n, draw, onOpenLink));
  return <>{draw(parts)}</>;
});

function drawPart(
  p: Part,
  key: number,
  draw: (parts: readonly Part[]) => ReactNode[],
  onOpenLink: (url: string) => void,
): ReactNode {
  if (typeof p === "string") return p;
  switch (p.is) {
    case "element": {
      const { tag, parts, colSpan, rowSpan } = p;
      const props = { colSpan, rowSpan };
      // A <br> or <hr> may not have any.
      const element =
        parts.length > 0 ? createElement(tag, { key, ...props }, draw(parts)) : createElement(tag, { key });
      return tag === "table" ? (
        <div key={key} className="note-table">
          {element}
        </div>
      ) : (
        element
      );
    }
    case "link": {
      const to = webAddress(p.to);
      // One within the page, say, which isn't here.
      if (!to) return <span key={key}>{draw(p.parts)}</span>;
      return (
        <WebLink key={key} to={to} onOpen={onOpenLink}>
          {draw(p.parts)}
        </WebLink>
      );
    }
    case "picture":
      return <img key={key} src={p.src} alt={p.alt} />;
    case "elsewhere": {
      const name = (
        <>
          <ImageOff size={14} aria-hidden /> {p.name}
        </>
      );
      const to = p.to && webAddress(p.to);
      return (
        <span key={key} className="elsewhere">
          {to ? (
            <WebLink to={to} onOpen={onOpenLink}>
              {name}
            </WebLink>
          ) : (
            p.name
          )}
        </span>
      );
    }
  }
}
