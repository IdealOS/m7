// The Contacts app's logic, apart from the widgets so it can be tested: reading
// Contact documents (see schemas/Contact.json), sorting and searching them, how
// they read, and editing one as a draft that becomes a document patch.

import type { Doc } from "@idealos/sdk";
import { agoText, dateFormat } from "../../../sdk/src/date.ts";
import { countText } from "../../../sdk/src/count.ts";

/** A value with a label: an email, a phone number, an address, a website. */
export interface Labeled {
  value: string;
  label?: string;
}

/** An address: its text (`value`) and, where known, its parts, as vCard's ADR
 * and Google keep them. With parts, the text is made from them (addressText). */
export interface Address extends Labeled {
  street?: string;
  extended?: string;
  poBox?: string;
  city?: string;
  region?: string;
  postalCode?: string;
  country?: string;
  /** ISO 3166-1 alpha-2, as Google gives it: what says how it's written. */
  countryCode?: string;
}
export type AddressPart = Exclude<keyof Address, "value" | "label">;

/** The parts the editor shows, in the order it shows them. (`poBox` and
 * `countryCode` are kept as they came but not edited.) */
export const ADDRESS_FIELDS = [
  { key: "street", name: "Street" },
  { key: "extended", name: "Apartment, suite" },
  { key: "city", name: "City" },
  { key: "region", name: "State or region" },
  { key: "postalCode", name: "Postal code" },
  { key: "country", name: "Country" },
] as const satisfies readonly { key: AddressPart; name: string }[];

const ALL_PARTS: readonly AddressPart[] = ["street", "extended", "poBox", "city", "region", "postalCode", "country", "countryCode"];

export interface Contact {
  id: string;
  name: string;
  given: string;
  family: string;
  emails: Labeled[];
  phones: Labeled[];
  addresses: Address[];
  urls: Labeled[];
  organization: string;
  title: string;
  /** `1990-04-12`, or `--04-12` without a year. */
  birthday: string;
  notes: string;
  /** Synced with Google (it has a resource name). */
  atGoogle: boolean;
  /** Changed here, waiting for maild to write it to Google. */
  pending: boolean;
  deleted: boolean;
  syncError: string;
}

/** The kinds of labeled values, as the editor and the card show them. */
export const KINDS = [
  { key: "emails", name: "Email", add: "Add email", label: "home" },
  { key: "phones", name: "Phone", add: "Add phone", label: "mobile" },
  { key: "addresses", name: "Address", add: "Add address", label: "home" },
  { key: "urls", name: "Website", add: "Add website", label: "" },
] as const;
export type Kind = (typeof KINDS)[number]["key"];

const str = (v: unknown): string => (typeof v === "string" ? v : "");

function labeled(v: unknown): Labeled[] {
  if (!Array.isArray(v)) return [];
  const out: Labeled[] = [];
  for (const e of v) {
    if (!e || typeof e !== "object") continue;
    const value = str((e as Record<string, unknown>).value);
    if (!value) continue;
    const label = str((e as Record<string, unknown>).label);
    out.push(label ? { value, label } : { value });
  }
  return out;
}

function addressList(v: unknown): Address[] {
  if (!Array.isArray(v)) return [];
  const out: Address[] = [];
  for (const e of v) {
    if (!e || typeof e !== "object") continue;
    const x = e as Record<string, unknown>;
    const a: Address = { value: str(x.value) };
    const label = str(x.label);
    if (label) a.label = label;
    for (const k of ALL_PARTS) if (str(x[k])) a[k] = str(x[k]);
    if (!a.value) a.value = addressText(a);
    if (a.value) out.push(a);
  }
  return out;
}

/** Whether an address has any parts, or is text alone. */
export function hasParts(a: Address): boolean {
  return ALL_PARTS.some((k) => k !== "countryCode" && (a[k] ?? "").trim() !== "");
}

/** Countries that write the postal code before the city (`1100-048 Lisboa`),
 * by code and by name; most of continental Europe and Latin America. */
const POSTAL_FIRST = new Set(
  "AT BE BR CH CZ DE DK ES FI FR GR HU IS IT LU MX NL NO PL PT SE SK SI AR CL HR TR"
    .split(" ")
    .concat(
      ["austria", "belgium", "brazil", "switzerland", "czechia", "czech republic", "germany", "denmark", "spain", "finland", "france", "greece", "hungary", "iceland", "italy", "luxembourg", "mexico", "netherlands", "norway", "poland", "portugal", "sweden", "slovakia", "slovenia", "argentina", "chile", "croatia", "turkey"],
    ),
);
/** Countries that put the postal code on a line of its own, after the city. */
const POSTAL_OWN_LINE = new Set(["GB", "UK", "united kingdom", "england", "scotland", "wales", "IE", "ireland"]);

/** An address's parts as text, a line each, in the order its country writes
 * them: `1 Main St / Springfield, IL 62701 / USA`, `Rua Augusta 1 / 1100-048
 * Lisboa / Portugal`, or with the postal code alone on its line (the UK). */
export function addressText(a: Address): string {
  const t = (k: AddressPart) => (a[k] ?? "").trim();
  const where = [t("countryCode").toUpperCase(), t("country").toLocaleLowerCase()];
  const is = (set: Set<string>) => where.some((w) => w && set.has(w));
  let locality: string[];
  if (is(POSTAL_FIRST)) locality = [[t("postalCode"), t("city")].filter(Boolean).join(" "), t("region")];
  else if (is(POSTAL_OWN_LINE)) locality = [t("city"), t("region"), t("postalCode")];
  else locality = [[t("city"), [t("region"), t("postalCode")].filter(Boolean).join(" ")].filter(Boolean).join(", ")];
  return [t("street"), t("extended"), t("poBox"), ...locality, t("country")].filter(Boolean).join("\n");
}

/** A contact's address as a link to it on a map. */
export function mapLink(a: Address): string {
  return `https://www.openstreetmap.org/search?query=${encodeURIComponent(a.value.replace(/\n/g, ", "))}`;
}

/** A Contact document as the app uses it. */
export function contactOf(d: Doc): Contact {
  const x = d.data;
  return {
    id: d.id,
    name: str(x.name) || "(no name)",
    given: str(x.given),
    family: str(x.family),
    emails: labeled(x.emails),
    phones: labeled(x.phones),
    addresses: addressList(x.addresses),
    urls: labeled(x.urls),
    organization: str(x.organization),
    title: str(x.title),
    birthday: str(x.birthday),
    notes: str(x.notes),
    atGoogle: str(x.resourceName) !== "",
    pending: x.pending === true,
    deleted: x.deleted === true,
    syncError: str(x.syncError),
  };
}

/** What a contact sorts by: family name then given, or its name. */
export function sortKey(c: Contact): string {
  const k = c.family ? `${c.family} ${c.given}` : c.name;
  return k.trim().toLocaleLowerCase();
}

/** Contacts to show: not deleted, sorted, matching every search word. */
export function listed(all: Contact[], search: string): Contact[] {
  const ws = search.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  return all
    .filter((c) => !c.deleted && ws.every((w) => haystack(c).includes(w)))
    .sort((a, b) => sortKey(a).localeCompare(sortKey(b)) || a.id.localeCompare(b.id));
}

function haystack(c: Contact): string {
  return [c.name, c.organization, c.title, ...c.emails.map((e) => e.value), ...c.phones.map((p) => p.value), ...c.addresses.map((a) => a.value), c.notes]
    .join(" ")
    .toLocaleLowerCase();
}

/** One or two letters for a contact's picture: its names' first letters. */
export function initials(c: Contact): string {
  const words = (c.given || c.family ? `${c.given} ${c.family}` : c.name).split(/\s+/).filter((w) => /\p{L}|\p{N}/u.test(w));
  const letters = words.map((w) => [...w].find((ch) => /\p{L}|\p{N}/u.test(ch)) ?? "").filter(Boolean);
  const two = letters.length > 1 ? letters[0] + letters[letters.length - 1] : (letters[0] ?? "?");
  return two.toLocaleUpperCase();
}

/** Where they work: `Site manager, Example Builders`, or either alone. */
export function workText(c: Contact): string {
  return [c.title, c.organization].filter(Boolean).join(", ");
}

/** The second line in the list: where they work, or how to reach them. */
export function subtitle(c: Contact): string {
  return workText(c) || c.emails[0]?.value || c.phones[0]?.value || "";
}

/** A birthday as it reads: `12 April 1990`, or `12 April`. Empty if it isn't one. */
export function birthdayText(b: string, locale?: string): string {
  const m = /^(\d{4}|-)-(\d{2})-(\d{2})$/.exec(b);
  if (!m) return "";
  const year = m[1] === "-" ? undefined : Number(m[1]);
  const day = birthdayDay(year, Number(m[2]), Number(m[3]));
  if (day === null) return "";
  const at = day.toZonedDateTime("UTC").epochMilliseconds;
  const opts: Intl.DateTimeFormatOptions = { day: "numeric", month: "long", timeZone: "UTC" };
  return dateFormat(locale, year === undefined ? opts : { ...opts, year: "numeric" }).format(at);
}

/** A birthday as typed (`1990-04-12`, `04-12`, `--04-12`) as the document keeps
 * it; "" for none; null if it can't be read. */
export function parseBirthday(text: string): string | null {
  const t = text.trim();
  if (t === "") return "";
  const m = /^(?:(\d{4})-|--)?(\d{1,2})-(\d{1,2})$/.exec(t);
  if (!m) return null;
  const day = birthdayDay(m[1] ? Number(m[1]) : undefined, Number(m[2]), Number(m[3]));
  if (day === null) return null;
  return m[1] ? day.toString() : `--${day.toPlainMonthDay().toString()}`;
}

/** A birthday's day, or null if there's no such day. Without a year it's a
 * Temporal.PlainMonthDay's day, in 2000, a leap year, so 29 February is one. */
function birthdayDay(year: number | undefined, month: number, day: number): Temporal.PlainDate | null {
  try {
    if (year !== undefined) return Temporal.PlainDate.from({ year, month, day }, { overflow: "reject" });
    return Temporal.PlainMonthDay.from({ month, day }, { overflow: "reject" }).toPlainDate({ year: 2000 });
  } catch {
    return null;
  }
}

/** What a sync status line says: `count` contacts (the ones here now) and when
 * they last synced, from the MailAccount document's `contacts`, or its error. */
export function syncText(account: Doc | undefined, count: number, now: number): string {
  const c = account?.data.contacts as Record<string, unknown> | undefined;
  if (!account) return "No Google account is connected.";
  if (!c) return "Contacts haven't synced yet.";
  if (typeof c.error === "string" && c.error) return c.error;
  const synced = typeof c.synced === "number" ? c.synced : 0;
  const when = synced === 0 ? "" : `, synced ${agoText(synced, now)}`;
  return `${countText(count, "contact", "contacts")}${when}`;
}

/** A service a contact is kept in sync with, as its card shows it. */
export interface SyncService {
  /** The service's name: `Google`. */
  name: string;
  /** Its icon (a Lucide name). */
  icon: string;
  /** The account there, an email address, if known. */
  account: string;
  /** Synced, waiting to be written there, or refused there. */
  state: "synced" | "pending" | "error";
}

/**
 * The services contact `c` is synced with, given the account's MailAccount
 * document. Today that's Google, which maild syncs: a contact with a resource
 * name is there, and a new one waiting (pending) goes there once an account is
 * connected. None: it's only on this device. More services (CardDAV, say) add
 * entries here.
 */
export function syncServices(c: Contact, account: Doc | undefined): SyncService[] {
  const out: SyncService[] = [];
  if (c.atGoogle || (account && c.pending)) {
    out.push({
      name: "Google",
      icon: "cloud",
      account: str(account?.data.address),
      state: c.syncError ? "error" : c.pending ? "pending" : "synced",
    });
  }
  return out;
}

/** How a sync service reads on the card: `Google · rosa@example.com`, then
 * whether it's up to date. */
export function serviceText(s: SyncService): string {
  const state = s.state === "error" ? "not synced" : s.state === "pending" ? "waiting to sync" : "synced";
  return [s.name, s.account, state].filter(Boolean).join(" · ");
}

// --- Editing -----------------------------------------------------------------

/** A contact being edited (or made). */
export interface Draft {
  given: string;
  family: string;
  organization: string;
  title: string;
  emails: Labeled[];
  phones: Labeled[];
  addresses: Address[];
  urls: Labeled[];
  birthday: string;
  notes: string;
}

export function emptyDraft(): Draft {
  return { given: "", family: "", organization: "", title: "", emails: [], phones: [], addresses: [], urls: [], birthday: "", notes: "" };
}

/** A draft of contact `c`. One with only a name (no given or family name)
 * starts with that name as its given name, so nothing is lost. */
export function draftOf(c: Contact): Draft {
  const named = c.given || c.family;
  return {
    given: named ? c.given : c.name === "(no name)" ? "" : c.name,
    family: c.family,
    organization: c.organization,
    title: c.title,
    emails: c.emails.map((e) => ({ ...e })),
    phones: c.phones.map((e) => ({ ...e })),
    addresses: c.addresses.map((e) => ({ ...e })),
    urls: c.urls.map((e) => ({ ...e })),
    // As typed back: without a year, 04-12 rather than the stored --04-12.
    birthday: c.birthday.replace(/^--/, ""),
    notes: c.notes,
  };
}

/** Draft `d` with entry `i` of `kind` changed. */
export function setEntry(d: Draft, kind: Kind, i: number, change: Partial<Labeled>): Draft {
  return { ...d, [kind]: d[kind].map((e, j) => (j === i ? { ...e, ...change } : e)) };
}

/**
 * Draft `d` with part `part` of address `i` changed, and its text made again
 * from its parts. Changing the country forgets Google's country code, which
 * was for the old one.
 */
export function setAddressPart(d: Draft, i: number, part: AddressPart, value: string): Draft {
  return {
    ...d,
    addresses: d.addresses.map((a, j) => {
      if (j !== i) return a;
      const next: Address = { ...a, [part]: value };
      if (part === "country") delete next.countryCode;
      return { ...next, value: addressText(next) };
    }),
  };
}

/** Draft `d` with address `i`, kept as text alone, given parts to edit: all
 * of its text in the street, its lines joined by commas, for the user to move
 * into the other fields, since text can't be split into parts reliably. */
export function splitAddress(d: Draft, i: number): Draft {
  const street = (a: Address) => a.value.split("\n").map((l) => l.trim()).filter(Boolean).join(", ");
  return { ...d, addresses: d.addresses.map((a, j) => (j === i && !hasParts(a) ? { ...a, street: street(a) } : a)) };
}

/** Draft `d` with a new, empty entry of `kind`, labeled `label`. */
export function addEntry(d: Draft, kind: Kind, label: string): Draft {
  return { ...d, [kind]: [...d[kind], label ? { value: "", label } : { value: "" }] };
}

export function removeEntry(d: Draft, kind: Kind, i: number): Draft {
  return { ...d, [kind]: d[kind].filter((_, j) => j !== i) };
}

/** The name a draft shows as: given and family names, or failing those the
 * organization, an email or a phone number. */
export function nameOf(d: Draft): string {
  const full = `${d.given.trim()} ${d.family.trim()}`.trim();
  return full || d.organization.trim() || d.emails.find((e) => e.value.trim())?.value.trim() || d.phones.find((e) => e.value.trim())?.value.trim() || "";
}

function cleaned(list: Labeled[]): Labeled[] {
  return list
    .map((e) => ({ value: e.value.trim(), label: (e.label ?? "").trim() }))
    .filter((e) => e.value !== "")
    .map((e) => (e.label ? e : { value: e.value }));
}

function cleanedAddresses(list: Address[]): Address[] {
  const out: Address[] = [];
  for (const a of list) {
    const c: Address = { value: "" };
    for (const k of ALL_PARTS) {
      const v = (a[k] ?? "").trim();
      if (v) c[k] = v;
    }
    // The text as it is (Google's, or made from the parts as they were edited).
    c.value = a.value.trim() || (hasParts(c) ? addressText(c) : "");
    const label = (a.label ?? "").trim();
    if (label) c.label = label;
    if (c.value) out.push(c);
  }
  return out;
}

/** The document data for draft `d`, marked pending for maild to write to Google:
 * blank entries dropped, empty fields cleared. A problem instead if it has
 * nothing to show it by, or a birthday that can't be read. */
export function dataOf(d: Draft): { data: Record<string, unknown> } | { problem: string } {
  const name = nameOf(d);
  if (!name) return { problem: "Give it a name, an organization, an email or a phone number." };
  const birthday = parseBirthday(d.birthday);
  if (birthday === null) return { problem: "Write a birthday as 1990-04-12, or 04-12 without a year." };
  const text = (s: string) => (s.trim() === "" ? null : s.trim());
  return {
    data: {
      name,
      given: text(d.given),
      family: text(d.family),
      organization: text(d.organization),
      title: text(d.title),
      emails: cleaned(d.emails),
      phones: cleaned(d.phones),
      addresses: cleanedAddresses(d.addresses),
      urls: cleaned(d.urls),
      birthday: birthday === "" ? null : birthday,
      notes: d.notes.trim() === "" ? null : d.notes,
      pending: true,
      syncError: null,
    },
  };
}

/** `data` without its nulls: what a new document is made with (a patch's nulls
 * remove fields; a new document has none to remove). */
export function withoutNulls(data: Record<string, unknown>): Record<string, unknown> {
  return Object.fromEntries(Object.entries(data).filter(([, v]) => v !== null));
}
