import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import http from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import tls from "node:tls";

import { endToEnd, Replay, startProxy, type Recorded } from "./page-replay.ts";

const recorded = (url: string, body: string, method = "GET"): Recorded => ({ method, url, status: 200, headers: {}, body });

test("an address asked for again gives its responses in order, then the last", () => {
  const r = new Replay([recorded("https://a.test/x", "1"), recorded("https://a.test/x", "2")]);
  assert.deepEqual([1, 2, 3].map(() => r.find("GET", "https://a.test/x")?.body), ["1", "2", "2"]);
  assert.equal(r.find("POST", "https://a.test/x"), undefined, "another method isn't the same request");
  assert.equal(r.find("GET", "https://a.test/y"), undefined);
});

test("a query that changes each time finds the one most like it", () => {
  const r = new Replay([recorded("https://a.test/ad?slot=1&t=100", "one"), recorded("https://a.test/ad?slot=2&t=101", "two")]);
  assert.equal(r.find("GET", "https://a.test/ad?slot=2&t=999")?.body, "two");
  assert.equal(r.find("GET", "https://a.test/ad")?.body, "one", "any is better than none");
});

test("headers of the connection are left out", () => {
  assert.deepEqual(endToEnd({ ":status": "200", connection: "close", "transfer-encoding": "chunked", etag: "x" }), { etag: "x" });
});

/** GET `url` through the proxy on `port`. */
function get(port: number, url: string): Promise<{ status: number; body: string }> {
  return new Promise((resolve, reject) => {
    http
      .get({ host: "127.0.0.1", port, path: url, headers: { host: new URL(url).host } }, (res) => {
        let body = "";
        res.on("data", (c: Buffer) => (body += c.toString()));
        res.on("end", () => resolve({ status: res.statusCode ?? 0, body }));
      })
      .on("error", reject);
  });
}

/** GET `path` of `host` over TLS through the proxy's CONNECT, whatever its certificate. */
function getTls(port: number, host: string, path: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const req = http.request({ host: "127.0.0.1", port, method: "CONNECT", path: `${host}:443` });
    req.on("error", reject);
    req.on("connect", (_res, socket) => {
      const secure = tls.connect({ socket, servername: host, rejectUnauthorized: false }, () => {
        secure.write(`GET ${path} HTTP/1.1\r\nHost: ${host}\r\nConnection: close\r\n\r\n`);
      });
      let text = "";
      secure.on("data", (c: Buffer) => (text += c.toString()));
      secure.on("end", () => resolve(text));
      secure.on("error", reject);
    });
    req.end();
  });
}

test("what was recorded is played back with the site gone", async () => {
  const dir = mkdtempSync(join(tmpdir(), "page-replay-test-"));
  try {
    let hits = 0;
    const site = http.createServer((_req, res) => res.end(`hit ${++hits}`));
    await new Promise<void>((resolve) => site.listen(0, "127.0.0.1", resolve));
    const address = site.address();
    assert.ok(address && typeof address === "object");
    const url = `http://127.0.0.1:${address.port}/page`;

    const record = await startProxy({ mode: "record", dir: join(dir, "r"), port: 0 });
    assert.deepEqual(await get(record.port, url), { status: 200, body: "hit 1" });
    record.close();
    site.close();
    await assert.rejects(startProxy({ mode: "record", dir: join(dir, "r"), port: 0 }), /already/);

    const misses: string[] = [];
    const replay = await startProxy({ mode: "replay", dir: join(dir, "r"), port: 0, onMiss: (u) => misses.push(u) });
    assert.deepEqual(await get(replay.port, url), { status: 200, body: "hit 1" });
    assert.equal((await get(replay.port, `${url}/other`)).status, 404);
    assert.match(await getTls(replay.port, "a.test", "/x"), /^HTTP\/1.1 404/);
    assert.deepEqual(misses, [`${url}/other`, "https://a.test/x"]);
    assert.deepEqual(replay.counts, { answered: 1, missed: 2, failed: 0 });
    replay.close();
  } finally {
    rmSync(dir, { recursive: true });
  }
});
