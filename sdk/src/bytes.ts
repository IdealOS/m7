// Sizes for people, in the app's language: "940 bytes", "12 KB", "1.2 MB", or
// "1,2 MB" in German. One helper for every app, with options for the few ways
// apps have written sizes (powers of 1000 or 1024, how many decimals), so each
// keeps its look. Numbers go through Intl.NumberFormat (its `unit` style isn't
// in app-host yet, so the unit names are added here).

export type ByteUnit = "B" | "KB" | "MB" | "GB" | "TB";

const UNITS: ByteUnit[] = ["B", "KB", "MB", "GB", "TB"];

export interface ByteTextOptions {
  /** The language; the app's default without it. */
  locale?: string;
  /** 1000 (the default, as disks and networks count) or 1024 (as memory does). */
  base?: 1000 | 1024;
  /** "under10" (the default): one decimal under 10, none from 10 ("1.2 MB",
   * "12 MB"); "one": always one ("12.0 MB"). */
  decimals?: "under10" | "one";
  /** Whole kilobytes, whatever `decimals` says: "5 KB". */
  wholeKB?: boolean;
  /** How a count under the first unit reads: "940 bytes" ("bytes", the
   * default, with "1 byte") or "940 B". */
  bytes?: "bytes" | "B";
  /** The smallest unit used ("B" by default): "KB" gives "0.3 KB" for 300 bytes. */
  from?: ByteUnit;
  /** The largest unit used ("TB" by default): "MB" gives "1500 MB". */
  to?: ByteUnit;
}

const formats = new Map<string, Intl.NumberFormat>();

function number(locale: string | undefined, digits: number): Intl.NumberFormat {
  const key = `${locale ?? ""} ${digits}`;
  let f = formats.get(key);
  if (!f) {
    // Grouped from 10,000 only, so "1023 B" and "1500 MB" read as they always have.
    f = new Intl.NumberFormat(locale, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: "min2" });
    formats.set(key, f);
  }
  return f;
}

/** A count of bytes for people: "940 bytes", "12 KB", "1.2 MB", "3.4 GB". */
export function byteText(n: number, options: ByteTextOptions = {}): string {
  const base = options.base ?? 1000;
  const last = UNITS.indexOf(options.to ?? "TB");
  let i = UNITS.indexOf(options.from ?? "B");
  let v = Math.max(0, n) / base ** i;
  while (v >= base && i < last) {
    v /= base;
    i++;
  }
  if (i === 0) {
    const whole = number(options.locale, 0).format(v);
    if (options.bytes === "B") return `${whole} B`;
    return `${whole} ${Math.round(v) === 1 ? "byte" : "bytes"}`;
  }
  const digits = options.wholeKB && i === 1 ? 0 : options.decimals === "one" ? 1 : v < 10 ? 1 : 0;
  return `${number(options.locale, digits).format(v)} ${UNITS[i]}`;
}
