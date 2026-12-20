// Writing a document's summary with the on-device language model (modeld's
// `summarize`): its first pages' text, as DocumentTexts hold it, in page order.
// The model reads only the start (about 4,000 characters), so a few pages do.

import { db, request } from "@idealos/sdk";
import { SUMMARY_PAGES, textOfPages } from "./summary-text.ts";

export { summaryFailure } from "./summary-text.ts";

/** Summarize Document `doc` and save it as its summary. Answers the summary. */
export async function summarizeDocument(doc: string): Promise<string> {
  const pages = await db.query({
    type: "DocumentText",
    where: { document: { $link: doc }, page: { $lte: SUMMARY_PAGES } },
    fields: ["page", "text"],
    limit: SUMMARY_PAGES,
  });
  const text = textOfPages(pages.map((p) => ({ page: Number(p.data.page), text: String(p.data.text ?? "") })));
  if (!text) throw Object.assign(new Error("this document has no text to read"), { code: "no_text" });
  // The first one loads the model, which takes a while on a Pi.
  const r = await request<{ summary: string }>("model", "summarize", { text }, { timeoutMs: 180_000 });
  await db.update(doc, { summary: r.summary });
  return r.summary;
}
