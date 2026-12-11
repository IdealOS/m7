import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import {
  addEntry,
  addressText,
  birthdayText,
  contactOf,
  dataOf,
  draftOf,
  emptyDraft,
  initials,
  listed,
  mapLink,
  nameOf,
  parseBirthday,
  removeEntry,
  serviceText,
  setAddressPart,
  setEntry,
  splitAddress,
  subtitle,
  syncServices,
  syncText,
  withoutNulls,
} from "../src/contacts.ts";
import { agoText } from "../../../sdk/src/date.ts";

const doc = (id: string, data: Record<string, unknown>): Doc => ({ id, type: "Contact", created: 0, updated: 0, data });

const rosa = doc("a", {
  name: "Rosa Mendes",
  given: "Rosa",
  family: "Mendes",
  emails: [{ value: "rosa@example.com", label: "home" }, { value: "" }, "junk"],
  phones: [{ value: "+351 912 345 678", label: "mobile" }],
  birthday: "--04-12",
  resourceName: "people/c1",
});
const sam = doc("b", { name: "Sam Okafor", given: "Sam", family: "Okafor", organization: "Example Builders", title: "Site manager" });
const plumber = doc("c", { name: "Plumber", phones: [{ value: "555 0100" }] });

test("documents read safely, whatever they hold", () => {
  const c = contactOf(rosa);
  assert.deepEqual(c.emails, [{ value: "rosa@example.com", label: "home" }], "blank and odd entries are dropped");
  assert.equal(c.atGoogle, true);
  assert.equal(contactOf(doc("x", { name: 5, emails: "no" })).name, "(no name)");
  assert.deepEqual(contactOf(doc("x", {})).phones, []);
});

test("contacts sort by family name and search every word", () => {
  const all = [rosa, sam, plumber, doc("d", { name: "Gone", deleted: true })].map(contactOf);
  assert.deepEqual(listed(all, "").map((c) => c.name), ["Rosa Mendes", "Sam Okafor", "Plumber"]);
  assert.deepEqual(listed(all, "example").map((c) => c.name), ["Rosa Mendes", "Sam Okafor"]);
  assert.deepEqual(listed(all, "builders sam").map((c) => c.name), ["Sam Okafor"]);
  assert.deepEqual(listed(all, "555").map((c) => c.name), ["Plumber"]);
  assert.deepEqual(listed(all, "gone"), [], "deleted ones are hidden");
});

test("how a contact reads", () => {
  assert.equal(initials(contactOf(rosa)), "RM");
  assert.equal(initials(contactOf(plumber)), "P");
  assert.equal(initials(contactOf(doc("x", { name: "élodie de la Cruz" }))), "ÉC");
  assert.equal(initials(contactOf(doc("x", { name: "+44 20" }))), "42", "digits count");
  assert.equal(subtitle(contactOf(sam)), "Site manager, Example Builders");
  assert.equal(subtitle(contactOf(rosa)), "rosa@example.com");
  assert.equal(subtitle(contactOf(doc("x", { name: "X", title: "Guide" }))), "Guide", "a title alone");
  assert.equal(birthdayText("--04-12", "en-GB"), "12 April");
  assert.equal(birthdayText("1990-12-01", "en-GB"), "1 December 1990");
  assert.equal(birthdayText("--02-29", "en-US"), "February 29");
  assert.equal(birthdayText("1990-12-01", "de-DE"), "1. Dezember 1990");
  assert.equal(birthdayText("1990-13-01"), "");
});

test("birthdays are read as typed", () => {
  assert.equal(parseBirthday(" 1990-4-2 "), "1990-04-02");
  assert.equal(parseBirthday("04-12"), "--04-12");
  assert.equal(parseBirthday("02-29"), "--02-29", "a birthday without a year can be 29 February");
  assert.equal(parseBirthday("02-30"), null);
  assert.equal(parseBirthday("1990-02-29"), null, "1990 wasn't a leap year");
  assert.equal(parseBirthday("1992-02-29"), "1992-02-29");
  assert.equal(parseBirthday("--04-12"), "--04-12");
  assert.equal(parseBirthday(""), "");
  assert.equal(parseBirthday("12/04/1990"), null);
  assert.equal(parseBirthday("1990-02-40"), null);
});

test("a draft edits a contact and becomes a pending patch", () => {
  let d = draftOf(contactOf(rosa));
  d = setEntry(d, "phones", 0, { value: "+351 900 000 000" });
  d = addEntry(d, "emails", "work");
  d = setEntry(d, "emails", 1, { value: " rosa@work.example " });
  d = addEntry(d, "urls", "");
  d = { ...d, title: "Guide", birthday: "1988-04-12" };
  const r = dataOf(d);
  assert.ok("data" in r);
  assert.deepEqual(r.data, {
    name: "Rosa Mendes",
    given: "Rosa",
    family: "Mendes",
    organization: null,
    title: "Guide",
    emails: [{ value: "rosa@example.com", label: "home" }, { value: "rosa@work.example", label: "work" }],
    phones: [{ value: "+351 900 000 000", label: "mobile" }],
    addresses: [],
    urls: [],
    birthday: "1988-04-12",
    notes: null,
    pending: true,
    syncError: null,
  });
  assert.deepEqual(removeEntry(d, "emails", 0).emails, [{ value: " rosa@work.example ", label: "work" }]);
});

test("a contact with only a name keeps it; one with nothing is refused", () => {
  assert.equal(draftOf(contactOf(plumber)).given, "Plumber");
  assert.equal(draftOf(contactOf(rosa)).birthday, "04-12", "typed back without the dashes");
  const back = dataOf(draftOf(contactOf(rosa)));
  assert.ok("data" in back && back.data.birthday === "--04-12", "and kept as before");
  assert.equal(nameOf({ ...emptyDraft(), organization: "Acme" }), "Acme");
  assert.equal(nameOf({ ...emptyDraft(), phones: [{ value: " " }, { value: "555" }] }), "555");
  assert.ok("problem" in dataOf(emptyDraft()));
  assert.ok("problem" in dataOf({ ...emptyDraft(), given: "A", birthday: "soon" }));
  const made = dataOf({ ...emptyDraft(), given: "Lena", family: "Berg" });
  assert.ok("data" in made);
  assert.deepEqual(Object.keys(withoutNulls(made.data)).sort(), ["addresses", "emails", "family", "given", "name", "pending", "phones", "urls"]);
});

test("the sync line says how many, when, or what went wrong", () => {
  const account = (contacts?: unknown) => doc("m", { address: "you@example.com", ...(contacts ? { contacts } : {}) });
  assert.equal(syncText(undefined, 0, 0), "No Google account is connected.");
  assert.equal(syncText(account(), 0, 0), "Contacts haven't synced yet.");
  assert.equal(syncText(account({ count: 9, synced: 0 }), 1, 10), "1 contact", "the ones here now, not the last sync's");
  assert.equal(syncText(account({ synced: 1000 }), 3, 1000 + 5 * 60_000), `3 contacts, synced ${agoText(1000, 1000 + 5 * 60_000)}`);
  assert.equal(syncText(account({ synced: 1000, error: "sign in again" }), 3, 0), "sign in again");
});

test("a card says which services a contact syncs with", () => {
  const account = { id: "m", type: "MailAccount", created: 0, updated: 0, data: { address: "me@example.com" } };
  const [google] = syncServices(contactOf(rosa), account);
  assert.deepEqual(google, { name: "Google", icon: "cloud", account: "me@example.com", state: "synced" });
  assert.equal(serviceText(google!), "Google · me@example.com · synced");
  assert.deepEqual(syncServices(contactOf(sam), account), [], "not at Google and not waiting: this device only");
  assert.deepEqual(syncServices(contactOf(sam), undefined), []);
  const fresh = contactOf(doc("n", { name: "New", pending: true }));
  assert.equal(syncServices(fresh, account)[0]?.state, "pending", "a new one goes to Google");
  assert.deepEqual(syncServices(fresh, undefined), [], "with no account, it stays here");
  const refused = contactOf(doc("r", { name: "R", resourceName: "people/c2", pending: true, syncError: "bad phone" }));
  assert.equal(serviceText(syncServices(refused, undefined)[0]!), "Google · not synced", "no account address: left out");
});

test("addresses keep their parts, and are written as their country writes them", () => {
  assert.equal(addressText({ value: "", street: "1 Main St", city: "Springfield", region: "IL", postalCode: "62701", country: "USA" }), "1 Main St\nSpringfield, IL 62701\nUSA");
  assert.equal(addressText({ value: "", street: "Rua Augusta 1", postalCode: "1100-048", city: "Lisboa", countryCode: "PT" }), "Rua Augusta 1\n1100-048 Lisboa");
  assert.equal(addressText({ value: "", street: "Rua Augusta 1", postalCode: "1100-048", city: "Lisboa", country: "Portugal" }), "Rua Augusta 1\n1100-048 Lisboa\nPortugal", "by name too");
  assert.equal(addressText({ value: "", street: "10 Downing St", city: "London", postalCode: "SW1A 2AA", country: "United Kingdom" }), "10 Downing St\nLondon\nSW1A 2AA\nUnited Kingdom");

  const c = contactOf(doc("x", { name: "X", addresses: [{ value: "Rua Augusta 1\nLisboa", label: "home", city: "Lisboa", countryCode: "PT", junk: 1 }, { city: "Porto" }, { value: "" }] }));
  assert.deepEqual(c.addresses, [{ value: "Rua Augusta 1\nLisboa", label: "home", city: "Lisboa", countryCode: "PT" }, { value: "Porto", city: "Porto" }], "no text: made from the parts");
  assert.ok(listed([c], "porto").length === 1, "addresses are searched");
  assert.equal(mapLink(c.addresses[0]!), "https://www.openstreetmap.org/search?query=Rua%20Augusta%201%2C%20Lisboa");

  // Editing a part makes the text again; changing the country forgets its code.
  let d = draftOf(c);
  d = setAddressPart(d, 0, "street", "Rua Augusta 2");
  assert.equal(d.addresses[0]!.value, "Rua Augusta 2\nLisboa");
  d = setAddressPart(d, 0, "country", "Spain");
  assert.equal(d.addresses[0]!.countryCode, undefined);
  const saved = dataOf(d);
  assert.ok("data" in saved);
  assert.deepEqual((saved.data.addresses as unknown[])[0], { value: "Rua Augusta 2\nLisboa\nSpain", label: "home", street: "Rua Augusta 2", city: "Lisboa", country: "Spain" });

  // Unedited, Google's text stays as it came, whatever order it's in.
  const google = draftOf(contactOf(doc("g", { name: "G", addresses: [{ value: "Lisboa\nRua Augusta 1", city: "Lisboa" }] })));
  const kept = dataOf(google);
  assert.ok("data" in kept);
  assert.equal((kept.data.addresses as { value: string }[])[0]!.value, "Lisboa\nRua Augusta 1");

  // Text alone becomes fields with all of it in the street, to be moved.
  const text = draftOf(contactOf(doc("t", { name: "T", addresses: [{ value: "1 Main St\nSpringfield" }] })));
  assert.equal(splitAddress(text, 0).addresses[0]!.street, "1 Main St, Springfield");
});
