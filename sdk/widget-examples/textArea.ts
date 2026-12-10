// textArea: Several lines of text, styled as Markdown or code as it's typed with `syntax`.
import { textArea, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16 },
    textArea({
      value: "# Notes\n\nChapter 3 *drags*, but the ending is **worth it**.\n\n- Lydgate\n- Dorothea",
      syntax: "markdown",
      h: 150,
    }));
