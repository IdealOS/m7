# The command line

`idealos` is a Node.js script in the SDK's top folder (`sdk/bin/idealos.ts`
underneath; in the repository, run it as `node sdk/bin/idealos.ts`). Every
command takes the app's folder, the current folder if left out.

## create

```sh
idealos create DIR [--template window|list] [--id ID] [--name NAME]
```

Makes a new app in `DIR`, which must be empty or not exist yet.

- `--template window` (the default): a window with a label and a button, and a
  style sheet.
- `--template list`: a list of documents with add and delete, a stored sort
  order, the logic in a module of its own, and tests.
- `--id`: the app's reverse-DNS id. Defaults to `org.example.` and the
  folder's name; choose your own before anyone installs it, since it can't
  change later.
- `--name`: the app's title. Defaults to the folder's name in words
  (`reading-list` is "Reading List").

It writes `tsconfig.json` (and `test/tsconfig.json`) with the path to this
SDK, so editors and `check` find `@idealos/sdk`.

## build

```sh
idealos build [DIR]
```

Gathers `src/main.ts` and everything it imports, the SDK's files included, into
`dist/sources.json`, as you wrote them: nothing is compiled or bundled. Checks
the manifest and writes `dist/manifest.json`, and copies `assets/` and `help/`
into `dist/assets/`. An import that can't be resolved fails here, not on the
device. It downloads nothing.

## check

```sh
idealos check [DIR]
```

Type-checks the app strictly, then its tests in `test/` against Node's types,
then runs every `test/*.test.ts` with `node --test`. Tests can import
`@idealos/sdk`; see [testing.md](testing.md). TypeScript comes from npx's
cache. Exits non-zero if anything fails, for scripts and CI.

## install

```sh
idealos install [DIR] [--socket PATH] [--watch]
idealos install [DIR] --device HOST [--port N] [--user USER] [--key FILE] [--known-hosts FILE]
```

Builds the app, then installs and launches it.

- On this computer, it runs `osctl app install DIR/dist` against the desktop
  on `--socket` (or osctl's default bus). `osctl` is `$IDEALOS_OSCTL`, or the
  one on `PATH`. With `--watch` it keeps going: whenever the app's sources,
  assets, help or `package.json` change it rebuilds, and osctl reinstalls and
  relaunches the app. `Ctrl+C` stops.
- With `--device HOST`, it copies `dist/` to the device over ssh and installs
  it there (see [shipping.md](shipping.md)). `--user` is `root` unless given;
  `--port` and `--key` pass through to ssh, and `--known-hosts` names the
  known_hosts file to check the device's key against (a device's key changes
  each time it's flashed; a developer image comes with its own file).

## Environment

| variable | what it's for |
| --- | --- |
| `IDEALOS_OSCTL` | the `osctl` to run for `install`, if it isn't on `PATH` |
