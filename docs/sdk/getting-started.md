# Getting started

This page takes you from the SDK download to an app running in a window. It
takes about ten minutes, most of it the first build of the desktop if you run
apps on a Mac.

## 1. Unpack the SDK

Download the latest `moxonkit-VERSION.tar.gz` from the [SDK
releases](https://github.com/moxonhq/moxon-os/releases?q=sdk-v) (releases tagged
`sdk-v`), then:

```sh
tar -xzf moxonkit-0.2.0.tar.gz
cd moxonkit-0.2.0
./moxon help
```

Check you have Node.js 22.18 or later with `node --version`. Put the
`moxon` script on your `PATH` if you like (`ln -s "$PWD/moxon"
/usr/local/bin/moxon`); the rest of this guide writes it as `moxon`.

## 2. Make an app

```sh
moxon create ~/code/hello
```

That makes a folder from the `window` template:

```
hello/
  package.json       the app's name, version and manifest (the "moxon" section)
  tsconfig.json      points TypeScript at the SDK
  src/main.ts        the app
  src/style.css      its style sheet
```

The app's id is `org.example.hello`. Choose your own with `--id
com.yourname.hello` (a reverse-DNS name you control), and its title with
`--name "Hello"`. `--template list` starts from an app with a database-backed
list, tests and a stored setting instead.

`create` writes the path to the SDK into `tsconfig.json`, so keep the SDK where
it is, or run `create` again in an empty folder and copy `src/` across if you
move it.

## 3. Check it

```sh
moxon check ~/code/hello
```

This type-checks the app (strictly) and runs its tests in `test/`, if it has
any. Your editor will type-check too: open the folder in VS Code and
`moxonkit` autocompletes, with each function's documentation.

## 4. Build it

```sh
moxon build ~/code/hello
```

`dist/` now holds `sources.json` (your source files and the SDK's, as written),
`manifest.json`, and any assets. That's what installing takes.

## 5. Run it

An app runs on a Moxon desktop, and you install it there. There are two
places to get one.

### On a device

If you have a Raspberry Pi (or a QEMU VM) running a developer image you can
ssh into as root:

```sh
moxon install ~/code/hello --device 192.168.1.50
```

It builds the app, copies `dist/` over ssh, installs it and launches it: the
window appears on the device's screen, and the app is in the Apps menu from
then on. Run it again after each change. Add `--port 2222` for a QEMU VM on
this computer, `--key FILE` for a key ssh doesn't already use, and
`--known-hosts FILE` if ssh says the device's identification has changed
(it does after each flash).

### On a Mac

The desktop runs in a window on a Mac, hosted, with the same services as the
device. For now it's built from the system's source, which needs
[Rust](https://rustup.rs) and Xcode's command line tools (`xcode-select
--install`). The first build takes about five minutes; later ones take seconds.

```sh
git clone https://github.com/moxonhq/moxon-os ~/code/moxon-os
cd ~/code/moxon-os
make mac        # builds everything the first time (Rust, a few minutes), then opens the desktop
```

Leave that running. In another terminal, install your app on that desktop, and
keep reinstalling it as you save:

```sh
export MOXON_OSCTL=~/code/moxon-os/target/debug/osctl
moxon install ~/code/hello --socket ~/code/moxon-os/target/hosted/bus.sock --watch
```

The window opens on the hosted desktop. Edit `src/main.ts` and save: the app is
rebuilt and starts again in a second or two. `Ctrl+C` stops watching.

### On Ubuntu, or Windows with WSL2 (experimental)

The same hosted desktop runs on Ubuntu 24.04. WSL2 runs the same Ubuntu on
Windows, but nobody has tried this on a real Windows PC yet. Install [Rust](https://rustup.rs)
and these packages, then follow the Mac steps above (`make mac WEB=no` starts the
desktop here too, without the web browser):

```sh
sudo apt install build-essential git make pkg-config curl libasound2-dev mesa-vulkan-drivers
```

On Windows, do all of it in the Ubuntu terminal, with the SDK, your app and the
clone in the Linux home folder. The repository's
[README](https://github.com/moxonhq/moxon-os#on-ubuntu-or-windows-with-wsl2-experimental)
says how much disk and memory the build needs, and what doesn't work there.

## 6. Change something

Open `src/main.ts`, change the button's label, and save. With `--watch` the app
restarts by itself; on a device, run `moxon install` again.

Things to try next:

- Add a `textField` and show what's typed in the label (see [ui.md](ui.md)).
- Change `--accent` in `src/style.css` and switch the desktop to the dark theme
  in Settings (see [styling.md](styling.md)).
- Follow the [tutorial](tutorial.md), which keeps data in the database.
- Read the example apps in `examples/`: Notes is the smallest app with a live
  query, Tasks a complete app with tests.

## If it doesn't work

- **`moxon: no command`** or a syntax error from Node: Node is older than
  22.18. `node --version` says.
- **`npx` can't fetch TypeScript**: the first check needs the network; after
  that it comes from npx's cache.
- **`osctl: not found`**: set `MOXON_OSCTL` to the `osctl` your desktop was
  built with, as above.
- **`no_such_service`** or a connection error from `osctl`: the desktop isn't
  running, or `--socket` names another one.
- **The window doesn't appear**: read what the app printed with `osctl app logs
  org.example.hello` (add `--socket` on a Mac; over ssh on a device). An
  exception in your code stops the app, and its message is there. See
  [debugging.md](debugging.md).

## An app made with SDK 0.1

Until 0.2 the SDK was called `@idealos/sdk`. An app that's already installed goes on
working. To build it again:

1. In its source and its tests, import from `"moxonkit"` and not `"@idealos/sdk"`.
2. In `package.json`, rename the `"idealos"` section to `"moxon"`.
3. In `tsconfig.json`, rename `"@idealos/sdk"` in `paths` to `"moxonkit"`, and point
   its paths at the new SDK's folder.
4. An app in WebAssembly imports `moxon:app` where it said `idealos:app`: build it
   against the new `sdk/wit/app.wit`.

The command is `moxon` where it was `idealos`.
