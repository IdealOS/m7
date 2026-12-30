// A proxy that records what a browser fetches, or plays it back, so that a page
// that changes by the minute is the same for every benchmark run.
//
//   node tools/page-replay.ts record DIR [PORT]   fetch from the web, and keep it in DIR
//   node tools/page-replay.ts replay DIR [PORT]   answer from DIR alone; what isn't there is a 404
//
// It listens on this machine only (127.0.0.1, port 8099): tools/pi-servo-bench
// reaches it from the Pi through its SSH connection. HTTPS is opened up with a
// certificate made for the run, so the browser must accept any (`browser-host
// --bench --proxy` does), and nobody should sign in to anything through it.
//
// DIR/index.jsonl has a line for each response, and DIR/bodies/ the bodies, as they
// came (compressed). On SIGTERM or SIGINT it prints a line saying how it went.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import http, { type IncomingHttpHeaders, type OutgoingHttpHeaders } from "node:http";
import http2 from "node:http2";
import https from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Socket } from "node:net";
import type { Readable } from "node:stream";

export interface Recorded {
  method: string;
  url: string;
  status: number;
  headers: OutgoingHttpHeaders;
  /** The body's file name in bodies/, its SHA-256. */
  body: string;
}

/** Headers about one connection, not the response; HTTP/2 refuses them. */
const HOP = new Set(["connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade", "te", "trailer", "http2-settings"]);

export function endToEnd(headers: IncomingHttpHeaders): OutgoingHttpHeaders {
  return Object.fromEntries(
    Object.entries(headers).filter(([k, v]) => v !== undefined && !k.startsWith(":") && !HOP.has(k)),
  );
}

/** Finds the recorded response for a request. */
export class Replay {
  private byUrl = new Map<string, Recorded[]>();
  private byPath = new Map<string, Recorded[]>();
  private served = new Map<string, number>();

  constructor(records: Recorded[]) {
    const add = (map: Map<string, Recorded[]>, key: string, r: Recorded) => {
      const list = map.get(key);
      if (list) list.push(r);
      else map.set(key, [r]);
    };
    for (const r of records) {
      add(this.byUrl, `${r.method} ${r.url}`, r);
      add(this.byPath, `${r.method} ${withoutQuery(r.url)}`, r);
    }
  }

  /**
   * The same address gives its responses in the order they came, then the last one
   * again. An address with a new query (a time or a random number in it) gives the
   * recorded one at that path whose query has most in common with it.
   */
  find(method: string, url: string): Recorded | undefined {
    const key = `${method} ${url}`;
    const same = this.byUrl.get(key);
    if (same) {
      const n = this.served.get(key) ?? 0;
      this.served.set(key, n + 1);
      return same[Math.min(n, same.length - 1)];
    }
    const wanted = new Set(new URL(url).searchParams.toString().split("&"));
    let best: Recorded | undefined;
    let most = -1;
    for (const r of this.byPath.get(`${method} ${withoutQuery(url)}`) ?? []) {
      const common = new URL(r.url).searchParams.toString().split("&").filter((p) => wanted.has(p)).length;
      if (common > most) [best, most] = [r, common];
    }
    return best;
  }
}

const withoutQuery = (url: string): string => url.split("?", 1)[0];

export function load(dir: string): Recorded[] {
  return readFileSync(join(dir, "index.jsonl"), "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line) as Recorded);
}

async function bytes(stream: Readable): Promise<Buffer> {
  const chunks: Buffer[] = [];
  for await (const chunk of stream) chunks.push(chunk as Buffer);
  return Buffer.concat(chunks);
}

interface Answer {
  status: number;
  headers: OutgoingHttpHeaders;
  body: Buffer;
}

function fetchUpstream(method: string, url: string, headers: OutgoingHttpHeaders, body: Buffer): Promise<Answer> {
  return new Promise((resolve, reject) => {
    const send = url.startsWith("https:") ? https.request : http.request;
    const req = send(url, { method, headers, timeout: 20_000 }, (res) => {
      bytes(res).then(
        (b) => resolve({ status: res.statusCode ?? 502, headers: endToEnd(res.headers), body: b }),
        reject,
      );
    });
    req.on("timeout", () => req.destroy(new Error("timed out")));
    req.on("error", reject);
    req.end(body);
  });
}

export interface Counts {
  answered: number;
  missed: number;
  failed: number;
}

export interface ProxyOptions {
  mode: "record" | "replay";
  dir: string;
  port: number;
  /** Called with each address a replay has nothing for, and each fetch that failed. */
  onMiss?: (url: string) => void;
}

/** Start the proxy; resolves once it listens, to its port, what it did, and a way to stop it. */
export async function startProxy(o: ProxyOptions): Promise<{ port: number; counts: Counts; close: () => void }> {
  const counts: Counts = { answered: 0, missed: 0, failed: 0 };
  const index = join(o.dir, "index.jsonl");
  const bodies = join(o.dir, "bodies");
  let replay: Replay | undefined;
  if (o.mode === "replay") replay = new Replay(load(o.dir));
  else {
    if (existsSync(index)) throw new Error(`${o.dir} has a recording already`);
    mkdirSync(bodies, { recursive: true });
    writeFileSync(index, "");
  }

  async function answer(method: string, url: string, headers: IncomingHttpHeaders, body: Buffer): Promise<Answer> {
    if (replay) {
      const r = replay.find(method, url);
      if (r) {
        counts.answered++;
        return { status: r.status, headers: r.headers, body: readFileSync(join(bodies, r.body)) };
      }
      counts.missed++;
      o.onMiss?.(url);
      return { status: 404, headers: {}, body: Buffer.alloc(0) };
    }
    try {
      const got = await fetchUpstream(method, url, { ...endToEnd(headers), host: new URL(url).host }, body);
      const name = createHash("sha256").update(got.body).digest("hex");
      writeFileSync(join(bodies, name), got.body);
      const record: Recorded = { method, url, status: got.status, headers: got.headers, body: name };
      appendFileSync(index, JSON.stringify(record) + "\n");
      counts.answered++;
      return got;
    } catch {
      counts.failed++;
      o.onMiss?.(url);
      return { status: 502, headers: {}, body: Buffer.alloc(0) };
    }
  }

  // The parts of a request and response that HTTP/1 and HTTP/2 share.
  type Req = Readable & { method?: string; url?: string; headers: IncomingHttpHeaders };
  type Res = { writeHead(status: number, headers: OutgoingHttpHeaders): unknown; end(body?: Buffer): unknown };
  async function handle(req: Req, res: Res, scheme: "http" | "https"): Promise<void> {
    const host = req.headers[":authority"] ?? req.headers.host ?? "";
    const path = req.url ?? "/";
    const url = path.startsWith("http://") ? path : `${scheme}://${String(host).replace(/:443$/, "")}${path}`;
    const got = await answer(req.method ?? "GET", url, req.headers, await bytes(req));
    const bodiless = req.method === "HEAD" || got.status === 204 || got.status === 304;
    // The length is the stored body's: a HEAD's or a chunked response's header may differ.
    res.writeHead(got.status, bodiless ? got.headers : { ...got.headers, "content-length": got.body.length });
    res.end(bodiless ? undefined : got.body);
  }
  const guarded = (scheme: "http" | "https") => (req: Req, res: Res) => {
    // A browser that goes away part way through is no failure of ours.
    handle(req, res, scheme).catch(() => {});
  };

  const certs = mkdtempSync(join(tmpdir(), "page-replay-"));
  const [key, cert] = [join(certs, "key.pem"), join(certs, "cert.pem")];
  execFileSync(
    "openssl",
    ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
      "-subj", "/CN=page-replay", "-keyout", key, "-out", cert],
    { stdio: "ignore" },
  );
  const tls = http2.createSecureServer({ key: readFileSync(key), cert: readFileSync(cert), allowHTTP1: true });
  rmSync(certs, { recursive: true });
  tls.on("request", guarded("https"));
  tls.on("sessionError", () => {});
  tls.on("tlsClientError", () => {});

  const sockets = new Set<Socket>();
  const proxy = http.createServer(guarded("http"));
  proxy.on("connection", (s: Socket) => {
    sockets.add(s);
    s.on("close", () => sockets.delete(s));
    s.on("error", () => {});
  });
  proxy.on("connect", (_req, socket: Socket) => {
    socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
    tls.emit("connection", socket);
  });
  await new Promise<void>((resolve, reject) => {
    proxy.once("error", reject);
    proxy.listen(o.port, "127.0.0.1", resolve);
  });
  const address = proxy.address();
  return {
    port: typeof address === "object" && address ? address.port : o.port,
    counts,
    close: () => {
      proxy.close();
      for (const s of sockets) s.destroy();
    },
  };
}

if (import.meta.main) {
  const [mode, dir, port] = process.argv.slice(2);
  if ((mode !== "record" && mode !== "replay") || !dir) {
    console.error("usage: node tools/page-replay.ts record|replay DIR [PORT]");
    process.exit(2);
  }
  const p = await startProxy({ mode, dir, port: Number(port ?? 8099), onMiss: (url) => console.error(`- ${url}`) });
  console.log(`page-replay: ${mode} on 127.0.0.1:${p.port}`);
  const stop = () => {
    p.close();
    console.log(`page-replay: ${JSON.stringify(p.counts)}`);
    process.exit(0);
  };
  process.on("SIGTERM", stop);
  process.on("SIGINT", stop);
}
