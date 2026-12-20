// The pure parts of writing a summary: which text the model is given, and what to
// say when it fails. Apart from the SDK, so they can be tested alone.

/** How many pages to read. */
export const SUMMARY_PAGES = 6;
/** How many characters to send: the model reads 4,000; a little more is safe. */
export const SUMMARY_SEND_CHARS = 6000;

/** The text to summarize: pages in order, joined, cut to what's sent. */
export function textOfPages(pages: { page: number; text: string }[]): string {
  return [...pages]
    .sort((a, b) => a.page - b.page)
    .map((p) => p.text.trim())
    .filter(Boolean)
    .join("\n\n")
    .slice(0, SUMMARY_SEND_CHARS);
}

/** What to say when summarizing fails, by its error code. */
export function summaryFailure(code: string | undefined, message: string): string {
  switch (code) {
    case "no_model":
      return "No language model is installed. Install it from the Ask app.";
    case "low_memory":
      return "There isn't enough free memory to load the language model now.";
    case "not_found":
    case "no_such_service":
      return "The model service isn't running.";
    default:
      return `The summary couldn't be written: ${message}`;
  }
}
