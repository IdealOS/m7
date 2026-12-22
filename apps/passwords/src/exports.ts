// Reading what other password managers export: Apple Passwords, Chrome (and Edge,
// Brave, …), Firefox, Bitwarden and 1Password. Which one a file is from is told by
// its columns. Kept free of the UI so the tests can run it in Node.

import type { LoginToImport, SavedLogin } from "@idealos/sdk";
import { hostOf, siteOf } from "./logins.ts";

/** What a file of logins holds. */
export interface Export {
  /** The manager it's from. */
  from: string;
  logins: LoginToImport[];
  /** Logins with no password (a passkey alone, say), left out. */
  noPassword: number;
  /** Things that aren't logins (cards, notes, …), left out. */
  notLogins: number;
}

/** A file that can't be read, and why, for people. */
export class ExportError extends Error {}

/** The rows of a CSV file (RFC 4180): fields may be quoted, and then hold commas,
 * line breaks and doubled quotes. Empty lines are passed over. */
export function parseCsv(text: string): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let field = "";
  let quoted = false;
  const endField = () => {
    row.push(field);
    field = "";
  };
  const endRow = () => {
    endField();
    if (row.length > 1 || row[0] !== "") rows.push(row);
    row = [];
  };
  for (let i = text.startsWith("\uFEFF") ? 1 : 0; i < text.length; i++) {
    const c = text[i]!;
    if (quoted) {
      if (c !== '"') field += c;
      else if (text[i + 1] === '"') {
        field += '"';
        i++;
      } else quoted = false;
    } else if (c === '"' && field === "") quoted = true;
    else if (c === ",") endField();
    else if (c === "\n") endRow();
    else if (c === "\r" && text[i + 1] === "\n") continue;
    else field += c;
  }
  if (quoted) throw new ExportError("The file ends in the middle of a login, so some of it is missing. Export it again.");
  if (field !== "" || row.length > 0) endRow();
  return rows;
}

/** Which column holds what, by its lower-case name; the first there is counts. */
interface Format {
  from: string;
  /** Columns only this manager's exports have, all of them. */
  marks: string[];
  title: string[];
  url: string;
  username: string;
  password: string;
  notes: string[];
  otp?: string;
  /** When the password was changed, in ms since 1970. */
  modified?: string;
}

/** Tried in order: the more particular ones first. */
const FORMATS: Format[] = [
  {
    from: "Bitwarden",
    marks: ["login_uri", "login_username", "login_password"],
    title: ["name"],
    url: "login_uri",
    username: "login_username",
    password: "login_password",
    notes: ["notes"],
    otp: "login_totp",
  },
  {
    from: "Firefox",
    marks: ["url", "username", "password", "httprealm", "formactionorigin"],
    title: [],
    url: "url",
    username: "username",
    password: "password",
    notes: [],
    modified: "timepasswordchanged",
  },
  {
    from: "1Password",
    marks: ["title", "url", "username", "password", "favorite", "archived"],
    title: ["title"],
    url: "url",
    username: "username",
    password: "password",
    notes: ["notes"],
    otp: "otpauth",
  },
  {
    from: "Apple Passwords",
    marks: ["title", "url", "username", "password"],
    title: ["title"],
    url: "url",
    username: "username",
    password: "password",
    notes: ["notes"],
    otp: "otpauth",
  },
  {
    from: "Chrome",
    marks: ["name", "url", "username", "password"],
    title: ["name"],
    url: "url",
    username: "username",
    password: "password",
    notes: ["note", "notes"],
  },
];

/** A one-time-code setup as an `otpauth:` address; some keep the bare secret. */
function otpOf(text: string, title: string): string | null {
  const t = text.trim();
  if (t === "") return null;
  if (t.includes("://")) return t;
  return `otpauth://totp/${encodeURIComponent(title || "Login")}?secret=${encodeURIComponent(t.replace(/\s+/g, ""))}`;
}

/** Apple's titles say the username too: "github.com (rosa)". */
function titleOf(title: string, username: string): string {
  const t = title.trim();
  const tail = ` (${username})`;
  return username && t.endsWith(tail) ? t.slice(0, -tail.length) : t;
}

/** The websites among `urls`; an app's address (`android://…`) isn't one. */
function originsOf(urls: string[]): string[] {
  return [...new Set(urls.flatMap((u) => siteOf(u) ?? []))];
}

/** One login for each title, username and password: exports often have a row for
 * each website of a login. */
function combined(logins: LoginToImport[]): LoginToImport[] {
  const out = new Map<string, LoginToImport>();
  for (const l of logins) {
    const title = l.title || hostOf(l.origins?.[0] ?? "");
    const key = JSON.stringify([title, l.username, l.password]);
    const had = out.get(key);
    if (!had) {
      out.set(key, l);
      continue;
    }
    had.origins = [...new Set([...(had.origins ?? []), ...(l.origins ?? [])])];
    if (l.notes && l.notes !== had.notes) had.notes = had.notes ? `${had.notes}\n${l.notes}` : l.notes;
    had.otp ??= l.otp;
    if (l.modified && l.modified > (had.modified ?? 0)) had.modified = l.modified;
  }
  return [...out.values()];
}

function readCsv(text: string): Export {
  const [head, ...rows] = parseCsv(text);
  const columns = (head ?? []).map((c) => c.trim().toLowerCase());
  const format = FORMATS.find((f) => f.marks.every((m) => columns.includes(m)));
  if (!format) throw new ExportError("This isn't an export of passwords from Apple Passwords, Chrome, Firefox, Bitwarden or 1Password.");
  const logins: LoginToImport[] = [];
  let noPassword = 0;
  let notLogins = 0;
  for (const row of rows) {
    const at = (name: string | undefined) => (name === undefined ? "" : (row[columns.indexOf(name)] ?? ""));
    const type = format.from === "Bitwarden" ? at("type") : "login";
    const url = at(format.url);
    // Firefox keeps its own account's keys among the passwords.
    if ((type !== "login" && type !== "") || url.startsWith("chrome://")) {
      notLogins++;
      continue;
    }
    const password = at(format.password);
    if (password === "") {
      noPassword++;
      continue;
    }
    const username = at(format.username);
    const title = titleOf(format.title.map(at).find((t) => t !== "") ?? "", username);
    const modified = Number(at(format.modified));
    // Bitwarden puts a login's addresses in one field.
    const urls = format.from === "Bitwarden" ? url.split(/,(?=\s*(?:[a-z][a-z0-9+.-]*:\/\/|[^/?#]+$))/i) : [url];
    logins.push({
      title,
      origins: originsOf(urls),
      username,
      password,
      notes: format.notes.map(at).find((t) => t !== "") ?? "",
      otp: otpOf(at(format.otp), title),
      modified: Number.isSafeInteger(modified) && modified > 0 ? modified : null,
    });
  }
  return { from: format.from, logins: combined(logins), noPassword, notLogins };
}

/** The parts of Bitwarden's JSON export that are read. */
interface BitwardenItem {
  type?: number;
  name?: string | null;
  notes?: string | null;
  creationDate?: string | null;
  login?: {
    uris?: { uri?: string | null }[] | null;
    username?: string | null;
    password?: string | null;
    totp?: string | null;
    passwordRevisionDate?: string | null;
  } | null;
}

function readBitwarden(text: string): Export {
  let file: { encrypted?: boolean; items?: BitwardenItem[] };
  try {
    file = JSON.parse(text) as typeof file;
  } catch {
    throw new ExportError("The file isn't whole, or isn't JSON. Export it again.");
  }
  if (file?.encrypted) throw new ExportError("This Bitwarden export is encrypted. Export it again as “.json”, not “.json (Encrypted)”.");
  if (!Array.isArray(file?.items)) throw new ExportError("This JSON file isn't a Bitwarden export.");
  const logins: LoginToImport[] = [];
  let noPassword = 0;
  let notLogins = 0;
  for (const item of file.items) {
    const l = item?.login;
    if (item?.type !== 1 || !l) {
      notLogins++;
      continue;
    }
    if (!l.password) {
      noPassword++;
      continue;
    }
    const title = (item.name ?? "").trim();
    const modified = Date.parse(l.passwordRevisionDate ?? item.creationDate ?? "");
    logins.push({
      title,
      origins: originsOf((l.uris ?? []).map((u) => u?.uri ?? "")),
      username: l.username ?? "",
      password: l.password,
      notes: item.notes ?? "",
      otp: otpOf(l.totp ?? "", title),
      modified: Number.isNaN(modified) ? null : modified,
    });
  }
  return { from: "Bitwarden", logins: combined(logins), noPassword, notLogins };
}

/** Read an export; an {@link ExportError} says why it can't be. */
export function readExport(text: string): Export {
  return /^\uFEFF?\s*[{[]/.test(text) ? readBitwarden(text) : readCsv(text);
}

/** Whether a file might be an export, by its name. */
export function maybeExport(name: string): boolean {
  return /\.(csv|json)$/i.test(name);
}

/** `logins` as Chrome writes them, which every other manager reads: a row for each
 * website of a login. Chrome has no column for one-time-code setups. */
export function toChromeCsv(logins: readonly SavedLogin[]): string {
  const cell = (s: string) => (/[",\r\n]|^\s|\s$/.test(s) ? `"${s.replaceAll('"', '""')}"` : s);
  const rows = [["name", "url", "username", "password", "note"]];
  for (const l of logins) {
    for (const url of l.origins.length > 0 ? l.origins : [""]) rows.push([l.title, url, l.username, l.password, l.notes ?? ""]);
  }
  return rows.map((r) => `${r.map(cell).join(",")}\r\n`).join("");
}
