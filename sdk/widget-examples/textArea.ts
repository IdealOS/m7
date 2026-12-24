// textArea: Several lines of text, styled as Markdown or code as it's typed with `syntax`. A double click selects a word, and a triple click the paragraph.
import { textArea, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16 },
    textArea({
      value: "# Notes\n\nChapter 3 *drags*, but the ending is **worth it**.\n\n- Lydgate\n- Dorothea",
      syntax: "markdown",
      h: 150,
    }));
