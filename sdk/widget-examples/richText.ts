// richText: A document of styled paragraphs, lists and pictures, on pages with `pages`. The app keeps a copy, and hears each edit.
import { richControl, richText, vstack } from "@idealos/sdk";

export default () =>
  vstack({ padding: 16 },
    richText({
      control: richControl(),
      h: 190,
      paragraphs: [
        { runs: [{ text: "Garden plan", size: 24, weight: "bold", color: "#1f4e8c" }], after: 6 },
        { runs: [{ text: "The plot gets " }, { text: "sun until four", weight: "bold" }, { text: ", and needs:" }], after: 6 },
        { runs: [{ text: "tomatoes, " }, { text: "staked", italic: true }], indent: 28, marker: "\u2022" },
        { runs: [{ text: "lavender", highlight: "#fff2a8" }, { text: " for the bees" }], indent: 28, marker: "\u2022" },
      ],
    }));
