// Sample documents for the window run alone in a browser (`npm run dev`), so
// there's something to look at without the app's database.

import { addDays, dayOf } from "../../../apps/todo/src/todo.ts";
import type { Conversation, Device, MemoryLibrary, Outbox, QueryResult, Person } from "./backend.ts";
import { EXAMPLES } from "./query.ts";
import type { Doc } from "./sdk-types.ts";

export function sampleDocs(now: number): Doc[] {
  const today = dayOf(now);
  let n = 0;
  const doc = (type: string, data: Record<string, unknown>): Doc => ({
    id: `0193a0a0-0000-7000-9000-${String(++n).padStart(12, "0")}`,
    type,
    created: now,
    updated: now,
    data,
  });
  const HOUR = 3_600_000;
  const note = (
    title: string,
    body: string,
    hoursAgo: number,
    tags: string[] = [],
    format = "markdown",
    more = {},
  ): Doc => {
    const at = now - hoursAgo * HOUR;
    return { ...doc("TextDocument", { title, body, format, tags, ...more }), created: at, updated: at };
  };
  const home = doc("Area", { title: "Home", order: 1 });
  const garden = doc("Project", { title: "Spring garden", notes: "", area: { $link: home.id }, order: 1 });
  const todo = (title: string, more: Record<string, unknown>) =>
    doc("Todo", { title, notes: "", checklist: [], tags: [], start: "anytime", order: ++n, ...more });
  return [
    home,
    garden,
    todo("Call the plumber about the kitchen sink", { start: "inbox", tags: ["home"] }),
    todo("Renew passport", { start: "inbox", deadline: addDays(today, 9) }),
    todo("Book flights for the holidays", { when: today, tags: ["travel"] }),
    todo("Water the plants", { when: today }),
    todo("Order seeds", { project: { $link: garden.id }, when: today }),
    todo("Plan the raised beds", {
      project: { $link: garden.id },
      checklist: [
        { id: "a", text: "Measure", done: true },
        { id: "b", text: "Buy lumber", done: false },
      ],
    }),
    todo("Dentist appointment", { when: addDays(today, 3) }),
    note(
      "Packing for the coast 🌊",
      `# Three nights, one bag each

It'll be *windy*, so **rain jackets**, even if it looks dry.

## To pack

- [x] 🧦 Wool socks
- [ ] The good thermos
- [ ] Tide table (low tide Saturday is \`9:40\`)

> Ask Sam whether the cabin has a kettle.

## What it costs

\`\`\`python
nights = 3
def total(people):
    return nights * 85 + people * 12  # cabin, ferry
\`\`\`

Stop for smoked fish on the way back: [the place by the bridge](https://example.com/fish) closes at four.`,
      0,
      ["travel", "lists"],
    ),
    note(
      "Raised beds",
      "Two beds, 4 by 8 feet, a foot deep.\n\nCedar boards, and a cubic yard and a half of soil.",
      5,
      ["garden"],
      "markdown",
      { project: { $link: garden.id } },
    ),
    note("Bread, second try", "Less water this time: 340 g for 500 g of flour.\nProof overnight in the fridge.", 26, [
      "recipes",
    ]),
    note("Book club questions", "Why does she go back to the house?\nIs the narrator telling the truth?", 74),
    note("Wi-Fi at the cabin", "On the card by the door.", 200, ["travel"], "plain"),
  ];
}

/** A made-up view of the sea and hills, at an hour that sets its colours. */
function scene(n: number, wide: number, high: number): string {
  // Dusk, noon, dawn and overcast, by turns.
  const skies = [
    ["#33306b", "#f08a5d", "#24304f", "#ffe3b0"],
    ["#4a90d9", "#cfe8f7", "#1d6a96", "#fff6d8"],
    ["#7a86c2", "#f7c6c5", "#4d648d", "#fff1e0"],
    ["#8696a3", "#dbe2e6", "#56707f", "#f4f6f7"],
  ];
  const [top, low, sea, sun] = skies[n % skies.length];
  const at = (k: number) => ((n * 37 + k * 53) % 100) / 100;
  const horizon = 0.5 + at(1) * 0.2;
  const y = high * horizon;
  const hill = (base: number, up: number, colour: string) =>
    `<path fill="${colour}" d="M0 ${y + base} Q${wide * at(2)} ${y - high * up} ${wide * 0.6} ${y + base} T${wide} ${y - high * up * 0.3} V${y + base + 2} H0Z"/>`;
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${wide}" height="${high}" viewBox="0 0 ${wide} ${high}">
<defs><linearGradient id="s" x2="0" y2="1"><stop stop-color="${top}"/><stop offset="1" stop-color="${low}"/></linearGradient></defs>
<rect width="100%" height="100%" fill="url(#s)"/>
<circle cx="${wide * (0.2 + at(3) * 0.6)}" cy="${y - high * (0.08 + at(4) * 0.25)}" r="${high * 0.06}" fill="${sun}"/>
${hill(0, 0.22, `color-mix(in srgb, ${sea} 55%, ${low})`)}
<rect y="${y}" width="100%" height="100%" fill="${sea}"/>
${n % 3 === 0 ? hill(high * 0.3, -0.1, "#1c2733") : ""}
</svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

/** The answers to the query box's examples, worked out from `docs`: there's no SQL here. */
function answer(sql: string, docs: Doc[]): QueryResult {
  const of = (type: string) => docs.filter((d) => d.type === type);
  const num = (d: Doc, field: string) => Number(d.data[field] ?? 0);
  const result = (columns: string[], rows: unknown[][]) => ({ columns, rows, truncated: false });
  const group = (all: Doc[], key: (d: Doc) => string) => Object.entries(Object.groupBy(all, key));
  switch (EXAMPLES.find((e) => e.sql === sql.trim())?.name) {
    case "Songs by artist":
      return result(
        ["artist", "songs", "minutes"],
        group(of("Track"), (d) => String(d.data.artist))
          .map(([artist, songs = []]) => {
            const seconds = songs.reduce((sum, d) => sum + num(d, "duration"), 0);
            return [artist, songs.length, Math.floor(seconds / 60)] as const;
          })
          .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
          .map((row) => [...row]),
      );
    case "Longest songs":
      return result(
        ["id", "title", "artist", "duration_seconds"],
        of("Track")
          .sort((a, b) => num(b, "duration") - num(a, "duration"))
          .slice(0, 20)
          .map((d) => [d.id, d.data.title, d.data.artist, d.data.duration]),
      );
    case "Photos by month":
      return result(
        ["month", "photos"],
        group(of("Image"), (d) => new Date(num(d, "taken")).toISOString().slice(0, 7))
          .sort(([a], [b]) => b.localeCompare(a))
          .map(([month, photos = []]) => [month, photos.length]),
      );
    case "Longest PDFs":
      return result(
        ["id", "title", "author", "pages"],
        of("Document")
          .sort((a, b) => num(b, "pages") - num(a, "pages"))
          .map((d) => [d.id, d.data.title, d.data.author, d.data.pages]),
      );
    case "To-dos done this week":
      return result(["id", "title", "completed"], []);
    default:
      throw new Error("These are samples: only the examples have answers here.");
  }
}

const VIEWS = {
  tracks: "id, title, artist, album, genre, year, duration_seconds, play_count",
  photos: "id, caption, taken, camera, width, height, latitude, longitude, type",
  albums: "id, name, photo_count",
  pdfs: "id, title, author, subject, summary, pages, created, tags",
  videos: "id, title, duration_seconds, width, height",
  playlists: "id, name, track_count",
  todos: "id, title, notes, day, deadline, completed, tags",
  notes: "id, title, body, format, tags",
};

/** Made-up photos, PDFs, songs and videos, and the pictures of them. */
export function sampleLibrary(now: number): { docs: Doc[]; library: MemoryLibrary } {
  const DAY = 86_400_000;
  const pictures: Record<string, string> = {};
  const picture = (n: number, wide: number, high: number) => {
    const hash = `sample-${n}-${wide}x${high}`;
    pictures[hash] = scene(n, wide, high);
    return { $blob: hash };
  };
  let n = 0;
  const doc = (type: string, daysAgo: number, data: Record<string, unknown>): Doc => {
    const at = now - daysAgo * DAY;
    return { id: `0193a0a0-0000-7000-a000-${String(++n).padStart(12, "0")}`, type, created: at, updated: at, data };
  };
  const file = { $blob: "sample-file" };
  const captions = ["The pier", "Low tide", "From the cabin", "Gulls", "Fog coming in", "The bridge", "Last light"];
  const photos = Array.from({ length: 48 }, (_, i) => {
    const [width, height] = i % 5 === 2 ? [900, 1200] : [1600, 1067];
    const daysAgo = i * 3.7;
    return doc("Image", daysAgo, {
      caption: i % 3 === 2 ? "" : captions[i % captions.length],
      taken: now - daysAgo * DAY,
      camera: i % 4 === 0 ? "Fujifilm X100V" : "iPhone 15",
      type: "image/jpeg",
      width,
      height,
      thumb: picture(i, width / 4, Math.round(height / 4)),
      blob: picture(i, width, height),
    });
  });
  const song = (title: string, artist: string, album: string, trackNumber: number, duration: number) =>
    doc("Track", 40, { title, artist, album, trackNumber, duration, genre: "Folk", year: 2021, audio: file });
  const songs = [
    song("Harbour Lights Out", "The Kettles", "Steam", 1, 214),
    song("Slow Boil", "The Kettles", "Steam", 2, 187),
    song("Whistle", "The Kettles", "Steam", 3, 241),
    song("Paper Boats", "Ida Marsh", "Low Water", 1, 199),
    song("Salt", "Ida Marsh", "Low Water", 2, 322),
    song("Forty Lamps", "Night Ferry Quartet", "Crossings", 1, 431),
  ];
  const pdf = (title: string, author: string, pages: number, daysAgo: number, tags: string[] = []) =>
    doc("Document", daysAgo, {
      title,
      author,
      pages,
      tags,
      created: now - daysAgo * DAY,
      type: "application/pdf",
      blob: file,
    });
  return {
    docs: [
      ...photos,
      doc("Album", 12, { name: "A week at the coast", photos: photos.slice(0, 9).map((d) => ({ $link: d.id })) }),
      doc("Album", 60, { name: "Sunsets", photos: photos.filter((_, i) => i % 4 === 0).map((d) => ({ $link: d.id })) }),
      ...songs,
      doc("Playlist", 20, { name: "For the drive", tracks: [songs[4], songs[0]].map((d) => ({ $link: d.id })) }),
      pdf("Cabin rental agreement", "Bridge Street Lettings", 6, 9, ["travel"]),
      pdf("Tide tables, 2027", "Harbour Office", 48, 30),
      pdf("Building raised beds", "", 14, 75, ["garden"]),
      pdf("Espresso machine manual", "Kettle & Co.", 92, 210),
      doc("Video", 4, {
        title: "Waves under the pier",
        duration: 74,
        width: 1920,
        height: 1080,
        type: "video/mp4",
        video: file,
        poster: picture(5, 640, 360),
      }),
      doc("Video", 90, {
        title: "First sourdough",
        duration: 312,
        width: 1280,
        height: 720,
        type: "video/mp4",
        video: file,
        poster: picture(8, 640, 360),
      }),
    ],
    library: {
      pictures,
      views: Object.entries(VIEWS).map(([name, columns]) => ({ name, columns: columns.split(", ") })),
      answer,
    },
  };
}

interface Made {
  role?: string | Record<string, unknown>;
  kind?: string | Record<string, unknown>;
  style?: Record<string, unknown>;
  link?: string;
  in?: (Made | string)[];
}

/** An article as the device keeps one: simplehtml's tree, its nodes in one list. */
export function articleTree(...content: Made[]): Record<string, unknown> {
  const nodes: Record<string, unknown>[] = [];
  const [styles, sets, links]: [unknown[], number[][], string[]] = [[], [], []];
  const add = (m: Made | string): number => {
    const { role, kind, style = {}, link, in: inside = [] } = typeof m === "string" ? { kind: { Text: m } } : m;
    const at = nodes.push({ role, kind, style: styles.length }) - 1;
    sets.push([styles.push(style) - 1]);
    if (link) nodes[at].link = links.push(link) - 1;
    // Children come after what they're in.
    nodes[at].children = inside.map(add);
    return at;
  };
  add({ role: "Document", style: { display: "Block" }, in: content });
  return JSON.parse(JSON.stringify({ version: 1, lang: null, bands: [0], styles, sets, nodes, links })) as Record<
    string,
    unknown
  >;
}

/** Made-up feeds, as the device fetched them. */
export function sampleFeeds(now: number): Doc[] {
  const HOUR = 3_600_000;
  const block = { display: "Block" };
  const p = (...inside: (Made | string)[]): Made => ({ role: "Paragraph", style: block, in: inside });
  const h = (n: number, text: string): Made => ({
    role: { Heading: n },
    style: { ...block, font_weight: 700 },
    in: [text],
  });
  const li = (list_style: string, ...inside: (Made | string)[]): Made => ({
    role: "ListItem",
    style: { display: "ListItem", list_style },
    in: inside,
  });
  let n = 0;
  const doc = (type: string, data: Record<string, unknown>, at = now): Doc => ({
    id: `0193a0a0-0000-7000-b000-${String(++n).padStart(12, "0")}`,
    type,
    created: at,
    updated: at,
    data,
  });
  const tram = doc("Feed", {
    url: "https://tram.example/feed.xml",
    title: "Tram Notes",
    link: "https://tram.example/",
  });
  const garden = doc("Feed", { url: "https://beds.example/rss", title: "The Raised Bed" });
  const ferry = doc("Feed", {
    url: "https://ferry.example/atom",
    title: "Night Ferry Log",
    error: "The server had a problem (503).",
  });
  const item = (feed: Doc, title: string, hoursAgo: number, summary: string, more: Record<string, unknown> = {}) =>
    doc(
      "FeedItem",
      {
        feed: { $link: feed.id },
        key: title,
        title,
        summary,
        date: now - hoursAgo * HOUR,
        link: "https://tram.example/item",
        htmlTree: articleTree(p(summary)),
        ...more,
      },
      now - hoursAgo * HOUR,
    );
  return [
    tram,
    garden,
    ferry,
    item(
      tram,
      "The night line is back, with one more stop",
      2,
      "After two winters of works, the last tram runs again.",
      {
        author: "Ida Marsh",
        htmlTree: articleTree(
          p(
            "After two winters of works, the last tram runs again. It leaves the harbour at ",
            { role: "Strong", style: { font_weight: 700 }, in: ["12:40"] },
            ", and there's ",
            { role: "Link", link: "https://tram.example/map", in: ["a new map"] },
            " to go with it.",
          ),
          {
            role: "Figure",
            style: block,
            in: [
              {
                role: "Image",
                kind: {
                  Image: {
                    src: { Remote: "https://tram.example/bridge.jpg" },
                    alt: "A tram on the bridge at dusk",
                    width: 800,
                    height: 500,
                  },
                },
              },
            ],
          },
          h(2, "What's new"),
          {
            role: "List",
            style: block,
            in: [
              li("Disc", "A stop at the fish market, on request"),
              li("Disc", "Heated platforms at ", { style: { italic: true }, in: ["both"] }, " ends"),
              li("Disc", "Tickets from the driver, if the machine is asleep"),
            ],
          },
          {
            role: "Blockquote",
            style: block,
            in: [p("I missed the sound of it more than the ride, one regular told us.")],
          },
          h(2, "The timetable"),
          {
            role: "Table",
            kind: "Element",
            style: { display: "Table" },
            in: [
              {
                style: { display: "TableRowGroup" },
                in: [
                  ["ColumnHeader", "Stop", "Leaves"],
                  ["Cell", "Harbour", "12:40"],
                  ["Cell", "Fish market", "12:46"],
                  ["Cell", "Hill Street", "12:58"],
                ].map(([role, ...cells]) => ({
                  role: "Row",
                  style: { display: "TableRow" },
                  in: cells.map((c) => ({
                    role,
                    kind: { Cell: { colspan: 1, rowspan: 1 } },
                    style: { display: "TableCell" },
                    in: [c],
                  })),
                })),
              },
            ],
          },
        ),
      },
    ),
    item(garden, "Garlic goes in now, not in spring", 5, "It wants the cold. Push each clove in a thumb deep.", {
      author: "Cleo Test",
    }),
    item(tram, "Why the 6 squeals on the corner of Hill Street", 27, "It's the curve, the rain and a very old rail.", {
      starred: true,
      read: true,
    }),
    item(ferry, "Fog all the way across", 40, "Ninety minutes at half speed, and one porpoise."),
    item(garden, "What the frost took", 74, "The chard is gone. The leeks didn't notice.", { read: true }),
    item(tram, "A drawer full of old tickets", 120, "Every colour they came in, from 1931 on.", { read: true }),
  ];
}

/** Made-up devices to share the mouse and keyboard with. */
export const sampleDevices: Device[] = [
  { key: "a1".repeat(32), name: "Kitchen" },
  { key: "b2".repeat(32), name: "Workshop" },
];

/** Made-up files on their way. */
export function sampleOutbox(now: number): Outbox {
  const file = (id: string, name: string, size: number, uploaded: boolean, error?: string) => ({
    id,
    name,
    size,
    at: now,
    uploaded,
    error,
  });
  return {
    files: [
      file("1", "Harbour walk.mov", 412_000_000, false),
      file("2", "Boarding pass.pdf", 218_000, true),
      file("3", "Old recording.wav", 9_400_000, true, "it isn't a sound file that can be read"),
    ],
    refused: [],
  };
}

/** Conversations to choose from. */
export function sampleConversations(now: number): Conversation[] {
  const MINUTE = 60_000;
  const with_ = (who: string | Person, minutes: number, more: Partial<Conversation> = {}): Conversation => {
    const person = typeof who === "string" ? { address: who } : who;
    const last = now - minutes * MINUTE;
    const one = { id: person.address, name: null, group: false, people: [person], service: "iMessage" };
    return { ...one, last, shared: false, ...more };
  };
  const ada = { address: "+15550100001", name: "Ada Example" };
  const ben = { address: "ben@example.com", name: "Ben Sample" };
  const cleo = { address: "+15550100003", name: "Cleo Test" };
  const dan = { address: "+15550100004" };
  return [
    with_(ada, 12, { shared: true }),
    with_("any;+;chat1", 95, { group: true, name: "Climbing", people: [ada, ben, cleo] }),
    with_(ben, 60 * 20),
    with_("any;+;chat2", 60 * 50, { group: true, people: [ada, ben, cleo, dan] }),
    with_(cleo, 60 * 24 * 6, { service: "SMS" }),
    with_(dan, 60 * 24 * 40),
  ];
}
