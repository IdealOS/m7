// JS half of the interop check: loro-crdt + @noble/ciphers against Rust output.
import { LoroDoc, VersionVector } from "loro-crdt";
import { xchacha20poly1305 } from "@noble/ciphers/chacha.js";
import { readFileSync, writeFileSync } from "node:fs";
const out = process.argv[2];
const rd = (f) => new Uint8Array(readFileSync(`${out}/${f}`));
const hex = (b) => Buffer.from(b).toString("hex");

// Rust's snapshot and later update open in JS.
const full = new LoroDoc();
full.import(rd("rs-snapshot.bin"));
full.import(rd("rs-update.bin"));
console.log("js read rust:", JSON.stringify(full.toJSON()));

// A concurrent edit from the snapshot's version (it hasn't seen "when").
const js = new LoroDoc();
js.setPeerId(2n);
js.import(rd("rs-snapshot.bin"));
const vv1 = VersionVector.decode(rd("rs-vv1.bin"));
js.getMap("data").set("title", "Buy oat milk");
js.getMap("data").get("tags").push("dairy");
js.commit();
writeFileSync(`${out}/js-update.bin`, js.export({ mode: "update", from: vv1 }));
js.import(rd("rs-update.bin"));
console.log("js merged:", JSON.stringify(js.toJSON()));

// XChaCha20-Poly1305 both ways, same key/nonce/aad as the Rust side.
const key = new Uint8Array(32).fill(7), nonce = new Uint8Array(24).fill(9), aad = new TextEncoder().encode("todo-sync");
const opened = xchacha20poly1305(key, nonce, aad).decrypt(Buffer.from(readFileSync(`${out}/rs-sealed.hex`, "utf8"), "hex"));
console.log("js opened rust ciphertext:", new TextDecoder().decode(opened));
const sealed = xchacha20poly1305(key, nonce, aad).encrypt(new TextEncoder().encode("loro update bytes"));
console.log("same ciphertext as rust:", hex(sealed) === readFileSync(`${out}/rs-sealed.hex`, "utf8"));
writeFileSync(`${out}/js-sealed.hex`, hex(xchacha20poly1305(key, nonce, aad).encrypt(new TextEncoder().encode("sealed in js"))));
