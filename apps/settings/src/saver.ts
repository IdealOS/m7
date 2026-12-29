// Writing a setting's document: changed where there is one, and otherwise made.

/** Writes `value` to the setting `key`: one write at a time for each key, in order. A
 * slider's first drag asks many times before its new document is in `known`, and each
 * would make another; the ones after the first change the one that it made. */
export function settingWriter(
  known: (key: string) => { id: string } | undefined,
  update: (id: string, value: unknown) => Promise<unknown>,
  create: (key: string, value: unknown) => Promise<{ id: string }>,
): (key: string, value: unknown) => Promise<void> {
  const last = new Map<string, Promise<unknown>>();
  const made = new Map<string, string>();
  return (key, value) => {
    const write = async () => {
      const id = known(key)?.id ?? made.get(key);
      if (id !== undefined) {
        // Once it's known, a document made here has nothing more to say: if it's
        // deleted, the next write makes a new one.
        if (known(key)) made.delete(key);
        await update(id, value);
      } else made.set(key, (await create(key, value)).id);
    };
    const before = last.get(key) ?? Promise.resolve();
    const done = before.then(write, write);
    last.set(key, done);
    return done;
  };
}
