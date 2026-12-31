// Draw the architecture diagrams in docs/: a top-level overview and a detailed
// map, each as SVG and as a 2x PNG.
//
//   node tools/arch-diagrams.ts [--svg-only]
//   make arch-diagrams
//
// The SVG is written here, by hand; headless Chrome turns it into the PNG, so
// nothing new is installed. Set CHROME to its path if it isn't in the usual place.
// The boxes are written out below: when a service or app is added, add it here.
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

const C = {
  bg: "#F2F4F6",
  panel: "#FFFFFF",
  ink: "#17202B",
  muted: "#5A6574",
  line: "#D3D9E0",
  accent: "#1C6A85",
  soft: "#DFEDF2",
  band: "#E8ECF0",
  bus: "#B4761A",
  busSoft: "#F6EAD7",
};
const SANS = `'Helvetica Neue', Helvetica, Arial, sans-serif`;
const MONO = `Menlo, 'SF Mono', monospace`;

interface TextOpts {
  size?: number;
  weight?: number;
  fill?: string;
  anchor?: "start" | "middle" | "end";
  font?: string;
}

/** Collects SVG elements, with the few shapes both diagrams draw. */
class Svg {
  private out: string[] = [];
  constructor(width: number, height: number) {
    this.add(`<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}">`);
    this.add("<defs>");
    for (const col of [C.muted, C.accent, C.bus]) {
      const id = col.slice(1);
      this.add(
        `<marker id="head-${id}" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0,0 L10,5 L0,10 z" fill="${col}"/></marker>`,
      );
      this.add(
        `<marker id="tail-${id}" viewBox="0 0 10 10" refX="1" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M10,0 L0,5 L10,10 z" fill="${col}"/></marker>`,
      );
    }
    this.add("</defs>");
    this.rect(0, 0, width, height, C.bg, "none", 0, 0);
  }

  add(s: string) {
    this.out.push(s);
  }

  text(x: number, y: number, s: string, o: TextOpts = {}) {
    this.add(
      `<text x="${x}" y="${y}" font-family="${o.font ?? SANS}" font-size="${o.size ?? 14}" ` +
        `font-weight="${o.weight ?? 400}" fill="${o.fill ?? C.ink}" text-anchor="${o.anchor ?? "start"}">${esc(s)}</text>`,
    );
  }

  rect(x: number, y: number, w: number, h: number, fill: string, stroke = C.line, r = 8, sw = 1) {
    this.add(`<rect x="${x}" y="${y}" width="${w}" height="${h}" rx="${r}" fill="${fill}" stroke="${stroke}" stroke-width="${sw}"/>`);
  }

  /** The coloured strip down a card's left edge. */
  strip(x: number, y: number, h: number) {
    this.add(`<rect x="${x}" y="${y}" width="4" height="${h}" rx="2" fill="${C.accent}"/>`);
  }

  arrow(x1: number, y1: number, x2: number, y2: number, color: string, opts: { both?: boolean; dashed?: boolean } = {}) {
    const id = color.slice(1);
    this.add(
      `<line x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}" stroke="${color}" stroke-width="1.8"` +
        `${opts.dashed ? ' stroke-dasharray="6 4"' : ""} marker-end="url(#head-${id})"` +
        `${opts.both ? ` marker-start="url(#tail-${id})"` : ""}/>`,
    );
  }

  done(): string {
    return [...this.out, "</svg>", ""].join("\n");
  }
}

function esc(s: string): string {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
}

// ---------------------------------------------------------------------------
// The overview: only the top-level components.

export function overviewSvg(): string {
  const W = 1400;
  const H = 820;
  const s = new Svg(W, H);

  // A centered box: its name, then a line or two of description.
  const box = (x: number, y: number, w: number, h: number, name: string, lines: string[], o: { fill?: string; stroke?: string } = {}) => {
    s.rect(x, y, w, h, o.fill ?? C.panel, o.stroke ?? C.line, 12, o.stroke ? 1.8 : 1);
    const top = y + (h - (26 + lines.length * 22)) / 2 + 20;
    s.text(x + w / 2, top, name, { size: 22, weight: 700, anchor: "middle" });
    lines.forEach((l, i) => s.text(x + w / 2, top + 30 + i * 21, l, { size: 14.5, fill: C.muted, anchor: "middle" }));
  };

  s.text(40, 54, "Moxon — architecture overview", { size: 28, weight: 700 });

  const SX = 40; // the supervisor's column
  const SW = 210;
  const MX = 300; // the main column
  const MW = W - 40 - MX;
  const mid = MX + MW / 2;
  const yApps = 96;
  const yRt = 226;
  const yBus = 356;
  const ySvc = 476;
  const svcH = 130;
  const yOs = 656;

  box(MX, yApps, MW, 90, "Apps", ["TypeScript apps: Notes, Mail, Music, Web, Files, Terminal, Settings …"]);
  s.arrow(mid, yApps + 92, mid, yRt - 2, C.muted);
  box(MX, yRt, MW, 90, "App runtime", ["One sandboxed QuickJS process per app (app-host + SDK)"]);
  s.arrow(mid, yRt + 92, mid, yBus - 2, C.bus, { both: true });
  box(MX, yBus, MW, 80, "Message bus  ·  busd", ["Every request and event between apps and services goes through it"], {
    fill: C.busSoft,
    stroke: C.bus,
  });

  const gap = 20;
  const sw = (MW - gap * 2) / 3;
  const services: [string, string[]][] = [
    ["Compositor", ["Draws the screen, handles input,", "manages windows"]],
    ["Database  ·  dbd", ["Stores every app's documents,", "history and files"]],
    ["Other services", ["Audio, mail, network, import, PDFs,", "backup, secrets, web pages …"]],
  ];
  services.forEach(([name, lines], i) => {
    const x = MX + i * (sw + gap);
    s.arrow(x + sw / 2, yBus + 82, x + sw / 2, ySvc - 2, C.bus, { both: true });
    box(x, ySvc, sw, svcH, name, lines);
  });

  // The supervisor, beside the layers it starts.
  const top = yApps;
  const bottom = ySvc + svcH;
  s.rect(SX, top, SW, bottom - top, C.soft, C.accent, 12, 1.8);
  const cy = (top + bottom) / 2;
  s.text(SX + SW / 2, cy - 22, "Supervisor", { size: 22, weight: 700, anchor: "middle" });
  s.text(SX + SW / 2, cy + 4, "session", { size: 14, fill: C.accent, anchor: "middle", font: MONO });
  ["Starts, restarts and", "sandboxes everything", "to its right"].forEach((l, i) =>
    s.text(SX + SW / 2, cy + 34 + i * 20, l, { size: 14.5, fill: C.muted, anchor: "middle" }),
  );
  for (const y of [yRt + 45, yBus + 40, ySvc + svcH / 2]) s.arrow(SX + SW + 2, y, MX - 2, y, C.muted);

  box(SX, yOs, W - 80, 90, "Linux  ·  hardware", ["A small Buildroot image: GPU, input, sound, network, storage, USB"]);
  s.text(W / 2, H - 30, "Runs on macOS (hosted, for development), QEMU, Raspberry Pi 4 and Raspberry Pi 3B+", {
    size: 14,
    fill: C.muted,
    anchor: "middle",
  });
  return s.done();
}

// ---------------------------------------------------------------------------
// The detailed map: every service and app, by layer.

export function detailSvg(asOf: string): string {
  const W = 1600;
  const H = 1420;
  const X0 = 250; // content's left edge; each layer's label sits left of it
  const X1 = 1560;
  const s = new Svg(W, H);

  const band = (y: number, h: number, name: string, sub: string[]) => {
    s.rect(24, y, W - 48, h, C.band, "none", 12, 0);
    s.text(44, y + 30, name, { size: 18, weight: 700 });
    sub.forEach((t, i) => s.text(44, y + 52 + i * 18, t, { size: 12.5, fill: C.muted }));
  };
  // A card: bold name, its source path, then plain lines of description.
  const card = (x: number, y: number, w: number, h: number, name: string, path: string, lines: string[], size = 16) => {
    s.rect(x, y, w, h, C.panel);
    s.strip(x, y + 8, h - 16);
    s.text(x + 16, y + 26, name, { size, weight: 700 });
    s.text(x + w - 12, y + 26, path, { size: 11, fill: C.muted, anchor: "end", font: MONO });
    lines.forEach((l, i) => s.text(x + 16, y + 48 + i * 19, l, { size: 13, fill: C.muted }));
  };
  const note = (x: number, y: number, t: string) => s.text(x, y, t, { size: 12.5, fill: C.muted });

  s.text(24, 46, "Moxon — high-level architecture", { size: 28, weight: 700 });
  s.text(X1, 46, `as of ${asOf}`, { size: 13, fill: C.muted, anchor: "end", font: MONO });

  // ---- Apps ----
  const yApps = 76;
  band(yApps, 124, "Apps", ["TypeScript, written", "against moxonkit", "apps/*"]);
  const apps = [
    ["Editor", "Tasks", "Mail", "Contacts", "Music", "Photos", "Web", "Files"],
    ["Terminal", "Settings", "Database", "Reader", "Monitor", "Inspector", "Style Editor", "Gallery"],
  ];
  {
    const gap = 10;
    const cw = (X1 - X0 - gap * 7) / 8;
    apps.forEach((row, r) =>
      row.forEach((name, i) => {
        const x = X0 + i * (cw + gap);
        const y = yApps + 16 + r * 50;
        s.rect(x, y, cw, 40, C.panel);
        s.text(x + cw / 2, y + 25, name, { size: 14, weight: 600, anchor: "middle" });
      }),
    );
  }

  // ---- App runtime ----
  const yRt = 240;
  s.arrow(X0 + 655, yApps + 126, X0 + 655, yRt - 2, C.muted);
  note(X0 + 667, yApps + 149, "each app is its own process");
  band(yRt, 100, "App runtime", ["Runs one app and", "gives it the system's APIs"]);
  {
    const gap = 16;
    const cw = (X1 - X0 - gap * 2) / 3;
    card(X0, yRt + 12, cw, 76, "app-host", "crates/app-host", [
      "QuickJS (rquickjs) runs the app's TypeScript",
      "modules; the bus is its only way out",
    ]);
    card(X0 + cw + gap, yRt + 12, cw, 76, "moxonkit", "sdk/", [
      "Signals, windows and widgets, db queries and",
      "live queries, typed bus calls",
    ]);
    card(X0 + 2 * (cw + gap), yRt + 12, cw, 76, "App sandbox", "crates/sandbox", [
      "Network namespace · Landlock · seccomp,",
      "applied between fork and exec",
    ]);
  }

  // ---- Message bus ----
  const yBus = 380;
  s.arrow(X0 + 220, yRt + 102, X0 + 220, yBus - 2, C.bus, { both: true });
  note(X0 + 232, yRt + 125, "one bus connection per app");
  band(yBus, 96, "Message bus", ["Every request and", "event passes through it"]);
  s.rect(X0, yBus + 12, X1 - X0, 72, C.busSoft, C.bus, 10, 1.5);
  s.text(X0 + 18, yBus + 40, "busd", { size: 20, weight: 700 });
  s.text(X0 + 84, yBus + 40, "crates/busd", { size: 11, fill: C.muted, font: MONO });
  s.text(
    X0 + 18,
    yBus + 66,
    "Routes requests by service name · pub/sub · stamps every message with its sender · checks app permissions · passes file descriptors",
    { size: 13 },
  );
  s.text(X1 - 18, yBus + 40, "Unix socket · length-prefixed JSON frames · protocol + bus-client crates", {
    size: 12,
    fill: C.muted,
    anchor: "end",
    font: MONO,
  });

  // ---- System services ----
  const ySvc = 516;
  const svcH = 520;
  band(ySvc, svcH, "System services", ["Rust daemons; each", "claims a name on the bus", "crates/*"]);
  const compW = 400;
  const dbW = 330;
  const smallX = X0 + compW + 16 + dbW + 16;
  const smallW = (X1 - smallX - 12) / 2;
  const top = ySvc + 14;
  const innerH = svcH - 28;
  const busBottom = yBus + 96;
  for (const x of [X0 + compW / 2, X0 + compW + 16 + dbW / 2, smallX + smallW / 2, smallX + smallW * 1.5 + 12]) {
    s.arrow(x, busBottom + 2, x, top - 2, C.bus, { both: true });
  }
  card(
    X0,
    top,
    compW,
    innerH,
    "compositor",
    "crates/compositor",
    [
      "Owns the screen and input. Apps describe their",
      "windows; the compositor draws and drives them.",
      "",
      "• Scene graph, Taffy layout, the widget set",
      "• Text shaping with glyphon / cosmic-text",
      "• wgpu renderer with damage tracking",
      "• Window manager, workspaces, top bar",
      "• Trusted permission prompts",
      "• Terminal grid, web-page surfaces",
      "• Screen share (--share PORT)",
    ],
    18,
  );
  card(
    X0 + compW + 16,
    top,
    dbW,
    innerH,
    "dbd",
    "crates/db · dbd",
    [
      "The document store at the center:",
      "every app's data lives here, served",
      'on the bus as "db".',
      "",
      "• Loro CRDT documents in SQLite",
      "• Queries and live queries",
      "• Full-text search and links",
      "• Blobs, history, undo, restore points",
    ],
    18,
  );
  // Rows of one or two; a lone service takes the whole row. The two that draw
  // into surfaces sit at the bottom, by the side channel to the compositor.
  const small: [string, string][][] = [
    [["permd", "Grants and the audit log"], ["secretsd", "Encrypted secrets per owner"]],
    [["audiod", "Playback queue, mixing, ALSA"], ["importd", "USB / SMB files → documents"]],
    [["maild", "Gmail and Google contacts sync"], ["netd", "NetworkManager over D-Bus"]],
    [["btd", "Bluetooth pairing, over BlueZ"], ["feedd", "RSS feeds, fetched and read sandboxed"], ["weblited", "Simple web pages, no browser engine"]],
    [["ptyd", "Shells on pseudo-terminals"], ["sysmond", "CPU, memory, disk, GPU stats"]],
    [["backupd", "Backs the database up to USB drives"], ["videod", "H.264 on the hardware decoder"]],
    [["weatherd", "Places and weather, from Open-Meteo"], ["pdfd", "PDF pages, read by a sandboxed worker"]],
    [["speechd", "Text to speech, sherpa-onnx on the CPU"], ["sociald", "Posts to Bluesky; secrets in secretsd"]],
    [["synthd", "Synthesized sound effects, mixed by audiod"], ["modeld", "On-device models: OCR for scanned PDFs"]],
    [["passwordsd", "Website logins, locked by a passphrase"], ["printd", "AirPrint printers and the print queue"]],
    [["schedd", "Wakes apps at times they set (alarms)"], ["jellyfind", "A Jellyfin server's library → documents"]],
    [["spelld", "Spelling, with Hunspell dictionaries"]],
    [["browser-host", "Servo, drawing pages offscreen"], ["remoted", "Files on other machines, over SSH"]],
    [["zimd", "Offline wikis from ZIM files, sandboxed"], ["computersd", "Other computers' mouse and keyboard"]],
    [["chatd-imessage", "A Mac's messages, from computersd → documents"], ["chatd-matrix", "Matrix rooms → documents; secrets in secretsd"]],
  ];
  const gapY = 8;
  const ch = (innerH - gapY * (small.length - 1)) / small.length;
  small.forEach((row, r) =>
    row.forEach(([name, desc], i) => {
      const w = row.length === 1 ? smallW * 2 + 12 : smallW;
      const x = smallX + i * (smallW + 12);
      const y = top + r * (ch + gapY);
      s.rect(x, y, w, ch, C.panel);
      s.strip(x, y + 7, ch - 14);
      s.text(x + 14, y + 19, name, { size: 15, weight: 700 });
      s.text(x + 14, y + 36, desc, { size: 12.5, fill: C.muted });
    }),
  );
  // pdfd's and browser-host's pages reach the compositor as descriptors, not as JSON.
  {
    const y = ySvc + svcH + 10;
    const bottom = top + innerH;
    const px = smallX + smallW / 2;
    const bx = smallX + smallW * 1.5 + 12;
    const cx = X0 + compW - 60;
    const dash = `fill="none" stroke="${C.accent}" stroke-width="1.6" stroke-dasharray="6 4"`;
    s.add(`<path d="M ${px} ${bottom} L ${px} ${y}" ${dash}/>`);
    s.add(
      `<path d="M ${bx} ${bottom} L ${bx} ${y} L ${cx} ${y} L ${cx} ${bottom + 2}" ${dash} marker-end="url(#head-${C.accent.slice(1)})"/>`,
    );
    s.text((px + cx) / 2, y + 16, "PDF pages and web pages: memfd or dma-buf descriptors handed over the bus; the pixels never pass through it", {
      size: 12,
      fill: C.accent,
      anchor: "middle",
    });
  }

  // ---- Supervisor ----
  const ySes = 1086;
  band(ySes, 86, "Supervisor", ["First process", "after init"]);
  s.rect(X0, ySes + 14, X1 - X0, 56, C.panel);
  s.strip(X0, ySes + 24, 36);
  s.text(X0 + 16, ySes + 48, "session", { size: 18, weight: 700 });
  s.text(
    X0 + 110,
    ySes + 48,
    "Starts every service from session.conf · restarts what exits · makes each bus connection · launches apps in sandboxes · keeps the system log",
    { size: 13, fill: C.muted },
  );

  // ---- Platform ----
  const yPf = 1192;
  band(yPf, 96, "Platform", ["Linux, built with", "Buildroot (image/)"]);
  const plat: [string, string][] = [
    ["KMS / DRM + Mesa", "compositor, browser-host"],
    ["libinput + xkb", "compositor"],
    ["ALSA", "audiod"],
    ["NetworkManager", "netd (D-Bus)"],
    ["/data partition", "SQLite DB + blobs"],
    ["USB drives · SMB", "importd, backupd"],
    ["Read-only root", "A/B updates later"],
  ];
  {
    const gap = 10;
    const cw = (X1 - X0 - gap * (plat.length - 1)) / plat.length;
    plat.forEach(([name, who], i) => {
      const x = X0 + i * (cw + gap);
      s.rect(x, yPf + 14, cw, 68, C.panel);
      s.text(x + cw / 2, yPf + 42, name, { size: 14, weight: 600, anchor: "middle" });
      s.text(x + cw / 2, yPf + 63, who, { size: 12, fill: C.muted, anchor: "middle" });
    });
  }

  // ---- Targets ----
  const yT = 1308;
  band(yT, 64, "Runs on", ["Dev and device targets"]);
  const targets: [string, string][] = [
    ["macOS, hosted", "winit window · cargo run"],
    ["QEMU", "make qemu"],
    ["Raspberry Pi 4", "the main device"],
    ["Raspberry Pi 3B+", "make image-rpi3"],
  ];
  {
    const gap = 12;
    const cw = (X1 - X0 - gap * 3) / 4;
    targets.forEach(([name, sub], i) => {
      const x = X0 + i * (cw + gap);
      s.rect(x, yT + 12, cw, 40, C.soft);
      s.text(x + 16, yT + 37, name, { size: 14, weight: 700 });
      s.text(x + cw - 14, yT + 37, sub, { size: 12, fill: C.muted, anchor: "end", font: MONO });
    });
  }

  // ---- Legend ----
  {
    const y = H - 22;
    s.arrow(X0, y - 4, X0 + 40, y - 4, C.bus, { both: true });
    note(X0 + 50, y, "bus messages (request / reply, pub/sub)");
    s.arrow(X0 + 340, y - 4, X0 + 380, y - 4, C.accent, { dashed: true });
    note(X0 + 390, y, "descriptors handed over the bus");
    s.arrow(X0 + 640, y - 4, X0 + 680, y - 4, C.muted);
    note(X0 + 690, y, "runs inside");
    s.text(X1, y, "Every service and app talks only to busd; none connect to each other directly.", {
      size: 12.5,
      fill: C.muted,
      anchor: "end",
    });
  }
  return s.done();
}

// ---------------------------------------------------------------------------

function findChrome(): string {
  if (process.env.CHROME) return process.env.CHROME;
  const mac = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
  if (existsSync(mac)) return mac;
  for (const name of ["google-chrome", "chromium", "chromium-browser"]) {
    if (spawnSync("sh", ["-c", `command -v ${name}`]).status === 0) return name;
  }
  throw new Error("Chrome not found: set CHROME to its path, or pass --svg-only");
}

/** Screenshot an SVG at 2x with headless Chrome. */
function renderPng(chrome: string, svgPath: string, pngPath: string, width: number, height: number) {
  const dir = mkdtempSync(join(tmpdir(), "arch-diagrams-"));
  try {
    const html = join(dir, "page.html");
    writeFileSync(
      html,
      `<!DOCTYPE html><html><head><style>html,body{margin:0;background:${C.bg}}</style></head>` +
        `<body><img src="file://${svgPath}" width="${width}" height="${height}" style="display:block"></body></html>`,
    );
    const r = spawnSync(
      chrome,
      [
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        `--user-data-dir=${join(dir, "profile")}`,
        "--force-device-scale-factor=2",
        `--window-size=${width},${height}`,
        `--screenshot=${pngPath}`,
        `file://${html}`,
      ],
      { encoding: "utf8" },
    );
    if (r.status !== 0 || !existsSync(pngPath)) throw new Error(`Chrome failed on ${svgPath}:\n${r.stderr}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function svgSize(svg: string): [number, number] {
  const m = /width="(\d+)" height="(\d+)"/.exec(svg);
  if (!m) throw new Error("SVG has no size");
  return [Number(m[1]), Number(m[2])];
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const svgOnly = process.argv.includes("--svg-only");
  const asOf = new Date().toLocaleDateString("en-GB", { day: "numeric", month: "short", year: "numeric" });
  const diagrams: [string, string][] = [
    ["architecture-overview", overviewSvg()],
    ["architecture-diagram", detailSvg(asOf)],
  ];
  const chrome = svgOnly ? "" : findChrome();
  for (const [name, svg] of diagrams) {
    const svgPath = join(REPO, "docs", `${name}.svg`);
    writeFileSync(svgPath, svg);
    console.log(`wrote docs/${name}.svg`);
    if (svgOnly) continue;
    const [w, h] = svgSize(svg);
    renderPng(chrome, svgPath, join(REPO, "docs", `${name}.png`), w, h);
    console.log(`wrote docs/${name}.png`);
  }
}
