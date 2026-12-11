# loro-interop: Rust Loro and loro-crdt read each other

The check behind the sync protocol decision (`docs/sync-protocol.md`, #155):
that a React app using `loro-crdt` in the browser and dbd using the `loro`
crate can exchange updates, and that `@noble/ciphers` and the
`chacha20poly1305` crate that backup-crypto uses produce the same
XChaCha20-Poly1305 bytes.

```sh
spikes/loro-interop/run.sh
```

1. Rust writes a Todo shaped as dbd stores it (root map `data`, with a `tags`
   list and a `checklist` of maps), its snapshot, the version vector after it,
   an update setting `when`, and a ciphertext.
2. JS reads the snapshot and update, then, from the snapshot alone (a peer that
   hasn't seen `when`), retitles the to-do and pushes a tag, and exports its
   update since that version vector. It opens Rust's ciphertext, checks it
   seals to the same bytes, and seals one of its own.
3. Rust imports JS's concurrent update and opens JS's ciphertext.

Both sides end with the same document: `when` from Rust, the new title and the
pushed tag from JS. Last run 2026-12-11 on a Mac, `loro` 1.18.0 and
`loro-crdt` 1.20.0.
