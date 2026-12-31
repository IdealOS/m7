// The globals every app sees, set up before its bundle runs. `__host` is the
// native side (app-host's Rust); it speaks only numbers and JSON strings, and
// answers through `__dispatch(id, kind, data)`. Everything here turns that into
// ordinary JavaScript: console, timers, a lazy `Intl`, and `__moxon`, the low-level bus API that
// moxonkit wraps.
(() => {
  const host = globalThis.__host;
  const callbacks = new Map();
  let nextId = 1;

  globalThis.__dispatch = (id, kind, data) => {
    const cb = callbacks.get(id);
    if (!cb) return;
    // Timers and finished requests are done; stream parts keep their callback.
    if (kind !== "part") callbacks.delete(id);
    cb(kind, data === undefined || data === "" ? undefined : JSON.parse(data));
  };

  const text = (args) =>
    args
      .map((a) => {
        if (typeof a === "string") return a;
        if (a instanceof Error) return `${a.name}: ${a.message}\n${a.stack ?? ""}`;
        try {
          return JSON.stringify(a);
        } catch {
          return String(a);
        }
      })
      .join(" ");
  globalThis.console = {
    log: (...a) => host.log("info", text(a)),
    info: (...a) => host.log("info", text(a)),
    warn: (...a) => host.log("warn", text(a)),
    error: (...a) => host.log("error", text(a)),
    debug: (...a) => host.log("debug", text(a)),
  };

  const timer = (fn, ms, repeat, args) => {
    const id = nextId++;
    const delay = Math.max(0, Number(ms) || 0);
    const fire = () => {
      if (repeat) {
        callbacks.set(id, fire);
        host.setTimer(id, delay);
      }
      fn(...args);
    };
    callbacks.set(id, fire);
    host.setTimer(id, delay);
    return id;
  };
  const clear = (id) => {
    if (callbacks.delete(id)) host.clearTimer(id);
  };
  globalThis.setTimeout = (fn, ms, ...args) => timer(fn, ms, false, args);
  globalThis.setInterval = (fn, ms, ...args) => timer(fn, ms, true, args);
  globalThis.clearTimeout = clear;
  globalThis.clearInterval = clear;
  if (typeof globalThis.queueMicrotask !== "function") {
    globalThis.queueMicrotask = (fn) => Promise.resolve().then(fn);
  }

  // Intl, on ICU4X (src/intl), made on first touch: an app that never uses it, or
  // toLocaleString, or localeCompare, never pays for it. Assigning Intl replaces it.
  let intl;
  const lazyIntl = () => (intl ??= host.intl());
  Object.defineProperty(globalThis, "Intl", {
    configurable: true,
    get() {
      const value = lazyIntl().Intl;
      Object.defineProperty(globalThis, "Intl", { value, writable: true, configurable: true });
      return value;
    },
    set(value) {
      Object.defineProperty(globalThis, "Intl", { value, writable: true, configurable: true });
    },
  });
  // Temporal, on temporal_rs (src/temporal), made on first touch the same way.
  Object.defineProperty(globalThis, "Temporal", {
    configurable: true,
    get() {
      const value = host.temporal();
      Object.defineProperty(globalThis, "Temporal", { value, writable: true, configurable: true });
      return value;
    },
    set(value) {
      Object.defineProperty(globalThis, "Temporal", { value, writable: true, configurable: true });
    },
  });
  const method = (proto, name, fn) =>
    Object.defineProperty(proto, name, { value: fn, writable: true, configurable: true });
  method(Date.prototype, "toLocaleString", function (locales, options) {
    return lazyIntl().date(this.getTime(), locales, options, "any", "all");
  });
  method(Date.prototype, "toLocaleDateString", function (locales, options) {
    return lazyIntl().date(this.getTime(), locales, options, "date", "date");
  });
  method(Date.prototype, "toLocaleTimeString", function (locales, options) {
    return lazyIntl().date(this.getTime(), locales, options, "time", "time");
  });
  method(Number.prototype, "toLocaleString", function (locales, options) {
    return lazyIntl().number(Number(this), locales, options);
  });
  method(String.prototype, "localeCompare", function (that, locales, options) {
    return lazyIntl().compare(String(this), String(that), locales, options);
  });

  const busError = (e) => Object.assign(new Error(e?.message ?? "bus error"), { code: e?.code ?? "unknown" });
  globalThis.__moxon = {
    /**
     * A request; resolves with the result or rejects with an Error carrying `code`.
     * `options.timeoutMs` replaces the broker's default timeout.
     */
    request(to, method, params, options) {
      return new Promise((resolve, reject) => {
        const id = nextId++;
        callbacks.set(id, (kind, data) => (kind === "ok" ? resolve(data) : reject(busError(data))));
        const timeout = options?.timeoutMs;
        if (timeout === undefined) host.request(id, to, method, JSON.stringify(params ?? null));
        else host.request(id, to, method, JSON.stringify(params ?? null), Number(timeout));
      });
    },
    /** Store base64 data as a blob in db; resolves with its hash. */
    storeBlob(base64) {
      return new Promise((resolve, reject) => {
        const id = nextId++;
        callbacks.set(id, (kind, data) => (kind === "ok" ? resolve(data) : reject(busError(data))));
        host.storeBlob(id, String(base64));
      });
    },
    /** A streamed request: `onPart(data)` for each part, `onEnd(error?, result?)` once. Returns a cancel function. */
    stream(to, method, params, onPart, onEnd) {
      const id = nextId++;
      let open = true;
      callbacks.set(id, (kind, data) => {
        if (kind === "part") return onPart(data);
        open = false;
        if (kind === "err") onEnd?.(busError(data));
        else onEnd?.(undefined, data);
      });
      host.stream(id, to, method, JSON.stringify(params ?? null));
      return () => {
        if (open && callbacks.delete(id)) {
          open = false;
          host.cancel(id);
        }
      };
    },
    /**
     * Offer surface `name`, whose pixels the app draws: `onEvent` for what happens
     * to it, `onEnd(error?)` if it ends. `draw` shows a frame of RGBA bytes.
     */
    surface(name, onEvent, onEnd) {
      const id = nextId++;
      let open = true;
      callbacks.set(id, (kind, data) => {
        if (kind === "part") return onEvent(data);
        open = false;
        onEnd?.(kind === "err" ? busError(data) : undefined);
      });
      host.surface(id, String(name));
      return {
        draw(width, height, pixels) {
          if (!open) return;
          const { buffer, byteOffset, byteLength } = pixels;
          const whole = byteOffset === 0 && byteLength === buffer.byteLength;
          host.draw(id, width, height, whole ? buffer : buffer.slice(byteOffset, byteOffset + byteLength));
        },
        close() {
          if (open && callbacks.delete(id)) {
            open = false;
            host.cancel(id);
          }
        },
      };
    },
    /** Blob `hash`, an HTML file, as a simple HTML tree for an `html` node. */
    htmlPage(hash) {
      return new Promise((resolve, reject) => {
        const id = nextId++;
        callbacks.set(id, (kind, data) => (kind === "ok" ? resolve(data) : reject(busError(data))));
        host.htmlPage(id, String(hash));
      });
    },
    /** HTML the app made, as a simple HTML tree for an `html` node (first-party). */
    htmlString(html) {
      return new Promise((resolve, reject) => {
        const id = nextId++;
        callbacks.set(id, (kind, data) => (kind === "ok" ? resolve(data) : reject(busError(data))));
        host.htmlString(id, String(html));
      });
    },
    exit(code) {
      host.exit(code ?? 0);
    },
  };
  // What it was called until SDK 0.2. An installed app carries the SDK it was
  // built with, so one from before then looks here.
  globalThis.__idealos = globalThis.__moxon;
})();
