// What the `heart` voice's scripts use that QuickJS hasn't got, on what the host
// (heart.rs) gives: `utf8(buffer, offset, length)` and `net`, the word net's functions.

globalThis.TextDecoder = class {
  decode(b) {
    return utf8(b.buffer, b.byteOffset, b.byteLength);
  }
};
globalThis.URL = class {};
// Just enough WebAssembly for plx2.mjs to run its net, which the host does: the
// net's memory is mirrored here, and copied over around the calls.
const mirror = new ArrayBuffer(4 << 20);
let used = 0;
globalThis.WebAssembly = {
  Module: class {},
  Instance: class {
    exports = {
      memory: { buffer: mirror },
      plx2_alloc(bytes) {
        const at = net.alloc(bytes);
        used = Math.max(used, at + bytes);
        if (used > mirror.byteLength) throw new Error("the word net needs more memory than expected");
        return at;
      },
      plx2_init(dim, blocks, chars, sounds, mode, weights) {
        net.write(mirror, weights, used - weights);
        net.init(dim, blocks, chars, sounds, mode, weights);
      },
      plx2_predict(ids, length, out) {
        const said = net.predict(Array.from(new Int32Array(mirror, ids, length)), ids, out);
        new Int32Array(mirror, out, said.length).set(said);
        return said.length;
      },
    };
  },
};
