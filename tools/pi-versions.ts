// Earlier versions of what a dev device runs, kept on this Mac so the device needn't
// hold whole copies of itself (each about 0.9 GB).
//
//   node tools/pi-versions.ts save HOST [PORT] [--label TEXT] [--have PATH]...
//   node tools/pi-versions.ts list HOST
//   node tools/pi-versions.ts go-back HOST [PORT] VERSION [--session-conf]
//
// A version is every file in the device's /opt/idealos, or /opt/moxon on a system from
// after the rename (the programs and apps
// tools/deploy-to-pi and deploy-one push) and its /data/session.conf. deploy-to-pi
// saves one before it changes anything and one after. `save` asks the device for its
// files' SHA-256s and fetches only the ones not here; --have names files or folders on
// this Mac to look in first, so a deploy's own files aren't fetched back.
//
// go-back puts a version's files back, removes the ones it hasn't, and restarts
// session. It saves what's there first, so it can be undone the same way. It
// leaves /data/session.conf alone, which holds the person's own choices too, and says
// if it differs; --session-conf puts that back as well. The database isn't touched:
// an older dbd can't open one that a newer dbd has migrated (#685). A version from the
// other side of the rename doesn't fit the system, and is refused.
//
// Files are kept by their SHA-256. The newest version's are whole (zstd); an older
// version's are the difference from the file that replaced them, about a tenth of the
// size. So dropping the oldest version never touches a newer one. The last KEEP
// versions stay, in ~/.moxon/versions/HOST (or $PI_VERSIONS_DIR/HOST).
//
// Needs the exclusive lease to go back, a shared one to save (tools/pi-claim), and
// zstd (brew install zstd).
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, existsSync } from "node:fs";
import { mkdir, readdir, readFile, rename, rm, stat, statfs, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const REPO = resolve(import.meta.dirname, "..");
/** How many versions stay. */
export const KEEP = 5;
const CONF = "/data/session.conf";
/** Every file of a version: what's pushed to the overlay, but not half-pushed files or
 * deploy-one's .prev copies. The device's busybox has no stat, so a file's
 * permissions are the ones deploys give: 755 for a program, 644 for the rest. */
const LIST = `cd / && d=opt/moxon && { [ -d $d ] || d=opt/idealos; } && { find $d -type f ! -name '*.new' ! -name '*.prev'; [ ! -f ${CONF} ] || echo ${CONF.slice(1)}; } |
	while IFS= read -r f; do m=644; [ ! -x "$f" ] || m=755; echo "$m $(sha256sum "$f")"; done`;
const WINDOW = "--long=27";
/** How long a save may take before it gives up, so an unattended deploy goes on. */
const SAVE_LIMIT = 15 * 60_000;
/** Room a save leaves on this Mac. */
const LEAVE_FREE = 5e9;

/** One file on the device: where, its permissions, and its SHA-256. */
export interface Entry {
  path: string;
  mode: string;
  sha: string;
}

export interface Version {
  /** When it was saved, which names it. */
  name: string;
  label: string;
  files: Entry[];
}

/** How a file is kept: whole, or as the difference from `base`, a file also here. */
interface Kept {
  base?: string;
}

interface Index {
  versions: Version[];
  objects: Record<string, Kept>;
}

export async function shaOf(file: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(file)) hash.update(chunk as Buffer);
  return hash.digest("hex");
}

function zstd(args: string[]): Promise<void> {
  return new Promise((done, fail) => {
    // A runner started by launchd hasn't Homebrew's directory in its PATH.
    const env = { ...process.env, PATH: `${process.env.PATH ?? ""}:/opt/homebrew/bin:/usr/local/bin` };
    const p = spawn("zstd", ["-q", "-f", ...args], { env, stdio: ["ignore", "ignore", "pipe"] });
    let said = "";
    p.stderr.on("data", (d: Buffer) => (said += d.toString()));
    p.on("error", (e) => fail(new Error(`zstd: ${e.message} (brew install zstd)`)));
    p.on("close", (code) => (code === 0 ? done() : fail(new Error(`zstd: ${said.trim()}`))));
  });
}

/** Do `work` for each of `items`, a few at a time. */
async function each<T>(items: T[], work: (item: T) => Promise<void>): Promise<void> {
  const left = [...items];
  await Promise.all(
    Array.from({ length: 4 }, async () => {
      for (let item = left.shift(); item !== undefined; item = left.shift()) await work(item);
    }),
  );
}

/** One device's versions, in `dir`. */
export class Versions {
  readonly dir: string;
  index: Index = { versions: [], objects: {} };

  private constructor(dir: string) {
    this.dir = dir;
  }

  static async open(dir: string): Promise<Versions> {
    const v = new Versions(dir);
    await mkdir(join(dir, "objects"), { recursive: true });
    // Left by a save cut short.
    await rm(v.tmp(""), { recursive: true, force: true });
    await mkdir(v.tmp(""));
    if (existsSync(join(dir, "index.json"))) {
      v.index = JSON.parse(await readFile(join(dir, "index.json"), "utf8")) as Index;
    }
    return v;
  }

  tmp(name: string): string {
    return join(this.dir, "tmp", name);
  }

  has(sha: string): boolean {
    return sha in this.index.objects;
  }

  private object(sha: string, kept: Kept): string {
    return join(this.dir, "objects", kept.base ? `${sha}.from-${kept.base}` : sha);
  }

  /** Keep the file at `file`, whole. */
  async add(file: string, sha: string): Promise<void> {
    const tmp = this.tmp(`${sha}.zst`);
    await zstd(["-6", file, "-o", tmp]);
    await rename(tmp, this.object(sha, {}));
    this.index.objects[sha] = {};
  }

  /** Write file `sha` to `to`, checked. */
  async read(sha: string, to: string): Promise<void> {
    const kept = this.index.objects[sha];
    if (!kept) throw new Error(`file ${sha} isn't here`);
    if (kept.base) {
      const base = `${to}.base`;
      await this.read(kept.base, base);
      await zstd(["-d", WINDOW, `--patch-from=${base}`, this.object(sha, kept), "-o", to]);
      await rm(base);
    } else {
      await zstd(["-d", this.object(sha, kept), "-o", to]);
    }
    if ((await shaOf(to)) !== sha) throw new Error(`file ${sha} is damaged here`);
  }

  /** Add a version whose files are all here, make the one before it differences from it,
   * and drop what's older than the last KEEP. */
  async commit(version: Version): Promise<void> {
    const missing = version.files.find((f) => !this.has(f.sha));
    if (missing) throw new Error(`${missing.path} wasn't kept`);
    const before = this.index.versions.at(-1);
    this.index.versions.push(version);
    await this.write();
    if (before) await this.shrink(before, version);
    await this.prune();
  }

  /** Keep `old`'s files as differences from those `next` has at the same paths. */
  private async shrink(old: Version, next: Version): Promise<void> {
    const now = new Map(next.files.map((f) => [f.path, f.sha]));
    const inNext = new Set(now.values());
    const work = new Map<string, string>();
    for (const { path, sha } of old.files) {
      const base = now.get(path);
      // What the newest version uses stays whole, so no chain of differences loops.
      if (base && !inNext.has(sha) && !this.index.objects[sha]?.base) work.set(sha, base);
    }
    await each([...work], async ([sha, base]) => {
      if (this.index.objects[base]?.base) return;
      const [was, from] = [this.tmp(`${sha}.was`), this.tmp(`${sha}.next`)];
      const [patch, back] = [this.tmp(`${sha}.patch`), this.tmp(`${sha}.back`)];
      await this.read(sha, was);
      await this.read(base, from);
      await zstd(["-6", WINDOW, `--patch-from=${from}`, was, "-o", patch]);
      await zstd(["-d", WINDOW, `--patch-from=${from}`, patch, "-o", back]);
      const whole = this.object(sha, {});
      const smaller = (await stat(patch)).size < (await stat(whole)).size;
      if (smaller && (await shaOf(back)) === sha) {
        await rename(patch, this.object(sha, { base }));
        this.index.objects[sha] = { base };
      }
      await each([was, from, patch, back], (f) => rm(f, { force: true }));
    });
    // The whole ones go only once the index says how to do without them.
    await this.write();
    await this.sweep();
  }

  private async prune(): Promise<void> {
    this.index.versions = this.index.versions.slice(-KEEP);
    const needed = new Set<string>();
    for (const { sha } of this.index.versions.flatMap((v) => v.files)) {
      for (let s: string | undefined = sha; s && !needed.has(s); s = this.index.objects[s]?.base) needed.add(s);
    }
    for (const sha of Object.keys(this.index.objects)) if (!needed.has(sha)) delete this.index.objects[sha];
    await this.write();
    await this.sweep();
  }

  /** Delete the files in objects/ that the index doesn't name. */
  private async sweep(): Promise<void> {
    const named = new Set(Object.entries(this.index.objects).map(([sha, kept]) => this.object(sha, kept)));
    const there = (await readdir(join(this.dir, "objects"))).map((f) => join(this.dir, "objects", f));
    await each(there.filter((f) => !named.has(f)), (f) => rm(f));
  }

  private async write(): Promise<void> {
    await writeFile(this.tmp("index.json"), JSON.stringify(this.index));
    await rename(this.tmp("index.json"), join(this.dir, "index.json"));
  }

  async bytes(): Promise<number> {
    let sum = 0;
    for (const f of await readdir(join(this.dir, "objects"))) sum += (await stat(join(this.dir, "objects", f))).size;
    return sum;
  }
}

/** The shells talking to the device now. */
const running = new Set<number>();
process.on("exit", () => {
  for (const pid of running) {
    try {
      process.kill(-pid);
    } catch {
      // It has just ended.
    }
  }
});

/** The device, through tools/_device.sh. */
class Device {
  readonly host: string;
  readonly port: string;

  constructor(host: string, port: string) {
    this.host = host;
    this.port = port;
  }

  /** Run `script` after _device.sh in a shell here, with files as its stdin and stdout. */
  private shell(script: string, args: string[], files: { from?: string; to?: string } = {}): Promise<string> {
    const redirect = `${files.from ? ' <"$FROM"' : " </dev/null"}${files.to ? ' >"$TO"' : ""}`;
    return new Promise((done, fail) => {
      const p = spawn("sh", ["-c", `set -eu\n. "$REPO/tools/_device.sh"\n{ ${script}\n}${redirect}`, "pi-versions", ...args], {
        env: { ...process.env, REPO, HOST: this.host, PORT: this.port, FROM: files.from ?? "", TO: files.to ?? "" },
        stdio: ["ignore", "pipe", "pipe"],
        detached: true, // a group of its own, so giving up ends its ssh too
      });
      running.add(p.pid!);
      let [out, err] = ["", ""];
      p.stdout.on("data", (d: Buffer) => (out += d.toString()));
      p.stderr.on("data", (d: Buffer) => (err += d.toString()));
      p.on("error", fail);
      p.on("close", () => running.delete(p.pid!));
      p.on("close", (code) => (code === 0 ? done(out) : fail(new Error(`${out}${err}`.trim() || `status ${code}`))));
    });
  }

  lease(kind: "exclusive" | "shared"): Promise<string> {
    return this.shell(`require_lease ${kind}`, []);
  }

  run(command: string, files?: { from?: string; to?: string }): Promise<string> {
    return this.shell('remote "$1"', [command], files);
  }

  async files(): Promise<Entry[]> {
    const lines = (await this.run(LIST)).split("\n").filter(Boolean);
    const files = lines.map((line) => {
      const m = /^([0-7]{3,4}) ([0-9a-f]{64}) [ *](.+)$/.exec(line);
      if (!m) throw new Error(`the device said ${JSON.stringify(line)}, not a file's SHA-256`);
      return { mode: m[1]!, sha: m[2]!, path: `/${m[3]!}` };
    });
    if (!files.length) throw new Error("nothing has been deployed to the device since its image: nothing to save");
    return files.sort((a, b) => (a.path < b.path ? -1 : 1));
  }
}

const quote = (s: string) => `'${s.replaceAll("'", "'\\''")}'`;
const mb = (bytes: number) => `${Math.round(bytes / 1e6)} MB`;
const same = (a: Entry[], b: Entry[]) => JSON.stringify(a) === JSON.stringify(b);

/** Every file under `path`, or itself. */
async function under(path: string): Promise<string[]> {
  if (!existsSync(path)) return [];
  if (!(await stat(path)).isDirectory()) return [path];
  const found = await readdir(path, { recursive: true, withFileTypes: true });
  return found.filter((f) => f.isFile()).map((f) => join(f.parentPath, f.name));
}

async function save(device: Device, versions: Versions, label: string, have: string[]): Promise<Entry[]> {
  const files = await device.files();
  const last = versions.index.versions.at(-1);
  if (last && same(last.files, files)) {
    console.log(`Version ${last.name} (${last.label}) is what ${device.host} has: nothing to save.`);
    return files;
  }
  const disk = await statfs(versions.dir);
  if (disk.bavail * disk.bsize < LEAVE_FREE) throw new Error(`this Mac has less than ${mb(LEAVE_FREE)} free: not saving`);
  const missing = new Map(files.filter((f) => !versions.has(f.sha)).map((f) => [f.sha, f.path]));
  for (const file of missing.size ? (await Promise.all(have.map(under))).flat() : []) {
    const sha = await shaOf(file);
    if (missing.delete(sha)) await versions.add(file, sha);
  }
  let fetched = 0;
  await each([...missing], async ([sha, path]) => {
    const tmp = versions.tmp(`${sha}.fetched`);
    await device.run(`gzip -1 -c ${quote(path)}`, { to: `${tmp}.gz` });
    await sh('gunzip -c <"$1" >"$2"', `${tmp}.gz`, tmp);
    if ((await shaOf(tmp)) !== sha) throw new Error(`${path} changed while it was fetched: try again`);
    await versions.add(tmp, sha);
    fetched += 1;
    await each([tmp, `${tmp}.gz`], (f) => rm(f));
  });
  const now = new Date().toISOString().slice(0, 19).replaceAll(":", "");
  let name = now;
  for (let n = 2; versions.index.versions.some((v) => v.name === name); n++) name = `${now}-${n}`;
  await versions.commit({ name, label, files });
  console.log(
    `Saved ${device.host}'s version ${name} (${label}): ${files.length} files, ${fetched} fetched. ` +
      `${versions.index.versions.length} versions take ${mb(await versions.bytes())} here.`,
  );
  return files;
}

/** Run a line of shell here with `args`. */
function sh(line: string, ...args: string[]): Promise<void> {
  return new Promise((done, fail) => {
    const p = spawn("sh", ["-c", line, "sh", ...args], { stdio: "ignore" });
    p.on("error", fail);
    p.on("close", (code) => (code === 0 ? done() : fail(new Error(`${line}: status ${code}`))));
  });
}

async function goBack(device: Device, versions: Versions, name: string, withConf: boolean): Promise<void> {
  const to = versions.index.versions.find((v) => v.name === name);
  if (!to) throw new Error(`no version ${name} here: tools/pi-versions.ts list ${device.host}`);
  // Everything is unpacked and checked before the device is touched. Read before
  // saving what's there, which could drop this version, the oldest.
  const there = new Map((await device.files()).map((f) => [f.path, f]));
  const folder = (paths: Iterable<string>) => [...paths].find((p) => p.startsWith("/opt/"))?.split("/")[2];
  const [here, its] = [folder(there.keys()), folder(to.files.map((f) => f.path))];
  if (here !== its) {
    throw new Error(`${name} is for a system with /opt/${its}, and ${device.host} has /opt/${here}: go back with tools/update-pi --restore`);
  }
  const wanted = to.files.filter((f) => f.path !== CONF || withConf);
  const changed = wanted.filter((f) => there.get(f.path)?.sha !== f.sha || there.get(f.path)?.mode !== f.mode);
  const unpacked = new Map([...new Set(changed.map((f) => f.sha))].map((sha) => [sha, versions.tmp(`${sha}.unpacked`)]));
  await each([...unpacked], ([sha, file]) => versions.read(sha, file));
  await save(device, versions, `before going back to ${name}`, []);

  // One file at a time, as deploy-to-pi does: the device may not have room for all of
  // them twice. Each is checked before it replaces what's there. Cut short, the same
  // command carries on.
  const packed = versions.tmp("packed.gz");
  for (const f of changed) {
    const [p, next] = [quote(f.path), quote(`${f.path}.new`)];
    await sh('gzip -1 -c <"$1" >"$2"', unpacked.get(f.sha)!, packed);
    await device.run(
      `mkdir -p "$(dirname ${p})" && gunzip -c >${next} && chmod ${f.mode} ${next} && ` +
        `[ "$(sha256sum <${next} | cut -d' ' -f1)" = ${f.sha} ] && mv ${next} ${p}`,
      { from: packed },
    );
  }
  const kept = new Set(to.files.map((f) => f.path));
  const extra = [...there.keys()].filter((p) => p !== CONF && !kept.has(p));
  if (extra.length) {
    await writeFile(versions.tmp("extra.sh"), extra.map((p) => `rm -f ${quote(p)}\n`).join(""));
    await device.run("sh -s", { from: versions.tmp("extra.sh") });
  }
  await device.run("kill $(pidof session)");
  console.log(`${device.host} is back to ${name} (${to.label}): ${changed.length} files put back, ${extra.length} removed.`);
  const conf = to.files.find((f) => f.path === CONF);
  if (!withConf && conf && conf.sha !== there.get(CONF)?.sha) {
    console.log(`${CONF} has changed since that version and was left as it is; --session-conf puts it back too.`);
  }
}

const USAGE = `usage: node tools/pi-versions.ts save HOST [PORT] [--label TEXT] [--have PATH]...
       node tools/pi-versions.ts list HOST
       node tools/pi-versions.ts go-back HOST [PORT] VERSION [--session-conf]`;

async function main(args: string[]): Promise<void> {
  const [plain, have]: [string[], string[]] = [[], []];
  let [label, withConf] = ["saved by hand", false];
  for (let i = 0; i < args.length; i++) {
    const a = args[i]!;
    if (a === "--label" || a === "--have") {
      const value = args[++i];
      if (!value) throw new Error(USAGE);
      if (a === "--label") label = value;
      else have.push(value);
    } else if (a === "--session-conf") withConf = true;
    else if (a.startsWith("--")) throw new Error(USAGE);
    else plain.push(a);
  }
  const [action, host, ...rest] = plain;
  if (!action || !host || !/^[A-Za-z0-9._:-]+$/.test(host)) throw new Error(USAGE);
  const port = /^\d{1,5}$/.test(rest[0] ?? "") ? rest.shift()! : "22";
  const root = process.env.PI_VERSIONS_DIR ?? join(homedir(), ".moxon/versions");
  const versions = await Versions.open(join(root, host));
  const device = new Device(host, port);
  if (action === "save" && !rest.length) {
    await device.lease("shared");
    const limit = setTimeout(() => {
      console.error(`pi-versions: gave up saving after ${SAVE_LIMIT / 60_000} minutes`);
      process.exit(1);
    }, SAVE_LIMIT);
    limit.unref(); // a save that has failed ends at once
    await save(device, versions, label, have);
  } else if (action === "list" && !rest.length) {
    for (const v of versions.index.versions) console.log(`${v.name}  ${v.label}`);
    console.log(`${versions.index.versions.length} versions, ${mb(await versions.bytes())}`);
  } else if (action === "go-back" && rest.length === 1) {
    await device.lease("exclusive");
    await goBack(device, versions, rest[0]!, withConf);
  } else throw new Error(USAGE);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main(process.argv.slice(2)).catch((e: Error) => {
    console.error(`pi-versions: ${e.message}`);
    process.exitCode = 1;
  });
}
