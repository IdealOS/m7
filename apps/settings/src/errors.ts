// Errors from saving settings, kept by the setting's key, so each shows beside the
// control that failed instead of at the bottom of its section (where it may be
// scrolled out of sight). Apart from the widgets so it can be tested.

/** Each key's error; a key with none is left out. */
export type ErrorsByKey = Readonly<Record<string, string>>;

/** `errors` with `key`'s error set to `text`, or taken away when `text` is empty. */
export function withError(errors: ErrorsByKey, key: string, text: string): ErrorsByKey {
  if (text === "") {
    if (!(key in errors)) return errors;
    const { [key]: _, ...rest } = errors;
    return rest;
  }
  return errors[key] === text ? errors : { ...errors, [key]: text };
}
