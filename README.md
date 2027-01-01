# Moxon

A research desktop OS built around one question: what would a desktop look like if a
persistent, versioned, syncable database replaced the filesystem?

It is a minimal Linux with its own hardware-accelerated scene-graph compositor, a
message bus that brokers permissions, a CRDT document database, and TypeScript apps.
Targets: Raspberry Pi 4 (the baseline is the 2 GB model with a 16 GB SD card) and an
aarch64 QEMU VM on Apple Silicon.

Moxon was called IdealOS until December 2026. A few stored formats and the
names older devices use still say `idealos`; [#1602](https://github.com/moxonhq/moxon-os/issues/1602) says which and why.

- [docs/feature-list.md](docs/feature-list.md): vision, decisions, architecture, risks
- [docs/implementation-plan.md](docs/implementation-plan.md): milestones M0–M14
- [docs/spikes.md](docs/spikes.md): spike results (KMS, the database, QuickJS and Servo)
- [docs/architecture.html](docs/architecture.html): an interactive map of every component and milestone
- [docs/architecture-overview.png](docs/architecture-overview.png) and [docs/architecture-diagram.png](docs/architecture-diagram.png): the architecture at a glance, and in detail (`make arch-diagrams` redraws them)

![Phase 0 compositor demo](docs/screenshots/phase0.png)

The same compositor on the QEMU image, through its KMS backend, with the Counter
and Notes apps open (the smoke test takes it):
[docs/screenshots/m1-kms-qemu.png](docs/screenshots/m1-kms-qemu.png). Apps in
windows, with the widget set and the shell (M5):
[docs/screenshots/m5-desktop.png](docs/screenshots/m5-desktop.png).

## Quick start (macOS)

```sh
make hosted        # compositor demo in a window: drag title bars, click to raise, Option+Tab
make mac           # the desktop with Music and the gallery in a window, at 2x on Retina (APPS="music notes")
make demo          # the desktop with the demo library: music, photos, PDFs, Markdown and a pretend inbox (see below)
make bench         # release build, redraws every frame, logs frame times
make text-bench    # a long document in a text area: ms per keystroke, caret move, scroll
make drag-bench    # moving and resizing a window of text: ms per frame, share of the screen redrawn
make bus           # the message bus broker; then, in another terminal:
make bus-bench     #   round trip and throughput through it (osctl bus bench)
make spike-db      # Spike C: Loro + SQLite + FTS5 at 10,000 docs
make spike-js      # Spike D: memory and startup of 8 QuickJS app processes
make spike-kms     # Spike A: wgpu -> KMS on virtio-gpu in a QEMU VM (needs lima + qemu)
make screenshot    # render the demo offscreen to docs/screenshots/phase0.png
make gallery-shot  # the widget gallery's whole window to docs/screenshots/gallery.png (see below)
make app-shots     # every app's window but the web browser's, to target/app-shots/ (see below)
make web           # apps in a web browser with stand-in services: http://localhost:8710/ (see below)
make browser-test app=clock data=testdata.json   # one app in the browser with your own test data
make desktop-shots # whole desktops of several apps (tools/desktop-shots/), to target/desktop-shots/
make demo-videos   # demo videos of the apps (tools/demos/), to target/demos/ (see below)
make test          # all Rust tests (includes a real GPU render-and-readback test)
make lint          # rustfmt, clippy, and the device-only compositor build
make lint-device   # clippy on the Linux-only KMS code, in the build VM
make sdk           # type-check the TypeScript SDK and run its tests
make apps          # gather the apps' sources in apps/ to install (nothing is compiled)
make apps-check    # type-check and unit-test the apps that have tests
make tools-check   # type-check and unit-test the TypeScript tools in tools/
make lint-sh       # shellcheck on the shell scripts (brew install shellcheck)
```

### On Ubuntu, or Windows with WSL2 (experimental)

The desktop in a window (`make demo`, `make mac`), `make web` and the app SDK
also run on Linux. `make demo WEB=no` has been tried on Ubuntu 24.04, on a virtual
display with no graphics card or sound. WSL2 runs the same Ubuntu, but **nobody has
tried this on a real Windows PC yet**: please [open an
issue](https://github.com/moxonhq/moxon-os/issues) saying how it goes.

On Windows, run `wsl --install` in PowerShell as administrator, restart, and do
the rest in the Ubuntu terminal. Then, on either:

```sh
sudo apt update
sudo apt install build-essential git make pkg-config curl libasound2-dev mesa-vulkan-drivers
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust; then open a new terminal
# and Node.js 22.18 or later, from https://nodejs.org/en/download

git clone https://github.com/moxonhq/moxon-os ~/moxon-os   # in the Linux home folder: /mnt/c is slow
cd ~/moxon-os
make demo WEB=no
```

- **Disk and memory.** The first build writes about 30 GB to `target/`. It ran out
  of memory with 6 GB and no swap, and finished with 6 GB of swap added. WSL2 gets
  half the PC's memory unless [`.wslconfig`](https://learn.microsoft.com/en-us/windows/wsl/wsl-config)
  says otherwise. If the compiler is killed, try `CARGO_BUILD_JOBS=2 make demo WEB=no`.
- **Graphics.** Under WSL2, expect drawing on the CPU, so slower than on a Mac:
  Ubuntu's Mesa has no Vulkan driver for the Windows GPU.
- **Not there yet.** Building images, `make deploy`, `make deploy-one`, and
  `tools/flash-sd`, `flash-usb` and `sd-wifi` work only on a Mac. Native Windows,
  without WSL2, isn't supported.

### What CI runs

CI has two suites. **Every push and pull request** (`.github/workflows/ci.yml`)
runs the checks that guard against breakage, each passing or failing the same
way every time: `make lint` and `make test`, `make sdk`, `make apps-check`,
`make tools-check`, `make lint-sh`, gathering every app to install, the app and
desktop screenshots, and the instruction counts of the compositor scrolling
HTML pages (`make bench-html`, `crates/compositor/bench`), which fail a PR more than 3%
above main's: counted under Valgrind, they repeat where times don't. **Nightly** (`.github/workflows/nightly.yml`, or Run
workflow on its Actions page) measures performance over time: `make html-bench`,
`pdf-bench`, `text-bench`, `drag-bench` and `db-bench`, their tables in the
run's summary and its `bench` artifact. The HTML renderer, simplehtml, is fuzzed
and gated by its own repository's CI ([moxonhq/simplehtml](https://github.com/moxonhq/simplehtml)). Wall-clock times on a shared runner
vary too much to fail a build, so nothing there gates a PR. A new check that
is repeatable belongs in `ci.yml`; a measurement, or a corpus that takes long
or keeps growing, belongs in `nightly.yml`. Device checks (`smoke-qemu`,
`lint-device`, `check-defconfigs`) and the Pi benches run by hand.

**Metrics** (`.github/workflows/metrics.yml`, on every merge to main and each
evening) record the project's numbers with `tools/metrics.ts`: lines of code,
tests, crates, apps, dependencies, app source sizes and, nightly, release binary
sizes. Each run appends a JSON line to `metrics.jsonl` on the `metrics` branch,
public at <https://raw.githubusercontent.com/moxonhq/moxon-os/metrics/metrics.jsonl>,
and [docs/metrics](https://moxonhq.github.io/moxon-os/metrics/) charts it. The Pi's
numbers (frame and GPU times, input to screen, database and bus waits, HTML layout
times, memory per process) come from
**Pi nightly** (`.github/workflows/pi-nightly.yml`), which runs `tools/pi-nightly`
at 3 AM on a self-hosted runner that can reach the Pi, started by a launchd agent on that Mac (GitHub starts scheduled runs hours late)
(`tools/setup-pi-runner`): it deploys main to the Pi, measures it and records the
numbers, and a number more than 10% from its median over the last 7 nights opens
(or adds to) an issue labelled `pi-nightly` (`tools/pi-alert.ts`). Anything else goes in by hand with
`node tools/metrics.ts record --source NAME KEY=VALUE...`.

Apps on the Mac, in four terminals: `make bus`, `make db`, `make hosted`, then
`cargo build -p app-host && cargo run -p osctl -- app install --watch fixtures/apps/notes`.
With no session on the bus, `osctl` runs the app itself, and `--watch` rebuilds
and restarts it whenever the app or the SDK changes.

### Demo mode

For showing the system to someone without signing in or importing anything,
start it with the demo library: eight songs on two albums, twelve photos from
four trips, seven Markdown documents and three PDFs, plus `maild --fake`'s
pretend inbox. Reader, started from the app menu, lists the PDFs.

```sh
make demo                     # on the Mac: Mail, Photos and Music open (APPS="photos reader")
rm -rf target/hosted-demo     # start the demo over from nothing
make image-rpi4-demo          # a Pi 4 image that starts in demo mode (any board: DEMO=1 tools/build-image qemu)
```

Every file in the library is made by `crates/demo-content` (`make demo-content`
writes it to `target/demo-content`): the songs are synthesized and encoded as
MP3, the photos are painted from noise as JPEGs with EXIF dates, the PDFs are
written byte by byte and the Markdown lives in `crates/demo-content/content/`.
So the repository holds no media files, and the whole library is CC0 (its
`LICENSE.md` says so). It's imported the way a USB drive would be: on the Mac,
`make demo` runs importd with `--dir target/demo-content` and imports it into a
fresh `target/hosted-demo`; a demo image carries it in `/usr/share/moxon/demo`
and imports it on the first boot (`usr/libexec/moxon/import-demo`; `rm
/data/demo-imported` and reboot to import it again).

### Mail, contacts and calendars from Google

maild talks to Gmail, Google Contacts and Google Calendar as an OAuth client you make in Google Cloud, once:

1. In the Google Cloud console, make a project and turn on the Gmail API, the People API and the Google Calendar API.
2. Set up its OAuth consent screen (External), add your Gmail address as a test user, and add the scopes `gmail.modify`, `contacts` and `calendar`.
3. Make an OAuth client of type **Desktop app**, and download its JSON.

Then sign in, on a computer with a browser:

```sh
osctl mail login --client client.json                                   # maild on this computer's bus
osctl mail login --client client.json --print yes | ssh root@pi osctl mail connect   # or a device's
osctl mail status
```

Signed in before contacts or calendars were added? Turn on the People API and the Google Calendar API and sign in again, so Google asks to allow them too; until then the Contacts and Calendar apps say so. While the consent screen's publishing status is "Testing", Google expires refresh tokens after seven days, and `osctl mail status` will then say the sign-in was refused; sign in again. Nothing secret is in this repository or the image: the client and token live in secretsd.

### One app's window as a picture

`make gallery-shot` captures the widget gallery to `docs/screenshots/gallery.png` at 2x
with no desktop running: no window opens and nothing joins your bus. The
`app-shot` example (`crates/app-host/examples/app-shot.rs`) runs a broker, the
compositor's desktop and the app in one process, waits until the app has drawn
and gone quiet, grows the window until its scroll views show all their content,
and crops the offscreen render to the window. Stand-ins for a device's services
run with them: a throwaway database, silent audio, a pretend system monitor and
network, a terminal whose shell lists a made-up home folder, and an import
service with an empty USB drive.

`make app-shots` does that for every app but the web browser (it needs Servo's
browser-host), to `target/app-shots/NAME.png`. An app's `screenshot.json` says
what to show: documents to put in the database first (Music's 25 pretend songs,
the editor's documents), text to click and type before the picture (opening the
Markdown document), and whether to run maild with its pretend Gmail account.
`import` makes up the drives, computers and folders the import service reports
(Files), and `behind` opens another app first, for apps that need one to look at:
the Inspector's picture shows it beside the Clock app it's inspecting. The same app gives the same picture every time: seeded
documents get fixed ids and times, and the system monitor answers with the
same minute of samples.

[`docs/screenshots/apps/`](docs/screenshots/apps/) is the record of how the apps look. On every
push to main, CI captures them (rendering with Mesa's software Vulkan) and
commits the pictures that changed, so the folder's history shows each app as
it evolved. Only CI writes there, since a Mac renders slightly differently. A
push to main can then find a screenshot commit ahead of it: `git pull --rebase`
first.

```sh
make gallery-shot THEME=dark SCALE=1    # to docs/screenshots/gallery-dark.png
make gallery-shot OUT=/tmp/try.png      # anywhere else, to compare
make app-shots APPS="music editor"      # just these
make app-shots THEME=dark               # to target/app-shots/dark/
cargo run -p app-host --example app-shot -- apps/editor/dist/sources.json editor.png --scale 2 --setup apps/editor/screenshot.json
```

### Apps in a web browser

`make web` serves the apps to a web browser, with stand-in services and test
data, for working on an app's UI without the compositor or a device:
`http://localhost:8710/?app=clock`. Each app runs from its TypeScript as it
does in app-host (the server strips the types as the browser asks for each
file). The page draws the app's scene ops as HTML elements named after their
kinds, styled by the system's sheet and the app's own, and answers the bus:
the database in memory, seeded from the app's `screenshot.json` (pick another
`screenshot-NAME.json` from the bar), and silent or empty stand-ins for the
rest. `&theme=dark` shows the dark theme; `webHost.db` in the console is the
database. It's an approximation: GPU effects, terminals, web pages and other
processes' surfaces are placeholders, an `html` node shows only its text, and
a service with no stand-in (it says so in the console) answers `unavailable`.
The code is in [`tools/web-host/`](tools/web-host/).

`make browser-test app=NAME data=FILE` does the same for one app with test
data of your own, and opens the browser at it. The file has a setup file's
form: `{"docs": [{"type": "ClockAlarm", "data": {...}}]}`, with `as`, `$link`
and `$blob` as in an app's `screenshot.json` (`$blob` files are found next to
the data file). It's read again on each page load, so edit it and reload.
Leave out `data=` to use the app's own `screenshot.json`.

### Whole desktops as pictures

`make desktop-shots` captures whole desktops, with several apps' windows arranged
on them, to `target/desktop-shots/NAME.png`: one for each scene in
[`tools/desktop-shots/`](tools/desktop-shots/). A scene gives the screen's
size and theme, the settings to start with (candy-cane title bars, the
background), and each window's app, place, size and clicks; each app's
`screenshot.json` documents come too. The `desktop-shot` example
(`crates/app-host/examples/desktop-shot/`) runs them with the same stand-in
services as `app-shot`, and holds the clock, the snow and animated shaders
still, so the same scene gives the same picture every time. CI captures them to
[`docs/screenshots/desktops/`](docs/screenshots/desktops/) beside the app
shots, so that folder's history shows how the desktop evolved. To add a scene,
add a JSON file to tools/desktop-shots/.

A scene can ask for a video as well, with `"video": {"seconds": 8, "fps": 30,
"scale": 1.2}`: the same desktop with the snow and animated shaders moving,
rendered frame by frame and put together by ffmpeg (`brew install ffmpeg`)
into `NAME.mp4`. The snowy candy-cane scene has one. CI keeps the videos with
each run (its "desktop-videos" artifact) rather than committing them.

```sh
make desktop-shots SCENES="candy-cane-snow shader-lab-wave"   # just these
make desktop-shots SCALE=1 OUT_DIR=/tmp/desk                  # smaller, elsewhere
make desktop-shots VIDEO_DIR=none                             # pictures only
```

### Demo videos

`make demo-videos` films the apps being used, to `target/demos/NAME.mp4`
(1920x1080, 60 frames a second): one for each scene in
[`tools/demos/`](tools/demos/). It needs ffmpeg. A scene sets up a desktop as
above, then its `film` lists what to do on camera: text to click, points to click
or drag between, typing, keys, scrolling, waits, captions, and new mail arriving.
The pointer glides from one to the next. The documents and mail are made up, so
nothing of yours is in a video, and games deal the same cards every time, so you
can film a scene again after the app changes. The steps are listed at the top of
`crates/app-host/examples/desktop-shot/main.rs`. To add a demo, add a JSON file to
tools/demos/.

```sh
make demo-videos SCENES="mail"             # just this one
make demo-videos OUT_DIR=~/Movies/moxon  # elsewhere
```

### Inspecting layout

The compositor lays out every window, so it can show you where everything went,
on the device or on the Mac:

- **Ctrl+Alt+I** boxes the node under the pointer: padding green, the gaps in a
  stack purple, content blue, with a label giving its type, id, size and classes.
- **Ctrl+Alt+O** outlines every node of the frontmost window, coloured by depth.
- **Ctrl+Alt+P** flashes each part of the screen as it's redrawn.

From a terminal (over ssh to a Pi, or `--socket target/hosted/bus.sock` for `make mac`):

```sh
osctl inspect windows                 # the app windows, frontmost first, with what each takes
osctl inspect tree --app org.moxon-os.music   # a window's nodes, where each is, its layout props
osctl inspect at 400 300              # the nodes under a point, outermost first
osctl inspect overlay hover on flash on      # the overlay, as the keys do (overlay off: all off)
```

Each window's line ends with what it takes in the compositor, by the
compositor's own count: `412 nodes, buffer 8.0 MB, images 1.2 MB, surfaces 31 MB`.
The buffer is the one the window is drawn into when windows are buffered (four
bytes a pixel at the display's scale, rounded up to 128-pixel steps; none until
it's first drawn, and none in `--screenshot` mode, which draws only at the end);
images are the decoded pixels of the pictures it shows (a picture in two windows
counts in both, and the GPU keeps a copy as big); surfaces are the frame buffers
a service shares for a surface node (a web page). The GPU's driver may keep more,
and the app's own process isn't counted here.

`osctl inspect click`, `move`, `type`, `key`, `action`, `scroll` and `drag` drive the
desktop as a person would, through the window manager like real input. The
compositor takes them only when started with `--inject`: `make mac` does; on a
Pi, add it to the compositor's line in a dev `/data/session.conf` (copy
`/etc/moxon/session.conf` first) and restart session. The image never turns it
on, apps can't send it whatever they're granted, and it's refused while a prompt
waits for the person.

```sh
osctl inspect drag 300 12 700 200     # drag a title bar
osctl inspect click --text New --app org.moxon-os.editor
osctl inspect action next-window      # Alt+Tab, whatever its keys are
osctl inspect action mail.archive --app org.moxon-os.mail
```

`action` asks for an [action](docs/keymap.md) by name, so a script keeps working when
the keys change. It prints who did it, and for `close-window` and `quit-app` what the
app answered (`done`, `holding`, `refuse` or `timeout`). It fails if nothing did it.

Nodes from a TypeScript app carry the name of the app function that made them,
which the SDK reads off the call stack: `const noteRow = (n) => hstack(...)` makes
nodes labelled `noteRow: hstack #12`, in the overlay and in `osctl inspect`. The
nearest named function wins, so nodes made right in the anonymous function given
to `openWindow` have no name. A `debug: "Name"` prop names a node by hand, and
`debug: false` leaves it unnamed.

`osctl inspect lint` looks for layout mistakes in every window (or one, with
`--window N` or `--app ID`), and exits 1 if it finds any:

```
window 5 "Music" (org.moxon-os.music) 252,124 1120×776, workspace 1, active
  warning  overflow      button #8 "Smart" sticks out of hstack #9 by 25 at the right
```

- `fixed-height`: the window gets taller and nothing in it grows or moves (the
  compositor lays it out again 100 pixels taller to see); give the part that
  should take the space `grow: 1`.
- `text-cut`: text needs more room than its node was given.
- `zero-size`: a node with text or children is drawn 0 wide or high.
- `overflow`: a node sticks out of its parent (a scroll view's content may).
- `cut-off`: a node is clipped with no scroll view to bring it into view.
- `truncated`, a note: a `truncate` label's text ends in "…".

`osctl inspect set` changes how one of an app's nodes looks while it runs, by
the number `inspect tree` gives it, and `osctl inspect reset` puts it back:

```sh
osctl inspect set 12 text="Hello there" --app org.moxon-os.editor
osctl inspect set 34 icon=pause size=20      # in the frontmost window
osctl inspect reset 12 text                  # just that prop; no node: the whole window
```

The change stays even if the app sets that prop again (a label counting clicks):
the app's new value waits, and comes back on reset. `inspect tree` marks what's
changed: `edited: text="Hello there" (was "Hi")`. Only how a node looks and is
laid out can change (`text`, `label`, `icon`, colours, sizes, padding, `hidden`,
`class`: the SDK's `INSPECT_EDITABLE`), not a widget's value, a secret field's
`secret`, or which terminal or web page a node shows; an icon must be one Lucide
has. A node the app makes again, or a closed window, loses its changes. They're
not saved on their own; `tools/ui-save.ts` writes them into the source (below).

To keep a change, save it to the app's source: `tools/ui-save.ts` reads the
window's tree, finds the call that made each changed node (the SDK sends where
it is, `debug_src`, as a file, line and column: apps run from their `.ts` files,
so that's the place itself), and writes the new value there:

```sh
node tools/ui-save.ts apps/editor --dry-run          # what it would change
node tools/ui-save.ts apps/editor                    # --window N for an app run by hand
ssh pi osctl inspect tree --app org.moxon-os.editor --json yes | node tools/ui-save.ts apps/editor --tree -
```

```
saved      src/main.ts:7   label #2 text = "Hello"
saved      src/main.ts:12  button #4 icon = "play"
not saved  src/main.ts:8   label #3 text = "Total": text is computed by a function, so it changes as the app runs: () => `Count: ${count()}`
```

Only values written out in the call's props change (`label({ text: "Hi" })`);
a prop it didn't have is added and one set to nothing is taken out. A value the
app computes, takes from a variable, or passes in a props object written
elsewhere is left for you, with where it is. A call that makes many nodes (a
list's rows) is one place, so saving changes them all, and two different edits
to it are a conflict. Source files changed since the app was built are refused:
rebuild, run and edit again. It exits 1 if anything wasn't saved.

On the desktop `tools/run-hosted` starts on a Mac, the Inspector saves without a
terminal: **Preview** says what ui-save would change in the chosen window's app,
and **Save** writes it, listing each change as saved or not and why. They go
through `devd`, a service only that desktop runs, which finds the app's folder
by the window's owner and runs ui-save with `--json`. The device has no devd, so
there the Inspector shows neither button (its Source tab works on both). Save changes only the source: the app
keeps running the sources it was installed with, and so does a relaunch from the
app menu, until the app is built and installed again. The edit–save loop below
does that for you.

The **Inspector** app (`apps/inspector`) does the same in a window: choose a
window, and its nodes are listed as a tree, followed as the app changes; choose
one (or press **Pick** and click it on screen, which the app doesn't hear; Escape
stops) to see its props in fields, and type to change them on screen a moment
later. An `icon` or `name` field shows the icon it names, and its search button
opens a picker of every icon the compositor has (the names in
`crates/osfonts/fonts/lucide-codepoints.json`, built into the Inspector),
narrowed as you type: selecting one, by click or arrow key, puts it on the app
straight away, **Done** (or Enter, or a double-click) keeps it, and **Cancel**
(or Escape) puts back what was there. Changed props are
marked, with the app's own value under them and a button to put it back; **Reset
all** puts back the whole window. A line along the bottom shows what the chosen
window takes in the compositor, as `osctl inspect windows` does. The **Source**
tab lists the source files of the window's app and shows the one you pick, to
read and copy but not change; with a node chosen it opens the file that made
it, at that line. On the Mac's desktop it shows the files in the repository as
they are now, through `devd`; on the device, the ones the app was installed
with (`inspect_source`), so an app installed as one `app.js` bundle has none to
show. The Inspector holds the `inspect` capability, which the
compositor's `inspect_*` methods need from an app (tools need nothing), so no
other app can read what's in your windows.

### The edit–save loop

This is the way to change an app's look on the Mac: edit it on screen in the
Inspector, save, and the app comes back built from the new source a moment
later. `make mac` sets it up for every app you name:

```sh
make mac APPS="notes inspector"
```

1. `make mac` starts the desktop, then a watcher for each app named
   (`osctl app install --watch apps/NAME`), which builds and installs the app
   and asks the desktop's `session` to launch it. Then every 400 ms it checks
   the app's folder and `sdk/src` (leaving out `dist`, `node_modules` and
   dotfiles), and when a file changes it builds, installs and launches again.
   `session` stops the running copy and starts the new one. What the watchers
   say is printed in the terminal. A failed build prints its error and waits
   for the next change, with the last good version still running.
2. In the Inspector, choose the app's window, change what you want, and press
   **Preview** to see what would be written, then **Save**.
3. Save writes the `.ts` files, the watcher sees them change, and the app
   relaunches from the new sources. Its new window shows your changes as the
   app's own values, with no **edited** marks. The old window is gone, so the
   Inspector chooses the frontmost window, usually the new one (choose it again
   if not), and no node: choose the next one to edit.
4. Edit again. The relaunched app runs the files Save just wrote, so the next
   Save finds its places in them too.

Editing the source in your editor goes through the same watcher, so the app
also relaunches on every save there.

Things to know:

- **Save before anything relaunches the app.** Edits live only in the
  compositor, and a relaunch makes a new window without them. So the watcher
  relaunching the app for an editor save, or a change to the SDK, throws away
  edits you haven't saved.
- **Save waits for the rebuild.** Save refuses a source file changed since the
  app was built. Wait for the app to come back before saving again: the
  watcher prints `session launched ID` when it has.
- **Not everything is saved.** As above, Save writes only values spelled out in
  the call. It reports the rest with where they are, and those you change by
  hand.
- **Only the apps named are watched.** One started from the app menu runs the
  sources installed when the desktop started. Watch it from another terminal:
  `target/debug/osctl --socket target/hosted/bus.sock app install --watch
  apps/NAME`.
- **Without the watchers** (`make mac WATCH=no`, or `tools/run-hosted
  --no-watch`), session launches the apps named once, and saved edits reach an
  app only when it's built and installed again: `osctl ... app install
  apps/NAME` once, or quitting and starting `make mac` again, which rebuilds
  any app whose sources changed.

### At 2x on a Retina display

On the Mac the compositor draws at the display's own scale: 2x on a Retina
display, with text and icons rasterized at full resolution, not scaled up. It
lays out in points, so a 2880x1800 window is a 1440x900 desktop (the log says
`hosted: 1440x900 logical at scale 2`). Nothing needs setting; `make hosted`
and `make mac` are both at 2x on a Retina screen.

`make mac` (`tools/run-hosted`) is the quickest way to try apps:

```sh
make mac                        # Music and the widget gallery
make mac APPS="music notes"     # ...or the apps you start with (folders in apps/)
make mac WATCH=no               # the apps don't relaunch as their sources change
rm -rf target/hosted            # start again from an empty database
make mac-default-bus            # on the bus make bus and make db serve: your own library plays
```

It builds what it needs, then runs a private desktop under `session`, as the
device does: its own `busd`, `permd`, `dbd`, `audiod` and `maild --fake` on a
private bus (`target/hosted/bus.sock`, data in `target/hosted/data`) and the
compositor in a window. Every app in `apps/` is installed (rebuilt only when its
sources or the SDK changed), so the top bar's app menu lists them all and
launches the one you choose; the apps you name start with the desktop, each
under a watcher that relaunches it as its sources change (`tools/hosted-session.ts`
writes `target/hosted/session.conf` and stages the apps; the edit–save loop
above). As on the device, each app runs in its own `app-host` with an `app:ID`
connection and the permissions its `package.json` asks for (there's no sandbox
on macOS). Apps that need services the Mac
doesn't run (Terminal's `ptyd`, Web's `browser-host`) are listed but can't do
their work. Services you have running on the default bus aren't touched. A fresh
database gets 25 pretend songs (`tools/seed-music.ts`) with no real audio, so
Music's lists, tables and playlists work but playing a song fails. Ctrl-C, or
closing the window, stops everything; what it all prints is in
`target/hosted/session.log`.

To play real music, `make mac-default-bus` (`tools/run-hosted --default-bus`)
joins the default bus instead, with your own database: songs imported with
`osctl import` play through the Mac's speakers. It starts only what isn't on
that bus already (audiod if `make audio` isn't running, then the compositor and
the apps), and stops only those. There's no `session` on that bus (`session`
has to start `busd` itself), so its app menu can't launch apps: start one with
`osctl app install apps/NAME`.

QEMU (`make qemu`) and the Pi draw at 1x: the KMS backend has no UI scale yet,
so the QEMU window shows its 1280x800 screen scaled up, softly, on a Retina
display.

Device images need two extra tools: `brew install lima qemu`.

```sh
make vm            # create the aarch64 Linux build VM (once)
tools/vm-clean     # list what's safe to delete in the VM, with sizes; --yes deletes it (--lint-target, --apt for more)
make check-defconfigs  # seconds: fail if Buildroot would silently drop a defconfig option
make image-qemu    # Buildroot image for QEMU  -> image/output/qemu (first build ~3 h)
make smoke-kms     # no image needed: the compositor's real display loop in the VM on a pretend display (vkms), ~20 s once built
make smoke-qemu    # boot it headless and check it, input included (~20 s); exits 1 on any failure
make smoke-deploy  # ...then rebuild, deploy binaries and apps over SSH, check everything restarted from them
make smoke-report  # ...then run the Pi's first-boot hardware report against it
make qemu          # boot it; serial console here, display in a window
make image-rpi4    # Buildroot image for the Pi 4 -> image/output/rpi4
make image-rpi3    # ...or for a Pi 3, rendering in software -> image/output/rpi3 (first build ~2-3 h)
make image-x86_64  # ...or for a 64-bit PC, started from a USB drive -> image/output/x86_64
make smoke-x86_64  # boot that in QEMU as a laptop would, beside a disk it mustn't touch (emulated: minutes)
RELEASE=0.1.0-beta.1 tools/build-image rpi4   # a Pi 4 image for people to download: no dev key, SSH or overlay (docs/releases.md)
tools/flash-usb /dev/diskN       # write the PC image to a USB drive
tools/flash-sd /dev/diskN        # write the Pi 4 image to an SD card (diskutil list external)
tools/flash-sd /dev/diskN rpi3   # ...or the Pi 3 image; both offer to preset Wi-Fi afterwards
tools/flash-sd /dev/diskN rpi3 MyWifi   # ...and preset that network without asking (prompts for its password)
tools/sd-wifi /dev/diskN [SSID [PASSWORD]]   # preset Wi-Fi on a flashed card: the Pi joins it on its next boot
make deploy HOST=192.168.1.50           # rebuild and push binaries and apps to a running dev image
make deploy HOST=localhost PORT=2222   # ...or to QEMU
make deploy-one BIN=dbd HOST=192.168.1.50   # build one binary in the VM, push it, restart only that service
tools/update-pi 192.168.1.50             # put a new image (kernel, firmware config, root) on the idle slot, keeping /data
tools/update-pi 192.168.1.50 --status    # which slot runs, which boots next, what was set aside
make pi-state HOST=192.168.1.50         # what's running, power, network, display, kernel warnings, session's log
make pi-report HOST=192.168.1.50        # hardware report + Spike A-D numbers -> image/output/reports
```

On Linux the image builds on the machine itself, with no VM: `tools/setup-build-linux`
once, then `tools/build-image` as above, which works in `~/moxon-build`. The Pi images
need an ARM machine, since browser-host (Servo) isn't cross-compiled for the Pi yet
(#1523). GitHub's **Release image** workflow builds the public Pi 4 image that way.

### On a PC

The x86_64 image (`image/board/x86_64`) starts 64-bit PCs with UEFI firmware from a USB
drive (8 GB or more). It was made for a Lenovo IdeaPad 130S-11IGM: Celeron N4000,
Intel graphics, and Wi-Fi by Realtek, Intel or Qualcomm, whose drivers and firmware it
all carries. Nothing in it needs AVX. Other PCs with Intel graphics should work; with
other makers' graphics the desktop is drawn on the CPU.

1. `tools/flash-usb /dev/diskN`, which offers to preset Wi-Fi as `flash-sd` does.
2. In the PC's firmware settings, turn **Secure Boot** off: GRUB and the kernel aren't
   signed.
3. Start from the USB drive with the firmware's boot menu. On Lenovo laptops F2 (or
   Fn+F2) at power-on usually opens the settings and F12 the boot menu.

GRUB's menu has "safe graphics" (no graphics driver, drawing on the CPU) and "Text
console" (kernel messages, then a shell) for when the desktop doesn't come up.

The system runs from the USB drive. At boot, `boot-disk` finds `/data` and the boot
partition only on the disk the root file system is on, so nothing is written to the disk
inside the PC, whatever is on it; `make smoke-x86_64` checks that by checksum. There's
no installer.

To move a PC to a newer image without erasing its drive, build the image and run
`tools/update-pc HOST` (`tools/update-pi` is only for the Pi). It writes the new version
to the root slot that isn't running, leaves `/data` alone, and puts "Moxon (previous
version)" in GRUB's menu. Restart to use it. If it doesn't come up, turn the PC off,
start from the drive again, pick the previous version, and make it the usual one again
with `tools/update-pc HOST --restore`. The image must hold the same dev key as the one on
the drive. `node tools/x86-update-smoke.ts --old OLD.img` tries all of that in QEMU.

Restart in the Apps menu (or `reboot`) comes back to the USB drive even when another
system, such as Windows, is first in the PC's boot order: `osctl boot again` asks the
firmware to start the same entry once more (the EFI variable `BootNext`, set from
`BootCurrent`). It changes nothing lasting, so after Shut Down the PC goes by its own
order again: use the boot menu, or put USB first in the firmware settings. Firmware may
ignore the request, and then a restart goes by that order too.

On a PC whose firmware offers S3 and that has a lid or a battery, closing the lid puts
it to sleep and opening it wakes it, and so does Sleep in the Apps menu; elsewhere (the
Pi, a PC on a desk) Sleep turns the screen off. Closed, it stays awake while it's
plugged in and the desktop is on another screen. Nothing on USB or the network wakes it
with the lid closed. If something does wake it, or it can't sleep, it tries again after
10 s, then less and less often. `osctl bus call session suspend` does the same from a
shell. The rules are in `crates/desk/src/lid.rs`, and the sleeping itself in
`crates/session/src/suspend.rs`.

After each wake the drive Moxon runs from is opened again and read, past the kernel's cache:
after a reset the kernel refuses to read a drive that calls itself removable until it's
opened. A USB drive that
isn't back within about 2 s is a new one to the kernel, and everything mounted from the old
one fails until a restart. If the drive can't be read for 10 s, a message fills the screen
with what happened to the drive and its port, what the kernel said, and a button to
restart. With the lid closed, a PC on battery turns off 3 minutes later; on the charger it
stays on, its own screen dark, and the message is there when the lid opens. It never turns
off for a drive that may only be slow. This is a helper that session starts before each sleep and that stays in memory: see `crates/drive-guard`.
`make smoke-x86_64-wake` takes the drive away from the PC image in QEMU to try it.

On a device with a battery, a note says so at 10%, and at 4% it shuts down cleanly after
a minute's countdown, which plugging in the charger stops. Asleep, it wakes for a few
seconds each hour, screen dark, to look. One wrong reading does nothing: see
`crates/desk/src/low_battery.rs`.

A long image build is best given its own copy of the source in the VM, as every
checkout otherwise shares `~/moxon`: `VM_IMAGE_SRC=moxon-pc tools/build-image x86_64`.

The image doesn't answer mDNS, so `moxon.local` doesn't resolve: use the Pi's
address, which Settings → Network shows (or `ip -4 addr` in Terminal).

To reach a new Pi without Ethernet, preset Wi-Fi on the card: `tools/sd-wifi`
writes the network's name and password to `wifi.txt` on the boot partition, and at
boot `S05data` saves it as a NetworkManager profile on `/data` and deletes the file.
It's an ordinary saved network afterwards (Settings → Network can forget it).
Both scripts take the SSID and password as arguments, and ask for whichever is
missing. A password given as an argument lands in your shell history and is
visible in `ps` while the script runs, so leave it off to be asked instead (`""`
means an open network).

`tools/build-image` makes an SSH key, `image/output/dev-key`, and bakes its public
half into dev images as root's only login. `make deploy` uses it, so reflash after
deleting `image/output`. Deploy builds with the image's own Buildroot toolchain
(`make device-bins`), copies every service binary to the writable `/opt/moxon/bin`
overlay and every app bundle to `/opt/moxon/apps`, and sends `session` SIGTERM.
init restarts it; session and its services prefer the overlay's binaries, and at
boot `install-apps` installs the overlay's bundles over the image's. The overlay
lives on `/data`, so it survives reboots, and documents are untouched.

A new kernel, firmware config or root file system doesn't need a reflash either.
The card has two root partitions (p2 is slot a, p3 slot b), and `tools/update-pi`
writes the image to the one not running. It puts that slot's kernel, device tree,
overlays and `cmdline.txt` in a folder of its own on the boot partition (`b/`,
the kernel gzipped to fit), and writes a `tryboot.txt` naming it with `os_prefix`.
`osctl boot tryboot` sets the firmware's one-time flag, so the next boot reads
`tryboot.txt` and any boot after that reads `config.txt` again. Once the new
slot is up and session, busd, dbd and the compositor answer, the script copies
`tryboot.txt` over `config.txt` (keeping `config.txt.prev`), and the new slot is
the default. If the new slot doesn't come up, pull the power: the Pi boots the old
one. `/data` stays, but the deploy overlay and `/data/session.conf` are set aside
as `*.before-SLOT`, since they belong to the old binaries (`--keep-overlay` keeps
them; `--restore` puts them back). The script refuses an image without the dev
key, which would boot and then refuse SSH.

On a new board, run `make pi-report` first. It records the board, storage speed, DRM
cards and connectors, Vulkan drivers and input devices, then stops the desktop to run
kms-probe with two and three buffers (Spikes A/B), runs the compositor flat out for
10 s, runs both benchmarks (Spikes C and D), and restores the desktop. A copy stays
on the device in `/data/reports`.

To see what a running device is doing, run `make pi-state`, or `system-state` at its
console (`/usr/libexec/moxon`). It changes nothing. It shows:

- the board, CPU clock, temperature and any undervoltage;
- memory and storage;
- session's services, and any it gave up on;
- the network and the display;
- kernel warnings;
- the end of session's log.

That log, `/data/log/session.log`, holds everything session and its services print,
stamped with seconds since boot like `dmesg`. It moves to `session.log.1` at 1 MiB.
The console shell writes to the screen directly.

## Layout

```
crates/protocol     bus envelope and scene-graph ops (shared by Rust and, via sdk/, TypeScript)
crates/busd         message bus broker: routing, pub/sub, sender identity, permission hook
crates/bus-client   async Rust client for the bus
crates/osctl        command-line tool: osctl bus ..., db ..., app ..., perm ..., backup ...
crates/db           the document store: Loro, SQLite, queries, live queries, links, blobs, schemas
crates/dbd          the db service on the bus
crates/permd        the perm service: grants, the audit log, permission prompts
crates/secretsd     the secrets service: an encrypted store, per owner
crates/ptyd         the pty service: shells on pseudo-terminals, parsed into screens
crates/browser-host the web service: Servo draws pages into surfaces (builds outside the workspace)
crates/netd         the net service: Wi-Fi and connections, over NetworkManager
crates/sysmond      the sysmon service: CPU, memory, GPU, disk, network and processes, from /proc and /sys
crates/backupd      the backup service: the database and its blobs to and from a USB drive, and offsite
crates/backup-server the offsite backup server (pm2 on a Linux server): encrypted objects, append-only for devices
crates/backup-crypto offsite backup encryption: the recovery code, the vault key and key file, encrypted objects
crates/audiod       the audio service: plays Track documents, gapless, and owns the queue
crates/importd      the import service: files from a USB drive or an SMB share (or a folder) into the database
crates/pdf          reading PDFs with hayro: metadata, outline, each page's text, a page as pixels
crates/mdns         Bonjour: looking up .local names, and finding file servers and printers
crates/print        talking to AirPrint printers: finding them, IPP, page placement and PWG raster
crates/printd       the print service: printers, the default one, and a queue of jobs for each
crates/computersd   the computers service: other computers' mouse and keyboard control this one, and a Mac's messages come through it
crates/chatd-matrix the Matrix chat service: an account's rooms and messages as documents (make mac; not on the device yet)
crates/chatd-imessage the chat service on the device: conversations a Mac shares, kept as documents, to read
crates/computer-link the encrypted connection between two of the user's computers
crates/remoted      the remote service: files on other machines over SSH, as documents written back as they change
crates/spelld       the spell service: checks spelling with Hunspell dictionaries (American English built in)
crates/schedd       the sched service: wakes apps at times they set, launching them if they aren't running
crates/pdfd         the pdf service: a Document's pages drawn into surfaces, each document read by a sandboxed worker
crates/drives       finding FAT and exFAT volumes on USB drives and mounting them, for backupd and importd
crates/app-host     one app's process: its JavaScript in QuickJS (or WebAssembly in Wasmtime), with the bus
crates/compositor   scene graph, wgpu renderer, window manager, hosted + KMS backends
crates/session      first process after init: starts and supervises services, sandboxes apps
crates/sandbox      the sandboxes session puts apps in, and importd and pdfd put their file readers in
spikes/             db-bench (C), js-bench (D), kms-probe (A/B): benchmarks to rerun on the Pi
sdk/                moxonkit: bus, database and live queries, signals, windows and widgets
apps/               the apps that ship with the system (counter, notes, gallery, terminal, settings, browser (Database), editor, files, styles, music, web, monitor, todo, reader)
schemas/            JSON Schemas for the system document types
image/              Buildroot external tree: defconfigs, kernel fragments, rootfs overlay
tools/              build VM, image build, QEMU, SD card, deploy scripts
docs/               feature list, implementation plan, architecture.html (an interactive map), screenshots
```

## Status: Phase 0

| Item | State |
| --- | --- |
| Monorepo, Makefile, CI workflow | Done. CI runs on GitHub (`moxonhq/moxon-os`) and passes. |
| `protocol`: bus envelope, framing, scene ops | Done, tested against the plan's JSON examples |
| Compositor scene graph (groups, rects, text, clipping) | Done, tested |
| Renderer: instanced SDF rounded rects, glyphon text per layer | Done; renders at 60 fps hosted on an M3 |
| Window manager v0: raise on click, drag by title bar, Alt+Tab | Done, tested. Both backends feed one `Seat`, so mouse, tablet and keyboard drive the same code. |
| Damage tracking | **Region damage works** (`damage.rs`): each frame's draw list is compared with the last one, layer by layer (a window and its dialogs), and only the rectangles that changed are redrawn, clipped with scissor rects (at most 4; past 60% of the screen it redraws everything). With direct scanout each buffer remembers which frames it missed, so a buffer that comes back three frames old gets three frames of damage. An idle scene draws nothing. A partial frame matches a full one pixel for pixel (a test). Not yet: a debug overlay showing the damage. |
| Headless render to PNG | Done (screenshots, future golden-image tests) |
| `session` supervisor with restart backoff | Done, tested on macOS. Stops its services on SIGTERM (SIGKILL after 2 s), so a restart leaves nothing behind. Gives up on a service that fails 5 times in a row without running a minute (a missing driver won't fix itself, and the restarts would bury the console shell); `launch` retries an app, and restarting session retries everything. With `log PATH` in `session.conf`, everything session and its services print also goes to that file, stamped with the time since boot (the image: `/data/log/session.log`, readable by root only, capped at two 1 MiB files); `console` services, such as the console shell, keep the terminal. Tested end to end on macOS and on a Pi 3B+. |
| Fonts | Built into the compositor, the same on every target (all SIL OFL): Inter (variable) as `sans-serif`, Space Mono (regular, bold and their italics) as `monospace`, so the terminal draws in it, Space Grotesk (variable), by name: `font-family: "Space Grotesk"`, and Anton, one narrow, heavy weight much like Impact. Emoji are in colour everywhere, in Noto Color Emoji (2.057, Unicode 18): what Unicode says is an emoji (👍, or ❤️ with its variation selector) takes that font, and plain symbols (❤ ✓ ▶ ©) stay in the text's. Emoji are missing from text drawn from its outlines: 256 physical pixels and up, stroked or shadowed, or in a transform. A style's `font-family` can also name any family installed on the device, falling back along its list to `sans-serif`, `serif` or `monospace`; on the image `serif` is DejaVu Serif. Local fonts only: nothing is downloaded, and apps can't bring their own yet (a font file is parsed inside the trusted compositor). |
| Images, transforms beyond translation | Not started. |
| KMS backend | **Output and input work** (M1): `compositor --backend kms` draws the scene with three page-flipped dumb buffers (Spike A's copy path), redraws only when the scene changes, and takes keyboard and pointer input through libinput and xkbcommon. Settings > Mouse sets how each mouse moves the pointer, now and when plugged in later: libinput's speed (`input.pointer_speed`, -1 to 1) and acceleration (`input.pointer_acceleration`, `"adaptive"` or `"flat"`), each device's own when unset. Tapping a touchpad clicks, and with two fingers it's a secondary click (`input.tap_to_click`, on without it). The pointer is a hardware cursor, so moving it costs no redraw (checked by eye in QEMU's window; screendumps leave it out). It picks the first DRM card with a connected display (on a Pi 4, `vc4`, not `v3d`). While it runs, the text console's keyboard and drawing are off, so keys don't also reach the console (on the Pi, a root shell); it exits cleanly on SIGTERM and gives them back. Mesa's shader cache lives on `/data/cache`. **Direct scanout** (Spike B, `--scanout`): where the GPU can import dma-bufs, the dumb buffers are exported and imported into V3DV, and frames are drawn straight into them, with no readback or copy. On a Pi 4 at 3440x1440 a frame went from 125 ms to 57 ms (window drags from 7 to 17 fps); lavapipe (QEMU, the Pi 3) keeps the copy path. A plain full-screen background is now the frame's clear colour, which a tiled GPU applies for free, not a quad shaded on every pixel: that took another ~22 ms off every frame. An empty desktop draws in 7 ms (60 fps), and each window adds about 1 ms; the demo's 20 windows drag at 28 fps. **Region damage** then brought a drag to 35 fps with 20 windows and 33 fps with 40, redrawing about 4% of the screen a frame. What's left is a fixed ~13 ms: a partial frame keeps the old pixels, and a tiled GPU then loads and stores every tile of the screen, which wgpu gives no way to limit to the damage. On the copy path only the damage is drawn, but the whole frame is still read back and copied. |
| Buildroot image for QEMU | **Built and booted** (Buildroot 2026.08.2, kernel 6.12.58). Boots to `session` in ~0.4 s under HVF; `/data` and the dev overlay mount; the compositor shows its first frame on virtio-gpu (lavapipe), finds QEMU's virtio keyboard and tablet, and moves a window dragged by its title bar and raises the next on Alt+Tab. `make smoke-qemu` checks all of this. |
| Buildroot image for the Pi 4 | **Built** on the first try (~45 min, reusing downloads): Pi kernel `stable_20250916`, V3DV Vulkan driver, firmware with the `vc4-kms-v3d-pi4` overlay, and the dev SSH key, in a 3.3 GB `sdcard.img` (4.4 GB once the root slots grew to 1 GB for the browser, 2.3 GB since the data partition starts at 256 MB and grows to fill the card on first boot). **Boots on a Pi 4 Model B (2 GB, rev 1.5)** to the desktop in 6.8 s, joins Wi-Fi from a preset, takes SSH, deploys and pi-report. The compositor renders on the GPU (V3D 4.2, V3DV) with direct scanout; the desktop uses 161 MB of memory, with 445 of the 512 MB GPU pool free. `post-image.sh` also checks for `v3d` (built into the kernel): the image has no software renderer to fall back on. On a 3440x1440 monitor the picture once dropped out after a while: that mode needs a faster core clock than the default, so `config.txt` sets `hdmi_enable_4kp60=1` (not yet tried on the board; the Pi runs a little warmer for it). |
| Buildroot image for the Pi 3 | A stand-in until a Pi 4 is on hand (`make image-rpi3`): the same kernel, partitions, services and apps, with Pi 3 firmware (`bootcode.bin`, `start.elf`), the 3B and 3B+ device trees and the `vc4-kms-v3d` overlay. The Pi 3's GPU has no Vulkan driver, so the compositor renders with lavapipe, as under QEMU: slower, and no measure of the Pi 4's GPU path. 1 GB of memory. **Boots on a Pi 3B+** to the desktop on 1080p HDMI, joins Wi-Fi from a preset, and takes SSH and `make deploy`. Its drivers are xz-compressed modules, so the image builds host and target kmod with xz and uses kmod's `modprobe` (the kernel runs it to load `brcmfmac-wcc`); `post-image.sh` fails the build if `vc4` or `brcmfmac` is missing from `modules.dep`. A 1080p frame takes about 250 ms (4 fps at best). Rendering 720 rows and letting the display scale them up (`compositor --render-height 720`) made text fuzzy without a visible speed-up, so it's opt-in; an OpenGL ES 2.0 renderer is filed under Future projects in the plan. |
| Lima build VM, image build, QEMU boot | Run end to end. |
| SSH deploy | **Works against QEMU**: `make smoke-deploy` rebuilds, pushes every service binary and app bundle, and checks that session, each service and the apps restarted from the overlay with the old shell gone. Also run against a Pi 3B+ over Wi-Fi. |
| Hardware report (`make pi-report`) | **Works against QEMU**: `make smoke-report` runs it end to end and checks every section, both kms-probe runs, the compositor finding input, both benchmark tables, and that the desktop comes back. **Run on a Pi 3B+**: all sections completed (kms-probe, the compositor, both benchmarks), and the desktop came back. **And on a Pi 4**, with the direct-scanout probe beside the copy path. |
| SD card flashing | **Works**: `tools/flash-sd` wrote the Pi 4 image to a 15.5 GB card, and its four partitions read back on the Mac. `tools/sd-wifi` (Wi-Fi preset) tested against a copy of the image attached as a disk; the Pi side, against QEMU's NetworkManager in `make smoke-qemu`, and on a Pi 3B+, which joined the preset network on first boot. Both scripts take the SSID and password as arguments. After writing, `flash-sd` reads back the partition table and 16 MB of the root partition and compares them with the image (not the boot partition, which macOS mounts and writes to): it caught a card that took a whole image and kept none of it. |

### Message bus (M2)

| Item | State |
| --- | --- |
| `busd` broker | **Works** on macOS and in the QEMU image, where session starts it on `/run/moxon/bus.sock` and `make smoke-qemu` sends a request through it. Routes requests by service name and rewrites request ids, so two clients can both use id 1. A request ends with exactly one answer: the service's, a broker `timeout` (default 30 s, or `timeout_ms`), `service_gone`, or nothing after the caller cancels. Also handles pub/sub with `prefix.*` wildcards, and stamps every message with its sender (a client's own `from` is dropped). Each connection's outgoing queue is bounded at 4096 frames, 16 MiB and 256 descriptors; a connection that stops reading is dropped, except a tap, which just misses trace messages. Each connection may also have at most 1,024 requests waiting for answers, 256 subscriptions and 64 names (past them the broker answers `limit_exceeded`), and a request waits at most an hour. A **streamed request** (`"stream": true`) instead gets any number of `stream` frames from the service before its response, has no timeout, and ends when the service responds, the caller cancels, or either side disconnects (each connection may have 256 open, apart from the 1,024). It raises its own open-descriptor limit at startup (the default is 1,024). The permission hook follows the grants permd publishes (M6, below). |
| Who may connect | Through the socket: only the broker's own user or root, checked with peer credentials, in an owner-only directory; these connections are trusted (they may claim service names and tap the bus). **Identity by construction:** session starts `busd` with session's own connection already in place (`bus=broker` in `session.conf`), and for each `bus=system` or `bus=app:ID` service makes a socket pair, gives the service one end (`MOXON_BUS_FD`) and hands the broker the other with `adopt`, which only session may call. An app's messages are stamped with its app id; it can't claim names or tap. If `busd` dies, session restarts it and the services that had connections. An app can't reach the socket itself: its sandbox (M6) allows it no new sockets. |
| File descriptors | Requests, responses and publishes can carry up to 16 (`SCM_RIGHTS`), declared as `"fds": n`; each subscriber gets its own copies. A message whose descriptors didn't arrive drops the connection. |
| `bus-client` | Async Rust client: typed `hello`, `list`, `claim` and `release`, requests (dropping one before it finishes cancels it), streamed requests (dropping the stream cancels it), subscriptions (dropping the last one on a pattern unsubscribes), publishing, serving claimed names (and streaming answers), and descriptors on all of them. It refuses to send a message over the broker's 4 MiB frame limit (`limit_exceeded`) rather than lose the connection. Uses the connection session handed over when there is one. |
| `osctl bus` | `list`, `hello`, `call`, `stream` (a streamed request, one JSON line per part), `pub`, `sub`, `tap` (a live trace of every message), `echo` (a test service), `bench`. |
| Benchmarks | `osctl bus bench`, through a running broker. Apple M3 Mac (release build): 37.5 µs round trip p50, 290,000 requests/s with 64 in flight, 1.24 million publishes/s. QEMU image on the same Mac (`make smoke-report`, 3 s runs): 18.5 µs p50, 262,000 requests/s and 1.47 million publishes/s with 64-byte payloads; 47.7 µs, 124,000 requests/s and 237,000 publishes/s with 4 KiB. `make smoke-qemu` checks a 1 s run. `make pi-report` runs it on a Pi; not yet run there. |
| Schema and TypeScript types | `crates/protocol-schema` exports the wire types (and the protocol's constants and broker error codes) as JSON Schema to `crates/protocol/schema.json`, and `tools/gen-protocol.ts` generates `sdk/src/protocol.ts` from it; `make protocol` does both. The broker's own methods (`hello`, `claim`, `release`, `list`, `adopt`) and the tap's trace events have typed params and results in `protocol::broker`, exported the same way. A Rust test and a tools test fail when either file is out of date. The generator fails on any schema it doesn't understand instead of writing `unknown`. |
| Randomized tests | Seeded, dependency-free, and part of `cargo test`: the router gets random traffic across connections that open, close and get adopted, with its tables checked after every event and every forwarded request checked to end exactly once, answered only by the service it went to, with stream frames reaching only the requester of an open streamed request; the frame decoder gets random and damaged frames; a live broker gets garbage from 64 connections at once and must keep serving and forget them all. `BUS_FUZZ_SEEDS=n` runs longer: 100,000 router seeds (200 million events) and 50 million damaged frames pass. Planted router bugs are caught. No coverage-guided fuzzing yet (`cargo-fuzz` needs a newer nightly than this machine has). |

### Database (M3)

| Item | State |
| --- | --- |
| Document store (`crates/db`) | **Works** on macOS. Each document is a Loro document; one SQLite transaction (WAL) per change writes its snapshot or incremental update, a JSON copy for queries and an FTS5 row for search, as Spike C measured. Updates are JSON merge patches that write only what changed; updates are folded into the snapshot every 64. Every change belongs to a change set recording when and who. Deleting keeps the state for history. Documents are at most 1 MiB of JSON. |
| Queries | A Mongo-style filter (`$eq`, `$ne`, `$gt`/`$gte`/`$lt`/`$lte`, `$in`, `$nin`, `$exists`, `$contains`, `$and`, `$or`, `$not`, and the link operators below) compiled to SQL. Field paths are validated and inlined so expression indexes match (a test checks the query plan); values are always bound. Comparisons are typed. A reference evaluator agrees with the SQL on random documents and filters (100,000 filters pass). Search matches every word, with FTS5 syntax treated as text. |
| `dbd` (the `db` service) | Serves documents, queries, search, history, `watch`, links, snapshots and blobs on the bus; records each change under the caller's stamped identity. Session starts it as a system service; on the device the database is `/data/db/moxon.db` (`idealos.db` on one from before the rename), with `snapshots/` and `blobs/` beside it. `make db` runs it on the Mac. |
| History and undo | Every change set's effect on each document is kept as Loro versions. `history` lists a document's changes, `at` reads it as of any of them (even after compaction), and `diff` lists the fields that differ between two. `undo` reverts a change set with a new one, so the undo is in history too and undoing it redoes: an update's fields go back (later changes to other fields stay), a create is deleted, a delete restored. A randomized test checks this against a model (1,000 seeds pass). |
| Live queries | `watch` takes a query as a streamed request. The first part is the result; each later part is a diff (`added`, `changed`, `removed`, and the full `order` whenever something was added or moved). A lone write is shown at once; while writes keep coming they collect for 16 ms after each re-run, so a burst is a few parts, not one per write. Then a live query re-runs only if a changed document was in its last result or matches its filter now, checked with the query's own SQL limited to the changed rows (queries with an offset always re-run): in the benchmark, 2,036 of 2,500 candidate re-runs were skipped, and refreshing 20 live queries after a write fell from 126 ms to under 1.5 ms on the Mac. Cancelling or disconnecting stops it; dbd keeps at most 4,096. A randomized test applies every part to a client's copy and checks it against running the query again (2,000 seeds pass, including offsets, and planted bugs in the diff and in the skip rule are caught). Not yet: sharing one run between identical queries. |
| Links | A field whose value is `{"$link": "<id>"}` links to that document. Links live in the document's data, so history, undo and sync carry them; each write also rewrites the document's rows in a `links` table (schema version 3), so they're followed both ways: `links` lists a document's links out and in (and whether each target exists), and filters match `{"from": {"$link": id}}` (that field, a field under it or an item of it), `{"$linksTo": id}` and `{"$linkedFrom": id}`. Targets may be missing; a deleted document's links leave until it's restored. A randomized test checks the table always matches the documents through creates, updates, deletes and undos. Graph queries are one hop for now. |
| Blobs | Immutable files named by their SHA-256 (`blobs/ab/cdef…`, read-only), stored once however often they're added. `put_blob` takes a regular file or memfd as a passed descriptor and is read off the store's thread; `get_blob` answers with a read-only descriptor. Documents refer to them with `{"$blob": "<hash>"}`, only to stored ones, and `blob_info` counts the live references. SHA-256 is our own 120 lines, checked against the NIST vectors, instead of a dependency. Each version records the blobs it uses, so history compaction can delete the ones nothing needs. |
| System schemas | `schemas/` holds JSON Schemas for App, Bookmark, Contact, Document, DocumentText, Email, Feed, FeedItem, Image, Label, MailAccount, Message, Palette, Playlist, Setting, StyleSheet, TextDocument, Thread and Track. Writes of those types are checked (unknown fields allowed; other types are free-form), and each schema's `x-indexes` become `(type, field)` expression indexes, which the compiled queries use. Each holds only the documents of the types that list its field, as every index a new document is in adds to what's written. When a system changes that, dbd builds them again in the background, one at a time. Fields in its `x-bodies` (an email's text and page tree) can be kept compressed in a table of their own instead of in the JSON copy; `osctl db bodies apart` moves a database to that and `together` back, a few documents at a time in the background; an older system can't open one with bodies apart until it's moved back. dbd checks the subset of JSON Schema they use itself, and a schema using anything else fails a test, so no keyword is silently ignored. `schemas` returns them. |
| History compaction | **Built** (M8): dbd runs it daily, and `osctl db compact` runs it now. Everything from the last 30 days stays; older, a document keeps its last version of each day, and after a year, of each week; creations and pinned versions (`osctl db pin`) always stay. Then blobs no live document and no kept version uses are deleted, after a day's grace for uploads, along with blob files the database never recorded. Loro keeps every edit, so documents don't shrink: the space comes back from blobs. History dated before 2025 (written while the Pi's clock was unset) is never thinned. Because weekly versions are kept for good, what it frees is blobs that were only ever in versions it thinned out (a photo replaced the same day, say); a blob in any kept version stays. Not yet: a way to purge, so deleted documents keep their blobs forever, for undo. |
| Trimming and vacuuming | **Built**: `osctl db trim TYPE [WHERE] [--unset F,G]` rewrites matching documents as their current state alone (a Loro shallow snapshot), dropping their history and any fields named, a batch at a time so dbd keeps answering. Then `osctl db vacuum` writes a compact copy of the database beside it and swaps it in, giving the freed pages back (it needs room for that copy, checks it before using it, and dbd answers nothing else meanwhile). From then on the file shrinks by itself: after each daily compaction dbd gives freed pages back, a few at a time, keeping some for new documents. Trimming the Pi's mail of its unused HTML: about 81 KB an email to 8 KB in a test on sampled mail, and that test's file from 293 MB to 35 MB. A trimmed document keeps one version, its state when trimmed; later edits are recorded and undone as usual. |
| Backups | **Built** (M8): `backupd` copies the database and its blobs to a USB drive formatted as exFAT, and restores them. A drive becomes a backup drive in Settings > Backup (or `osctl backup setup sda1`), which puts an `moxon-backup` folder on it; a backup starts then, whenever one is plugged in and its newest backup is over an hour old, and daily while it stays in. Each backup is a fresh dbd snapshot plus the blobs it records that the drive doesn't have yet, so later backups copy only what's new; blobs are checked against their SHA-256 both ways, and a database copy is checked before it's kept. Each device keeps its newest 30 backups on a drive (several devices can share one), and blobs no kept backup records are deleted. Restoring copies the blobs back, then has dbd restore the database (the state it replaces is kept as a snapshot); a backup of another device makes this device that one, which is how a new SD card gets an old one's data back. The drive is mounted only while it's being read or written. Backups hold documents and blobs only, not secrets or Wi-Fi passwords, and aren't encrypted yet. Tested end to end against a directory standing in for the drive, and in QEMU against an exFAT disk. |
| Imports | **Started** (M14): `importd` copies files into the database as typed documents: `.txt` and `.md` as `TextDocument`s, pictures as `Image`s with their bytes as blobs, music as `Track`s with their tags (lofty), length and embedded cover, and PDFs as `Document`s: the file as a blob, what it says about itself (title, author, dates), its page count and size, its outline with the page each entry goes to, and a 256-pixel thumbnail of the first page, with each page's text in a `DocumentText` of its own (the first 2,000 pages, 4 MB or 15 s of text), so search finds the page. A PDF that needs a password comes in by its name, marked `locked`; one that can't be read fails alone. PDFs are read with hayro (pure Rust) through the `pdf` crate, which pdfd shares. Files come from a USB drive (FAT or exFAT, by its volume serial number, `usb:1A2B-3C4D`; listed by `osctl import drives`, mounted read-only only while in use), an SMB share by address (`smb://user@host[:port]/share`, mounted read-only with the kernel's CIFS client only while in use, or on a Mac under `make mac` with NetFS, as the user running it, its password kept in secretsd), or, for development, a folder under importd's `--dir`. Each document records where it came from and the file's hash, so importing again skips what's there. Computers sharing files on the local network are found with Bonjour (an mDNS query for `_smb._tcp`, its answers read by our own bounded parser, `crates/mdns`; `osctl import computers`), and a computer's shares are listed by signing in to it (`shares`; `osctl import shares HOST USER`): a small SMB 2.0.2/2.1 client of our own (NTLMv2 in SPNEGO, HMAC-SHA256 signing, `NetrShareEnum` over the `srvsvc` pipe on `IPC$`), which runs in `import-reader`'s sandbox on a TCP connection importd opens and hands it, since what a computer answers is as untrusted as a file. `osctl import login`, `browse`, `run` and `status` drive it. Tried against macOS File Sharing from QEMU (a Mac account needs Windows File Sharing ticked in its File Sharing options). Each import is one change set, so it undoes in one step. The **Files** app (`apps/files`) shows the USB drives plugged in as buttons, and the computers on the network below them (choose one, sign in with an account on it, and pick one of the folders it shares; the password is kept for opening it), browses a drive or a share, asks for its password once, and imports ticked files or folders with progress and an Undo button. importd runs as root (mounting needs it), so it decodes nothing itself: music tags, picture sizes and PDFs are read by `import-reader`, from files importd opens and passes it, in the tightest sandbox (its own Unix user, no network, no file it may open, nowhere to write, 384 MB of memory, 30 s a file; a hostile PDF that asks for more, as some do, fails that file alone). A reader that crashes or hangs fails that one file, and importd checks every field it answers. Files are opened with `openat2`, so no symbolic link on a share leads anywhere else. |
| Music playback | **Started** (M11): `audiod` plays `Track` documents and owns the queue (play, pause, next, previous, seek, volume, shuffle, repeat, play next), so music keeps playing with no app open; apps, the top bar and `osctl audio` are remote controls that follow `watch`. It reads each track's blob from the open file db hands over, decodes it with symphonia (MP3, AAC, ALAC, FLAC, Vorbis, WAV, AIFF), converts it to the output's rate with its own windowed-sinc resampler, and plays it through ALSA (CoreAudio on a Mac, so `make audio` plays through its speakers) with cpal. Tracks join without a gap, sample-exact, even across sample rates; one heard to its end gets its `playCount` and `lastPlayed` updated. With no sound device it plays silently, keeping time. Settings > Sound picks the output (one per sound card) and levels loudness from each track's ReplayGain tags, by song or by album; audiod follows both settings as they change, without losing its place. In the image it plays through ALSA: in QEMU to virtio-snd, which `tools/run-qemu` plays through the Mac; on the Pi 4 to HDMI or the headphone jack (not yet tried on hardware). The **Music** app (`apps/music`) browses albums, artists, genres, years and songs with a search, plays an album or a song, and follows audiod in a bar along the bottom (position, shuffle, repeat, volume) and a Now Playing page (a large cover, where the track is and the controls, with Up Next beside it; the bar's cover opens it); each track can be rated from one to five stars, and playlists are `Playlist` documents: the listener's own, which link to tracks in an order they choose (add from any song's menu or an album, move up and down, remove, rename, delete with undo), and smart playlists, whose rule (rating, when added, played or not, artist, genre, order, how many) is a live query that keeps itself current; five come built in (Top rated, Recently added, Never played, Most played, Recently played). It holds `Track` read and write (for ratings), `Playlist` read, write and create, and `service:audio`, and audiod reads tracks as the app. The top bar has a media control the compositor draws (previous, play or pause, next, and what's playing, which opens Music when clicked), and the keyboard's media keys (play/pause, next, previous, stop, volume, mute) go to audiod wherever the focus is, with Music closed; no app sees them. Not yet: choosing the output, and reordering playlists by dragging. |
| Mail | **Built** (M10), tried on the Mac with a real Gmail account (a first sync of 2,000 emails in about 17 minutes, paced by Gmail's quota): `maild`, a service, keeps a Gmail account in sync as `Email`, `Thread`, `Label` and `MailAccount` documents (the newest 2,000 messages, then Gmail's history every minute, and a slow backfill of older mail, 100 messages a minute), whether any app is open or not. `osctl mail status` and Mail show how many emails are stored and their bytes. Apps need only the database: they change mail by changing documents (an email's labels, marked `pending`; a new `Email` with `outbox` set), which maild tells Gmail over HTTPS, so changes made offline go when the network is back. `osctl mail login` signs in with Google's loopback OAuth flow (see below), and maild keeps the tokens in secretsd. The **Mail** app (`apps/mail`) lists mailboxes with unread counts and threads from a live query, opens a thread beside them, and writes new mail, replies and forwards. `maild --fake` serves a pretend account, which `tools/run-hosted` uses. Label as and Move to put your Gmail labels on conversations. An email's HTML shows as HTML: maild has `html-worker`, a separate program in the tightest sandbox, turn it into a simple HTML tree ([simplehtml](https://github.com/moxonhq/simplehtml)), which the compositor's `html` node lays out and draws with no scripts or remote content; Tab moves through its links, a `mailto:` link starts a message and a web link opens in the web browser. Not yet: attachments as blobs, pictures in HTML email. |
| Feeds | **Started** (#352): `feedd`, a service, keeps the RSS feeds subscribed to as `Feed` and `FeedItem` documents, fetching each when it's added and every 30 minutes, whether any app is open or not. Feeds are fetched by `net-fetch` (`crates/fetch`), in a sandbox of its own: HTTPS only, from public addresses only (every address a name resolves to is checked, and the connection goes to a checked one), each redirect checked again, time and size capped, ETags sent, nothing about the user sent; plain `http:` is never fetched (an `http:` feed is tried once as `https:`). Each is read by `feed-worker`, in the tightest sandbox: RSS 2.0, 0.9x and 1.0, each item's HTML turned into a simple HTML tree with its links resolved against the feed. A feed that fails says why on its Feed and is tried again later, less often each time. The **Feeds** app (`apps/feeds`) subscribes by address, lists every item, the unread ones or one feed's with unread counts, searches them, and shows an article in the `html` node, marking it read; links are shown to copy. Not yet: Atom and JSON Feed, pictures from the web, opening links in Web, and keeping old items only so long. |
| Contacts | **Built**, checked against maild's pretend account (not yet a real one): maild also keeps the Google account's contacts (the People API) as `Contact` documents, both ways: every contact on the first sync, then only what changed (People's sync token, every minute with mail), and edits apps make (marked `pending`) written back, new ones created and deleted ones deleted at Google. An edit made at Google meanwhile is caught by the contact's etag, and the app's version written over it. The **Contacts** app (`apps/contacts`) lists them by family name with search, shows one as a card, and edits, makes and deletes them (emails, phones, addresses, websites, organization, title, birthday, notes). It needs only the database. Not yet: photos, contact groups, Google's "other contacts". |
| Web pages | **Started** (M13): `browser-host` runs Servo and claims `web`; the **Web** app (`apps/web`) opens a page and shows it in a `surface` node, with an address bar, back, forward and reload, and bookmarks in a sidebar beside the page: `Bookmark` documents (an address and a title), added and removed with the star, opened with a click, renamed or deleted from a secondary click; a new install starts with three (Servo, Wikipedia, MDN), made once, so deleting them doesn't bring them back (the `web.seeded` Setting). Servo draws offscreen on the GPU (V3D on a Pi 4, the M3 on a Mac, Mesa's CPU renderer in QEMU), browser-host copies each frame into shared memory, and the compositor shows it and sends the page the pointer, wheel and keys. It builds natively in the VM (`tools/build-browser-host`), not with Buildroot, and the image adds fontconfig and CA certificates for it. Checked on the Mac, in QEMU and on a Pi 4 (V3D, GLES 3.1); HTTPS needs the right time, which the image now gets with ntpd. Not yet: tabs, history, bookmark folders and reordering, WebGL on the device, zero-copy frames, and a sandbox (it runs pages and their JavaScript with no sandbox yet). |
| Snapshots | dbd takes one a day (none if nothing changed) with `VACUUM INTO`, on a connection and thread of its own so requests carry on while a big database is copied; it checks hourly, first 10 minutes after starting. It keeps every snapshot from the last day, then one a day for a week, as many of those as fit in a quarter of the disk without leaving less than 15% free (2 GB on a big disk), and skips a snapshot that wouldn't fit rather than fill the disk; half-written copies are deleted. `snapshot` takes one now (also off the store's thread) and `snapshots` lists them. `restore` copies one back over the live database after saving the current state as a snapshot, so a restore can be undone; it refuses damaged snapshots, ones from a newer build and ones from another device (unless restoring a backup, which adopts it), migrates older ones, and live queries re-run against the restored data. |
| `osctl db` | `create`, `get`, `update`, `delete`, `query`, `search`, `history`, `at`, `diff`, `changes`, `undo`, `watch` (prints the parts as JSON lines; `--count N` stops after N), `link`, `links`, `schemas`, `snapshot`, `snapshots`, `restore`, `put-blob`, `get-blob`, `blob-info`. |
| Benchmark (`make db-bench`) | `store-bench` fills a fresh store with 10,000 emails (~2 KB bodies, each linked to a Contact) and times creates, updates, old versions, undo, live query refreshes, queries through the filter language and schema indexes, link queries, search, snapshots and blobs, checking the copies agree. `make pi-report` runs it on the device. Apple M3 Mac: create 0.44 ms and update 0.39 ms p50; inbox query 0.6 ms; all 825 mail from one sender 13 ms; rare-word search 0.3 ms; snapshot of the 96 MB database 0.25 s; blobs at 150 MB/s. The QEMU image on the same Mac (`make smoke-report`, which runs it through the hardware report): create 0.25 ms, update 0.28 ms, live refresh after a write 1.1 ms, all mail from one sender 8.7 ms, snapshot 0.1 s. SQLite's planner needs statistics to pick the right expression index (one query went from 38 ms to 13 ms), so the store runs `PRAGMA optimize` when it opens and dbd hourly. |
| Not done | The Pi benchmark (no Pi yet). |
| Collaborative text | `splice` (M5) edits a string field as Loro text: an insert and delete at a character position, which merges with other edits instead of replacing the string. |

### App runtime (M4)

| Item | State |
| --- | --- |
| Compositor on the bus | **Works** hosted and in the QEMU image. It claims `compositor` on a bus thread that hands requests to the frame loop and wakes it (a winit user event hosted, a socket pair in the KMS loop's `poll`), so rendering never waits on I/O. `open_window` is a streamed request: its first part names the window, later parts are the window's events, and the window lasts exactly as long as the request, so an app that exits or crashes leaves nothing behind. Each window gets a frame the compositor draws (title, close button) and a content area. Apps name nodes with their own ids, translated per window, so an app reaches only its own nodes; a commit is checked whole before any of it applies, only the window's opener may commit to it, and a window holds at most 20,000 nodes. |
| Widgets so far | `vstack` and `hstack` lay out their children (`gap`, `padding`, sizes from props or content); `label`; `button`, drawn pressed while held, with clicks sent to the app; `rect`, `text`, `group`. Presses go to the topmost window only. New windows open side by side, then in rows. M5 replaced this with taffy layout and the full widget set (below). |
| `app-host` | One process per app: QuickJS (rquickjs) runs the app's TypeScript sources, an ES module per file, after a prelude that provides `console`, timers and `__moxon` (requests, streamed requests and cancels on the bus). Everything runs on one thread; JavaScript and Rust exchange only ids and JSON. It ends when the app exits or has nothing left to wait for; errors in callbacks are logged and the app carries on. 256 MB heap limit. An app whose code is a WebAssembly component (`app.wasm`) runs in Wasmtime instead, on the same timers and bus: it's built against `sdk/wit/app.wit`, gets clocks, randomness and printing from WASI but no files or sockets, and is held to 256 MB and 10 seconds a call. It can hand jobs to workers, more instances of itself on threads of their own (`src/workers.rs`), to compute on every core. |
| `moxonkit` | `request`/`stream`; `db` (`query`, `get`, `put`, `update`, `remove`, `search`, and `live`, a signal that follows `watch`); SolidJS-style `signal`, `effect`, `memo`, `batch`, `root`; `openWindow`, `vstack`, `hstack`, `label`, `button`, `rect`, and `each` for keyed lists. UI is built once; function-valued props are reactive, only changed values are sent, and ops go out as one commit per microtask. Tested against a fake app-host (`sdk/check`). |
| Apps | Counter and Notes (a live list of Notes that can add one), now test apps in `fixtures/apps`: only the QEMU image carries them, for its smoke test. Apps run from their TypeScript: `tools/build-app.ts` gathers an app's files, as written, into `dist/sources.json` beside `dist/manifest.json`, and `app-host` strips the types as each loads (`crates/app-host/src/modules.rs`); [loading](docs/app-loading.md) has what that costs. An app in Rust has a `Cargo.toml` instead of `src/main.ts` and is compiled to `dist/app.wasm`: Mandelbrot (`apps/mandelbrot`) is the first, and draws its map's pixels itself, on every core. |
| Installing and launching | An installed app is an `App` document whose bundle is a blob. `osctl app install DIR [--watch]` builds, installs and asks session to `launch` it; session runs `app-host --app ID` with an `app:ID` bus connection and restarts it if it crashes, but not when it quits (its last window closed: app-host exits cleanly) until it is launched again (`stop` and `apps` too; only trusted connections may call them). The image ships the apps under `/usr/share/moxon/apps`; `app-host --install` puts them in the database at boot and launches the autostart ones. |
| Tests | An end-to-end test runs a real broker, dbd, the compositor's bus bridge and an app in app-host, clicks the app's button through the compositor's input path and reads the result off the scene. Visual check: `compositor --screenshot out.png --serve-for N --click LABEL` serves app windows on the bus, presses buttons and renders. The QEMU smoke test checks that session runs both apps and that they opened their windows under their own app ids. |
| Not done | Memory per app process on the Pi (no Pi yet). App bundles aren't signed. |

### Widgets and window manager (M5)

| Item | State |
| --- | --- |
| Layout | **taffy** (flexbox and grid) lays out every container: `vstack`, `hstack`, `toolbar`, `grid` (`columns`), `split`, `scroll` and `dialog`, with `gap`, `padding`, `align`, fixed or percentage sizes, and `grow`. Text is measured with cosmic-text using the renderer's own metrics, so what's measured is what's drawn. Layout runs only when a commit changes something that affects it; colors, pressed states, carets and scroll offsets skip it. |
| Widgets | `label`, `button`, `checkbox`, `toggle`, `slider`, `select` (a menu of options that keeps a value), `menu` (a button that opens a menu of actions; for both, click to open and click an item, or press, drag to an item and let go, and the item under the pointer is highlighted), `text_field`, `text_area` (multiline, wrapping), `image` (a PNG or JPEG blob; a JPEG over 4096 px on a side is scaled down by a power of two while decoding, and a photo is turned upright as its EXIF orientation says), `scroll` (wheel, trackpad, and a draggable thumb that widens on hover; dragging the content itself, with kinetic coasting, is for touchscreens, which no backend reports yet), `vlist` (a virtual list: the app makes only the rows in view, told which by `range` events), `split` (a draggable divider, highlighted on hover with a resize cursor), `toolbar` and `dialog` (modal within its window; Escape cancels). The compositor draws and drives them all: typing, dragging a slider, scrolling and opening menus never wait on the app, which hears `click`, `change`, `submit`, `choose`, `range` and `cancel` events. Widget state the compositor owns (focus, caret, selection, scroll position) lives in `_`-prefixed props that apps can't set. |
| Focus and keyboard | Clicking focuses a widget; Tab and Shift+Tab move through a window's focusable widgets in order; focus is drawn as a ring. Space or Enter works buttons, checkboxes, toggles, selects and menus; arrows, Page Up/Down, Home and End move sliders and selects; text widgets have caret movement, selection (Shift+arrows, drag, Cmd/Super+A) and cut, copy and paste with Cmd/Super or Ctrl. They take the macOS and Emacs keys: Ctrl-A/E (line start and end), Ctrl-F/B/N/P (moving), Ctrl-D/H (delete forward and back), Ctrl-K (cut to the line's end) and Ctrl-Y (put it back), Ctrl-T (swap characters); Option or Ctrl with arrows and Backspace or Delete work by word; Cmd with Left/Right goes to the line's ends, with Up/Down to the text's (in text Cmd-Up doesn't maximize the window; Ctrl-Alt-Up does), and Cmd-Backspace deletes to the line's start; Option-Up/Down go by paragraph and Page Up/Down by a view; Home and End go to the line's ends. Cmd-Z and Cmd-Shift-Z undo and redo a bound field's edits (`texthistory.rs`): typing in a run undoes together, and each step undoes db change sets. Apps can hear and set the caret and selection, focus a field, and add their own change sets to its undo history. |
| Bound text | A `text_field` or `text_area` with `bind: {doc, path}` edits that document field directly: the compositor loads it from `dbd` and sends each edit as a `splice` (insert and delete at a character position), which dbd applies to the field as Loro collaborative text, with no round trip through the app. An end-to-end test types into a bound text area, restarts dbd, the compositor and the app, and finds the text again. The field follows its document with a live query (M9), so another window, a restore or `osctl` changes it too, with the caret kept on its character. |
| Long text | **Built** (M9): text is shaped and laid out a paragraph at a time (`crates/ui/src/paragraphs.rs`), keeping each paragraph's layout between frames. Typing reshapes only the paragraph typed in, and only the paragraphs on screen and above them are laid out: what's further down waits until it's scrolled to, and the scroll limit estimates its height until then. `make text-bench`, Apple M3, a 200 KB document (570 paragraphs): a keystroke 127 → 0.45 ms, caret down 199 → 0.4 ms, caret right 65 → 0.3 ms, opening 62 → 1.4 ms, the first scroll 66 → 2.2 ms (desktop plus drawing). Not yet measured on a Pi. |
| Clipboard | Owned by the compositor: text plus an optional document reference. Text widgets use it directly; apps read and write it with `get_clipboard` and `set_clipboard` (`clipboard()` and `setClipboard()` in the SDK). |
| Clipboard history | **Built**: each copy (text, styled text or a picture, by blob) is kept as a `Clip` document in db by the compositor, with the app it was copied in, so it outlasts a restart; the clipboard itself is still memory only. Secrets are never kept: whatever the Passwords app copies, and any item set with `sensitive: true`, is pasted as usual but not written down (a `secret` field's text never reaches the clipboard at all). The newest 200 are kept, text and HTML up to 128 KB each, and dbd erases deleted clips for good after a week, as it does mail. The **Clipboard** app (`apps/clipboard`) lists them newest first, the same thing copied twice once, with search, marks what's on the clipboard now, shows one in full, and copies it back (Enter or double click), deletes it, or clears all of history. Not yet: a setting to turn history off, or to leave out an app. |
| Window manager | Compositor-drawn title bars with close, maximize and minimize buttons at the left, an app menu (About, with the app's version, and the app's own items) at the right, and a height that follows the title's font size; the active window's title bar stands out, and title bars show hover and pressed states (all styled by `.titlebar` and `.window-title` in the system sheet). Drag the title bar to move, any edge or corner to resize (the pointer turns into a resize arrow there; the zone is mostly just outside the window, so a scrollbar at its edge still works; the app hears the new size once, as `resized`), and maximize with the button, Ctrl+Alt+Up or Logo+Up. Logo+Ctrl+Left and Right tile it to half the screen, and Logo+Ctrl+C centers it. Clicking raises and focuses a window. Four workspaces: Ctrl+Alt+Left/Right or Ctrl+Alt+1–4 switch, and adding Shift takes the top window along; new windows open on the current one. Alt+Tab (or Logo+Tab) raises the next window, and with Shift the previous one, and briefly shows a switcher listing them. Every one of these is a named action that the keymap binds: [docs/keymap.md](docs/keymap.md). |
| Shell | In the top bar: an Apps button whose menu lists the installed `App` documents and launches the one chosen (through session), one button per workspace with the current one highlighted, a media control while something is queued (see Music playback), and a clock in local time. |
| Styles and themes | **Built**: CSS-like style sheets for colours and fonts only (`crates/ui/src/style.rs`). A selector is a widget kind, a `.class` (from a node's `class` prop) or both, with at most one state (`:hover`, `:pressed`, `:focus`, `:disabled`, `:checked`); no combinators, so a rule never depends on where a node sits. Variables (`--accent`, `var(--accent)`, or `$accent` in a colour prop) hold colours; `color`, `accent-color` and fonts inherit down the tree. The system sheet (`system.css`) styles every widget and the compositor's own chrome, with a dark theme in `@dark`; an app can send its own sheet with `openWindow({ style })` (`import style from "./style.css"`), which applies only inside its windows and never to the frame or prompts. The more specific rule wins, then the app's, then the later one; a node's own colour props beat both. A mistake fails `openWindow` with its line and column. Settings > Display switches between light and dark: it writes the `appearance.theme` setting, which the compositor follows with a live query, so every window restyles at once (`compositor --theme dark` picks the starting theme). Hovering a button, select, menu, checkbox, toggle or slider shows its `:hover` colours, and in an open menu or select list the item under the pointer is highlighted. Spacing, sizes and radii stay in `theme.rs`. |
| Live style editing | **Built**: edits to a style sheet are a `StyleSheet` document (`target` is `system` or `app:<id>`) that the compositor follows with a live query, so each change restyles the screen as it's typed, with history and undo. Edits come after the built-in system sheet or the app's own, so they override them; an empty sheet puts things back. As in a browser, a mistake leaves out only what it's in (a declaration, or a rule with a bad selector), and the rest applies. The **Style Editor** app binds its text area straight to the document (which it then follows, so `osctl` and `style-watch` edits show in it) and shows whether the sheet has mistakes and where, beside a preview of the widgets. `osctl style get/set/check/reset` works on the device, and `make style-watch HOST=localhost:2222 FILE=my.css` sends a file from the Mac each time it's saved. The permission prompt always keeps the built-in look. |
| Transitions | **Built**, without window textures (`crates/ui/src/anim.rs`): the compositor moves positions and colours to where they're set instead of jumping, so motion never waits on an app. A node's `transition` prop names the props that move and for how long, `{x: 200, color: [150, "ease-in-out"]}` (`x`, `y`, `color`, `text_color`, `border_color`); the prop holds the end value and drawing shows where it is now. A widget's style colours fade when its state changes (hover, focus, and letting go of a press: 120 ms; a press itself shows at once) and when the theme switches (250 ms, the chrome included). The window manager slides windows in when switching workspaces, a new window rises into place, and menus, the window switcher and dialog backdrops fade in. Colours move in Oklab, so fades look even. A value retargeted mid-way starts from where it is, and region damage redraws only what moved. The KMS backend samples motion at the next vblank (from the page-flip timestamps), so it stays smooth when a frame starts late. Settings > Display has **Reduce motion** (`appearance.reduce_motion`), which makes every change instant. Not yet: size, scale, whole-window fades, open and close animations and blur, which need windows drawn as textures. |
| Buffered windows | **Built, off by default** (`crates/renderer/src/buffered.rs`): each layer of the draw list (a window, the top bar, a menu) is drawn into a texture of its own, kept from frame to frame in its own coordinates, and the screen is put together from them. A window that only moved is shown from its buffer without drawing anything again; a window that changed redraws only what changed in its buffer; and the screen is put together again only where region damage says. The desktop's background is still drawn straight onto the screen. The picture matches drawing straight, but for translucent layers (the top bar) and soft edges, up to two levels off (too little to see), since a buffer stores see-through pixels in 8 bits before they're blended. Buffers cost graphics memory, the size of what each layer covers rounded up to 128 px a side: 18 MB for 20 demo windows at 3440x1440. Turned on by `compositor --buffered on`, or Settings > Display > **Buffered windows** (`display.buffered_windows`), which wins once read and switches it live. Two choices to compare, off unless chosen (Settings > Display, `display.buffered_opaque` and `display.buffered_direct_resize`, or `--buffered-opaque on` and `--buffered-resize direct`): copying windows' opaque middles without blending, and drawing a window being resized straight onto the screen. `drag-bench --buffered [--opaque] [--direct-resize]` measures them, and `--desktop real` drags on a desktop like the Pi's (a style editor, a contact list and a settings page, large and barely overlapping) rather than a stack of demo windows. On a Pi 4 at 3440x1440, `--desktop real`: a move drag's frame is 18 ms buffered against 38 ms; a resize 53 ms either way (text reflow and redrawing the window, not buffering), its worst frame 110 ms buffered against 68 ms; opaque copies change nothing (the GPU blends in tile memory); drawing a resized window directly, measured again since (#189, `docs/pi4-gpu-measurements.md`), is about 3 ms faster than from its buffer with nothing behind the window and 2 ms slower with windows behind it, likely from the render pass that adds. Not yet: the effects buffers make possible (whole-window fades, open and close animations, blur, thumbnails). |
| Gallery app | `apps/gallery` shows every widget, with a text area bound to a "Gallery scratchpad" note. It's installed in the image but doesn't start on its own: launch it from the Apps menu. Visual check: `compositor --screenshot out.png --serve-for N` now also takes `--type TEXT`, `--key NAME` and `--scroll PX` steps beside `--click LABEL`. |
| Editor app | **Built** (M9): `apps/editor` writes `TextDocument`s, and opens them: its manifest lists the type in `opens`, so one opened from Files, search or `osctl app open` (a Markdown note from the demo library) is chosen in it. The title and body are bound to the document, so there's no Save: each keystroke is stored as collaborative text, with history. On the left, the documents, most recently changed first (`orderBy: [["$updated", "desc"]]`), a full-text search, and filters by format and tag; on the right, the one open. New documents are Markdown, unless the list is filtered to another format, and plain-text notes from before that were made Markdown once (`src/convert.ts`; imported files and files on a server keep their format). Tags save once typing them pauses, and show in the list; those changed on two synced devices are merged. Find and replace (match case, whole word; Replace all is one Cmd-Z). Word and character counts and the caret's line and column. A history panel: a timeline of every version, what each change did, restoring one (as splices, so it can be undone), and pinning versions by name. Markdown is styled as it's typed (headings bold and larger, emphasis, monospaced code, links, quotes, lists, fenced code highlighted in its language; the markup stays, muted), and code documents (Rust, JavaScript, TypeScript, Python, JSON, shell, CSS, C, Go) are highlighted: a text area's `syntax` prop, styled by the compositor a paragraph at a time (`crates/ui/src/syntax.rs`), so it keeps up with typing. For Markdown, also a preview beside the text (headings, lists, quotes, code, rules, images), links to other documents (`[text](doc:<id>)`, kept in a `links` field so backlinks show as "Linked from"), and images stored as blobs. Sans, serif and monospace modes, and a focus mode with only the page. Delete can be undone. |
| Notes app | **Built**: `apps/notes` shows the same notes as the Mac's Companion app, laid out as they are there: a list, most recently changed first, with a search and a filter by tag, and beside it the chosen note's title, format, tags and text. A Markdown note can be shown as it reads (the Editor's preview, in place of the text), the archive and the deleted notes have lists of their own, and the list can be hidden. A note is a `TextDocument` that isn't a file on a server, so the Editor opens the same ones, and vault sync takes them to the Mac. Titles and text are bound to the document, so there's no Save. What a note is, and how the list reads and is searched, is in `src/notes.ts`, which the Companion uses too. |
| Draw app | **Built**: `apps/draw`, for vector drawings and whiteboards. A list of drawings, a canvas with no edges, and tools for lines, arrows, boxes, ellipses, freehand, a pen for curves, text and sticky notes. The canvas's own editing does the selecting, scaling, turning, snapping and moving of points. A `Drawing` document holds its shapes by id, so edits on two devices merge shape by shape. Copying puts SVG on the clipboard, pasted SVG becomes shapes, and a drawing exports as a PDF that opens in Reader. It doesn't open or save `.svg` files yet. |
| Video Editor app | **Built**: `apps/video-editor`, for trimming screen recordings and cutting parts out of them. It shows the video over a timeline of its pieces; pieces are split, taken out and put back, with undo, and playing goes over what's out. Saving makes a new `Video` and leaves the original alone. videod's `cut` does it, copying the coded pictures and sound (`crates/mp4`), so nothing loses quality; cuts fall on keyframes, or on any frame where the machine can code video (the Pi), as the pictures up to the next keyframe are coded again. There an area of the picture can be hidden for a while too, filled in or blurred, and what was under it isn't in the new file, and captions can be put on it, and a slow part made up to 16 times faster. Only H.264 in MP4 files so far. |
| Writer app | **Built**: `apps/writer`, a word processor. Documents are laid out on real pages (US Letter, A4 and others, either way up, with margins and page numbers), with paragraph styles, fonts, sizes, colours, highlights, alignment, line spacing, nested bulleted and numbered lists, pictures and page breaks. It has find and replace, undo, zoom, and rich copy and paste. A document exports as a PDF that opens in Reader, and prints through the same PDF. A `Writing` document holds its paragraphs by id, so edits on two devices merge paragraph by paragraph. It has no tables, footnotes or links yet, and doesn't open or save Word files. |
| Sheets app | **Built**: `apps/sheets`, spreadsheets. A grid of 256 columns by 10,000 rows that holds numbers, text, dates, yes and no, and formulas written as Excel writes them, with about 90 functions, `$` references and Excel's errors. Cells are typed in where they are or in the bar above, and clicking others puts them in the formula. It selects, copies, cuts, pastes and fills with formulas moving along, puts in and takes out rows and columns, sizes columns by dragging, shows numbers as money, percentages and dates, and undoes. Blocks paste to and from other apps as tables. A `Spreadsheet` document holds each cell by its name, so edits on two devices merge cell by cell. It can have several sheets, with tabs along the bottom to add, rename, move and delete them, and formulas that use cells on the others (`=Costs!B4`) follow them. A table sorts by any of its columns, with its heading and totals left in place, and a filter shows only the rows that match. The first rows and columns can be frozen, to stay in view while the rest scrolls, and are in Excel files too. Excel files open with all their sheets, CSV files too, and either can be saved. It has no charts or printing yet. |
| Lolcat Maker app | **Built**: `apps/lolcat`, captions over pictures, after [meem makr](https://github.com/pixelandcircuit/lolcat-maker). It comes with twelve cats, and takes a picture from Photos or the clipboard. The picture is zoomed, dragged, scrolled or pinched to crop it, the captions' size and outline are sliders, and Lolify puts a caption into lolspeak. The finished picture is a canvas exported as a JPEG, up to 2048 pixels a side, saved as an `Image` document or put on the clipboard. The one being made is kept in a `Lolcat` document. It has no camera, since Moxon doesn't read one yet. |
| Markup app | **Built**: `apps/markup`, a simple editor for screenshots and other pictures. One is opened from Photos (its Edit button), picked in the app, or pasted. It's cropped, drawn on with a pencil, highlighter, lines, arrows, boxes, ellipses and words, and blurred where it's private, all of which can be moved or undone until it's saved. Saving makes a new PNG in Photos, a pixel to a pixel, with nothing left under a blur; Copy puts the same on the clipboard. Pictures can be saved up to 4096 pixels a side. |
| SDK | Builders for every widget above, `onChange`/`onSubmit`/`onChoose`/`onCancel`/`onRange` handlers, `virtualList({count, rowHeight, overscan}, render)`, and a window `size()` that follows resizes. |
| Not done | Only PNG and JPEG images (a PNG at most 4096 px on a side). The clipboard lives in memory; reading it takes the `clipboard` grant (M6). The KMS backend's new keyboard, wheel and wake handling is checked by clippy and the QEMU smoke test, not by hand on a Pi. |

Screenshots, rendered offscreen by `compositor --screenshot` while it served real
apps (busd, dbd and app-host running) and played clicks, typing and scrolling:

| | |
| --- | --- |
| ![Counter, Notes and the gallery on one workspace, with the Apps menu open](docs/screenshots/m5-desktop.png) | ![The widget gallery after some use](docs/screenshots/m5-gallery.png) |
| Three apps on one workspace; the Apps menu lists the installed `App` documents. | The gallery after clicks, a select, a menu action and typing. |
| ![Further down the gallery](docs/screenshots/m5-gallery-scrolled.png) | ![The gallery's dialog](docs/screenshots/m5-gallery-dialog.png) |
| Scrolled: the bound text area (typed into by the compositor), grid, split view and an image blob. | A dialog over its window. |

### Permissions and sandboxing (M6)

| Item | State |
| --- | --- |
| Grants | An app starts with nothing beyond the documents it creates and its own `App` document. A grant (`protocol::perm`) gives one app read, write or create access to documents of one type, optionally only those matching a filter in the query language, or a capability: `network`, `clipboard` (reading it), `permissions` (managing other apps' grants: Settings) or `service:NAME`. An app's `package.json` lists what it needs (`idealos.permissions`); installing it from the system image or with `osctl app install` grants that, in place of what tools granted it before (an earlier version's permissions, or `osctl perm grant`); what the user allowed stays. Notes asks to read and add notes; the gallery to add notes and read images. |
| `permd` | Keeps grants and an audit log (every grant, revocation and refused prompt) in its own SQLite file, outside the database, so apps can't reach it through `db`. Publishes the whole table on `perm.grants` when it starts and after every change, with a version that only grows. Managers (system services, tools, apps with `permissions`) list, grant and revoke (`osctl perm list / grant / revoke / audit`); an app sees only its own grants. |
| Enforcement | The broker, dbd, the compositor and session each follow the newest table they've seen, so nothing waits on permd per message; until a table arrives, apps have no grants. **busd** lets an app send requests only to `db`, `compositor`, `perm` and `secrets` (which check requests themselves) and to services it holds `service:NAME` for, and publish or subscribe only under `app.<its id>`. **dbd** ANDs the app's read filter (`{$or: [{$createdBy: app}, ...grant filters]}`) into every query, search and live query, refuses other reads, and checks writes before they apply and again inside their transaction, rolling back a write that would move a document out of the app's reach. When an app's grants change, its live queries re-run at once, so revoking takes effect immediately. `$createdBy` matches the creator dbd recorded (a new `creator` column, filled in for existing documents by migration 4). |
| The compositor acting for apps | It reads and writes bound text fields, and fetches images' blobs, *as the app* whose window they're in (`"as": "<app id>"`, which dbd accepts only from system services and records as the app), so a window can't reach documents its app can't. Decoded images are shared, but an app's image shows only once dbd let that app read its blob, and the cache keeps at most 128 MiB of images no window shows. |
| Prompts | `permissions.request(rules, reason)` in the SDK asks permd, which asks the compositor to `prompt` the user. The prompt is drawn over everything, the top bar included, which it dims, so no app window can cover or imitate it; it takes all input until answered. The app's name and reason appear as quotes beside its app id. "Don't allow" has the focus, so a stray Enter refuses; Escape refuses too. Apps can't ask for `permissions`, and have one prompt waiting at a time. |
| Sandboxes | session starts each app inside layers set up between fork and exec: a **network namespace** with only loopback unless the app holds `network` (read at start, so a new network grant takes effect when the app restarts); **a root of its own** (a mount namespace) holding only the system's program and library directories, read-only, and the app's runtime directory (`/run/moxon-apps/<id>`), so `/data`, `/proc` and the broker's socket aren't there at all; **its own Unix user** (worked out from its id, above 1,000,000,000) with **no capabilities**, so it isn't root and busd won't take it as a system connection; **Landlock**, allowing reads and execution only of those directories and writing only in the runtime directory, and no TCP without `network`; and **seccomp**, refusing new sockets (only IPv4 and IPv6 with `network`; never Unix sockets, which could reach the broker's socket), io_uring (which makes sockets seccomp can't see), and calls such as `ptrace`, `mount`, `unshare`, `bpf` and `keyctl`. Each layer stands alone. On a kernel without Landlock session doesn't start apps (`MOXON_NO_SANDBOX=1` runs them unsandboxed, for debugging). Tests in the Linux VM run a sandboxed process that can't read `/etc`, make sockets (directly or through io_uring), ptrace or make namespaces, but can write its own directory; as root, one sees only `lo`, isn't root, holds no capabilities and can't see files outside its root. The same code (the `sandbox` crate) holds importd's `import-reader` tighter: no directory it may write, its own Unix user, and limits on memory, open files and file size. |
| `secretsd` | Secrets (`put`, `get`, `delete`, `list`) belong to the service or app that stored them, by the identity the broker stamped. Each is sealed with XChaCha20-Poly1305 (the `chacha20poly1305` crate) under a device key, with the owner and name as associated data, in an SQLite file outside the database. |
| Not done | The key for secrets is a file on the device: with no login yet, there's no passphrase to derive it from. The QEMU smoke test checks permd, secretsd, notes' grant and the notes app's namespace and seccomp filter, but nothing has run on a Pi. A search from an app is filtered after it runs, so it may return fewer than `limit`. Filters can follow links (`$linksTo`, `$linkedFrom`), which can reveal that a document an app can't read links to one it can. Apps still run as the same Unix user as the services; the sandbox is what keeps them apart. |

### First apps (M7)

| Item | State |
| --- | --- |
| Terminal | `ptyd` runs shells on pseudo-terminals (as the user, outside any app sandbox, so apps reach it only with `service:pty`: "run commands with full access to this device"). It parses their output in Rust, with the `vte` crate's escape-sequence parser and its own grid (`crates/ptyd/src/term.rs`): cursor movement, erasing, inserting and deleting, scrolling regions, the alternate screen, the 16, 256 and 24-bit colors, bold, underline and inverse, application cursor keys, bracketed paste, titles and the cursor reports. The **terminal app** opens a session and shows a `terminal` node; the compositor attaches to the session *as the app*, draws the cell grid in the monospace family (the built-in Space Mono), sends what's typed as xterm sends it (Ctrl+letter, Alt as Escape, arrows, Tab and Escape included) and pastes with Ctrl+Shift+V or Command+V, copies the cells dragged over (a double click a word, a triple click a row) with Ctrl+Shift+C or Command+C, and tells ptyd the size that fits. ptyd streams the rows that changed, at most every 16 ms. So a terminal's output never passes through QuickJS. Only the session's owner may attach, type or resize. |
| `netd` | Wraps NetworkManager's D-Bus API (with `zbus`): the overall state, active connections and their addresses, the Wi-Fi switch, scanning, joining (a new network makes a profile, which is deleted again if joining fails), disconnecting and forgetting; `watch` streams the status as it changes. `--fake` serves a pretend network for development; with no NetworkManager it reports the network unavailable. The image now has NetworkManager, wpa_supplicant and D-Bus (and the Pi's Wi-Fi firmware), with saved networks on `/data`; NetworkManager runs DHCP in place of BusyBox's. |
| Settings | **Network** (status, the Wi-Fi switch, scanning, joining with a password in a `secret` text field, forgetting), **Permissions** (every app's grants by name, revoking, the recent audit log), **Display** (the screen and workspaces, from the compositor's new `screen` method), **Storage** (database size, documents, blobs, history, snapshots, and taking one now: dbd's new `stats`, for apps with the new `storage` capability) and **About** (version, kernel, uptime, services: session's new `info`). It holds `permissions`, `storage`, `service:net`, `service:session` and reads `App` documents. |
| PDF pages | **Started** (step 3 of the PDF plan): `pdfd` claims `pdf` and draws a `Document`'s pages into surfaces, one surface per page, so the compositor scrolls them like any list. `open` reads the document from dbd as the app that asked (so dbd decides whether it may) and hands its bytes to a `pdf-worker` of its own, sandboxed as import-reader is (its own user, no network, nowhere to write, 384 MB, 20 s a page): a page that crashes it or runs out of time fails alone, and the worker starts again. Pages are drawn to fit their surface, centred on white, newest wanted first, and the last 64 MB drawn are kept. `osctl pdf render DOC PAGE` draws one through the same path and times it: on a Pi 4 at 1920 pixels wide, text pages took 0.24–0.8 s and a heavy architectural plan 4.5–6 s, the worker (uid 61001) about 57 MB. Tested with golden images of the sample PDF's pages, and on Linux with a page that runs the worker out of memory. The **Reader** (`apps/reader`, step 3b) shows a document's pages in a virtual list of page surfaces that take no input, so the wheel and keys scroll the list (Page Up/Down, Space, Home, End, arrows); it zooms to fit the width, the whole page, or 25–400%, goes to a page typed in the toolbar, lists the table of contents in a sidebar, remembers each document's page and zoom (`reader.places`), and finds words in the document (Find, step 3c): it searches the `DocumentText`s import stored, so no re-import is needed, lists each match with its page and the words around it, and goes to the one chosen (or the next, with Return or Find Next) with it selected on the page. Documents reach it through session's new `open {doc}` (`osctl app open DOC` for now): session finds the app whose manifest `opens` the type, grants it read access to that one document (a `$id` rule), starts it if need be, and sends the document on the app's `opens` stream; an app may open only a document it can read. So the Reader holds no grant to read every PDF, only `service:pdf`, `service:session` and its own Setting. Not yet: opening PDFs from Files and Mail (step 4), ⌘+/− for zoom (Command shortcuts stay the system's), a password for locked PDFs, panning sideways over a page zoomed wider than the window (lists scroll only up and down, so its right side is cut off), parallel drawing, and a low-resolution page while a slow one draws; and at the very end the page number is the second-last page, whose foot is still at the top. |
| Printing | **Started** (#869): `printd` claims `print`: it lists the AirPrint printers on the network, prints a `Document` on one (read as the app that asked, drawn by a sandboxed `pdf-worker` and sent as PWG raster page by page), and keeps a queue for each printer, with progress, what's holding a job up, and cancelling. `osctl print` uses it. Apps ask with the system's print dialog: Reader and Photos print documents, and Mail and Editor hand over their HTML or text, which a sandboxed `page-worker` splits into pages of a PDF, its web and mail links working. The dialog can save that PDF among the user's documents instead of printing it, with no printer needed. |
| Database | The database browser (`apps/browser`, formerly Documents): a sidebar list of types with counts (dbd's new `types`, counting only what the caller may read), full-text search, a filter builder (field, operator, value, ANDed), results in a table (title, type, last changed), and an inspector with the document's fields in the SDK's tree table (Field, Value and Type columns; each field's own object or array open to begin with; links and blobs read as one value; a long array shows its first 200 items; right-click copies a value), links out and in (followable) and the version history (any version shown as it was). Picture fields (an Image's blob, a Contact's photo, an App's icon, a Track's artwork, a TextDocument's images) show their pictures, shrunk to fit with their shape kept (an `image` with `max_w` or `max_h` now does that), instead of a blob's hash; other blobs (audio, bundles, attachments) aren't fetched. It reads every type with the new `{"type": "*"}` grant, and changes nothing. |
| Tables | A spreadsheet over any type in the database (`apps/tables`): one row a document and one column a field, live, sorted by a click on a title and narrowed by filters. Return or a click on the selected cell edits it; the edit writes only that field, after asking once per type for permission to change it (types a service owns, such as Email, are read-only), and Command-Z undoes it unless the document has changed since. Computed columns take a small formula language (`Pages / 40`), and the whole arrangement saves as a smart list, shared with Database. |
| Widgets and SDK | `terminal` node; `text_field` with `secret` (bullets, kept off the clipboard); a dialog takes the keyboard focus when it opens; `w: "fill"` across a column (or `h` across a row) now stretches rather than grows. SDK: `terminal()`, `pty.open()`, request `timeoutMs`. |
| Boot | session starts busd, permd, dbd, secretsd, ptyd, netd and the compositor (and, since, backupd, importd, pdfd, audiod, maild and browser-host); the boot installer installs the bundled apps (Settings, Documents and Terminal start from the Apps menu). The clock: BusyBox `ntpd` (a session service) sets it from pool.ntp.org once the network is up, and the time is saved to `/data/clock` and restored early at boot (never earlier than when the image was built), since a Pi has no battery-backed clock and HTTPS needs the right time. On first boot `S05data` grows the data partition to fill the card and its ext4 file system with it (`grow-data`: sfdisk, partx, then resize2fs online). The QEMU smoke test checks ptyd and netd are up, netd reports NetworkManager's wired connection, a shell session opens, and the new apps are installed. |
| Not done | Joining Wi-Fi from Settings on a Pi (no Pi yet: QEMU has only a wired network, so Wi-Fi joining is tested only against the pretend network). The terminal has no scrollback, selection or copy yet, and draws wide characters in one cell. Display settings show the screen but can't change it. Settings' grant descriptions repeat permd's in TypeScript. |

| | |
| --- | --- |
| ![A shell in the terminal app](docs/screenshots/m7-terminal.png) | ![Settings joining a Wi-Fi network](docs/screenshots/m7-settings-network.png) |
| The terminal app: a shell from ptyd, drawn by the compositor. | Settings joining a secured network (the pretend one); the password shows as bullets. |
| ![Settings listing what each app may do](docs/screenshots/m7-settings-permissions.png) | ![The document browser](docs/screenshots/m7-documents.png) |
| Every installed app's grants, revocable, and the audit log. | Documents: Notes, with one opened. |

### System monitor

| Item | State |
| --- | --- |
| `sysmond` | **Built**: claims `sysmon` (apps need `service:sysmon`) and reads, only while asked, CPU per core (`/proc/stat`), memory (`/proc/meminfo`), space on `/` and `/data` (statvfs), throughput of whole disks (`/proc/diskstats`, partitions left out by `/sys/block`) and of each network interface (`/proc/net/dev`), and processes (`/proc/<pid>`: CPU in cores, resident memory, threads; an `app-host` named by its app id, and no command line ever sent on). `watch` streams a sample a second, shared by every watcher; with none, only the once-a-minute GPU memory line runs. The parsers are tested against files captured from the Pi 4; `--fake` serves a pretend Pi for the Mac. |
| GPU | On a Pi 4 the V3D driver (Linux 6.8 on) writes `gpu_stats` beside its device: each queue's total runtime, so sysmond reports how busy each engine was and the busiest as the GPU's load. QEMU's virtio-gpu and the Pi 3's vc4 keep no such counter, and the app says it can't be measured there. Per-process GPU time (in DRM fdinfo) isn't reported yet. |
| GPU memory | Along with the processes, sysmond reads the DRM `fdinfo` of the descriptors that are on `/dev/dri` (no others): each process's total, shared and resident GPU memory, each client once by `drm-client-id`. The kernel gives sizes and not which buffers they are, so the device's total is an estimate between two bounds (`at_least`, `at_most`; docs/api.md says how). CMA's total and free come from `/proc/meminfo`. Where the driver gives no sizes, nothing is reported, never 0. The compositor counts its own by kind (`gpu_memory`): window buffers, images, text, effects, surfaces and the display's buffers. |
| GPU memory over time | Once a minute sysmond writes one line to the session's log with both counts, CMA and the three processes with the most, so growth over hours shows afterwards: `grep 'gpu memory' /data/log/session.log`. On the Pi 4 at 3440x1440 the desktop alone holds 117 MB, nearly all of it the display's buffers, and a web page takes it to about 295 MB. sysmond's total matched V3D's own `bo_stats` to within 150 KiB; the compositor's own count is 5 to 26 MB lower than the kernel's figure for it. A sample with processes costs sysmond about 23.5 ms of CPU (18.5 before). It draws nothing and wakes no display. |
| Activity Monitor | `apps/monitor`: tiles for CPU (all cores, then each), memory, the GPU, the compositor's frames, disk (how busy, and reads and writes), the database (the same), network (in and out, on a shared scale) and storage, each with a minute of history; below, the 40 busiest processes, or the largest with the Memory or GPU memory heading (by keyboard too). The GPU's tile also charts the memory its buffers take, with how much that has changed since the window opened, and the memory tile says how much CMA is free (low is normal: the kernel lends it to the file cache). The graphs are a new `graph` node the compositor draws, one quad per value, so a second's update is one prop change per graph. |
| Checks | Rust tests for every parser, the rates between two readings and the service on a broker; the app's logic in `stats.ts`; the QEMU smoke test checks sysmond answers with four cores, the virtio disk, the compositor and apps among the processes, and virtio-gpu named but not measured. |

![Activity Monitor with a minute of history](docs/screenshots/activity-monitor.png)

Activity Monitor on a Pi 4, with GPU memory by process and in all. A web page was open for part of the minute.

### Tasks

| Item | State |
| --- | --- |
| Tasks app | **Built**: `apps/todo`, a to-do list kept as `Todo`, `Project` and `Area` documents (it holds read, write and create on those three types, and nothing else: no service, no network). The sidebar has the lists: Inbox (not yet sorted), Today (a start day of today or before, or a deadline that's here; late deadlines are counted in red), Upcoming (by day), Anytime, Someday and the Logbook (completed). Below them are the projects, each with its progress, under their areas. A to-do has a title and notes (both bound to the document, so typing is saved as you go), a checklist, a start day or Someday, a deadline, and tags. Days are typed as `fri`, `in 3 days`, `4 dec` or `2026-12-04`, or picked from a menu. The quick entry at the top of a list files a new to-do where it was typed (`#word` tags it). Checking a to-do completes it; it stays where it was until you leave the list, so a mistaken click can be undone there. To-dos drag to new places in a list and onto a list, project or area in the sidebar to move there, and projects drag between areas. Their menus do the same from the keyboard. Search covers titles, notes, checklists, tags and project names. Deleting can be undone. Project and area membership are database links (`{"$link": id}`). The logic is in `todo.ts`, with node:test tests. Not yet: repeating to-dos, headings inside a project, a start day or Someday for a whole project, reminders at a time, a This Evening part of Today, and a tag filter (a search for `#tag` does it). |
| Photos app | **Built**: `apps/photos`, the pictures importd brings in, from one live `Image` query (it holds read and write on `Image`, and nothing else). The library is a virtual grid of thumbnails, newest first, each month starting a row with its name beside it, as many columns as the window fits; only the rows near the window exist. Clicking one, or View, opens it full-window on black, fitted: a slider through the library comes first, so it has the keyboard and the arrow keys step through (Page Up and Down by ten), Escape goes back to the grid at that photo, and an info panel gives the date, camera, size (upright), position and file, with the caption edited in place (bound to the document). Favourite, and Delete with Undo for ten seconds. The SDK's `image` takes `onClick`. Tried on the Pi 4 with a Mac's wallpapers. Not yet: thumbnails reached by the keyboard (an image takes no focus; View and the viewer's slider are the keyboard's way in), HEIC, WebP and GIF on screen, albums, importing from a camera's card and turning a photo (all in the backlog). |

![Tasks showing Today, with a to-do open](docs/screenshots/apps/todo.png)

### Tables, selection and icons

| Piece | State |
| --- | --- |
| Icons | Lucide's icon font (1.84.0, ISC; 2,485 icons) is built into the compositor beside Inter, so an icon is a character of text: shaped, sized and coloured like one. `button`, `menu` and `select` take `icon` (a Lucide name), drawn before the label or alone as a square button; an `icon` node draws one by itself. The compositor's own glyphs are Lucide too: the checkbox tick, the arrow on selects and menus, a window's close and maximize buttons, and the top bar's music controls. A label can `truncate` (one line, ending in "…") and `align: "right"`. |
| Selection | A `vlist` with `selectable: "single" \| "multiple"` lets the user select rows: click, Shift-click for a range, Command-click to add or remove one, arrows, Page Up and Down, Home and End (Shift to extend), Command-A; double-click or Enter sends `activate`. The compositor draws and moves the selection and sends `selection` (rows as ranges, so selecting 10,000 songs is `[[0, 9999]]`); an app setting `selected` to what it was told is taken as an echo, as typed text is. A list that picks one thing reports every click, so a sidebar can go back to the page already chosen. Modifier keys reach the seat from both backends. |
| Tables | A `vlist` with `columns` is a table: the compositor draws a header (titles, dividers, an arrow on the `sort` column), stripes the rows, and lays each row's children out into the columns. Dragging a divider resizes a column (or, beside a column that grows, the next one), sending `columns` once at the end; clicking a sortable title sends `sort`, and the app sorts. Columns wider in all than the table scroll sideways, header and rows together: a trackpad, Shift and the wheel, Left and Right on a focused table, or the thumb along the bottom. Lists now draw a scrollbar. SDK: `table()`, `icon()`, `nextSort`. |
| Context menus and dragging out | Any node can take `context_menu` (SDK `contextMenu`, `onContextMenu`): a right-click, a two-finger click or Control-click on a Mac opens it at the pointer, and choosing sends `context`. On a selectable list the click selects the row first unless it's selected already. Its items are read at the click, before the app hears of that selection, so they don't depend on it. A list with `drag_out` (SDK `dragOut`) lets its selection be dragged onto a row of another list in the window that takes drops (`drop_rows`, SDK `onDrop`), which hears `drop` with the row and the dragged list's id; pressing inside a selection of several keeps it until the button comes up, so all of it drags. |
| Music | Songs, an album's tracks and playlists are tables: Title, Artist, Album, Rating and Time, sortable on Songs and smart playlists, with a playing indicator; a row's ⋯ menu acts on the whole selection when the row is in it, and a right-click's menu (Play, Play next, Add to Up Next, Add to a playlist, Remove from playlist) on the selection. Selected songs drag onto one of your playlists in the sidebar. The sidebar is two lists with icons, and the bar's controls are icon buttons (shuffle and repeat show the accent while on). Column widths and each view's sort (Songs, albums, each playlist) last between runs, in `Setting` documents `music.columns` and `music.sorts`. The bar with what's playing goes along the bottom, or the top if you move it there (its last button, or Player at Top in the window's menu), kept in `music.player`. Songs can have a column browser over them, as the old iTunes did (Browser, or Command-B; `music.browser`): genres, artists and albums, each narrowing the next and the songs. |
| Checks | Rust tests for selection, tables, icon buttons and truncated labels, and the desktop's clicks, keys, echoes, header sorting and column dragging; SDK tests for ranges and the table's events; Music's sorting and remembered settings; context menus and dragging out in the desktop and SDK. Checked on the Mac in screenshots (the gallery's and Music's context menus, dragging three songs onto a playlist, a sort kept across a restart), not yet on a Pi. Not yet: reordering columns, separators in context menus, and dragging between windows. |

![Music's songs as a table, three selected](docs/screenshots/music-songs-table.png)

Music on the Mac with pretend songs and no audio service (hence the red line), three rows selected with Shift and the arrow keys.

### Spikes

| Spike | State |
| --- | --- |
| C: Loro + SQLite + FTS5, 10,000 docs | Measured on the Mac: ~0.1 ms per write, copies never diverge; live queries need expression indexes. Pi run pending. |
| D: 8 QuickJS app processes | Measured on the Mac: ~7.5 MiB and ~10 ms per app; 790k signal updates/s. Pi run pending. |
| A: wgpu to KMS in QEMU | Done, in a stock Ubuntu VM and in the Moxon image: lavapipe + dumb-buffer copy + page flip, ~11 ms/frame at 1280x800 with three buffers. virgl isn't in Homebrew QEMU. |
| B: wgpu to KMS on the Pi | **Works on a Pi 4** (`kms-probe --direct`, run by `make pi-report`): V3DV renders into the display's dumb buffers through dma-bufs. At 3440x1440, 56.6 ms a frame (17.8 fps) against 125.3 ms copying, where the GPU's draw and copy-out took 59.8 ms, reading back 38.5 ms and copying in 19.5 ms; with the background as the clear colour, 33.7 ms (28 fps). Sweeping the window count (`--windows`): 7 ms of GPU work for an empty desktop, about 1 ms more per window. With region damage too (`--damage`), 20 windows draw in 20.2 ms of GPU time (35 fps), about 13 ms of it the fixed cost of loading and storing every tile; an empty desktop 12.9 ms. The compositor uses both by default. |
| E: Servo on aarch64 | **Done** in the build VM and the QEMU image (see docs/spikes.md); the dmabuf path and Pi numbers are left. |
| F: Gmail OAuth | Not started: needs a Google Cloud OAuth client. |

### Image build notes

- Every board builds with one shared cross-toolchain (GCC 15.3, glibc 2.44, Linux 6.12
  headers): `tools/build-toolchain` builds it once into `~/toolchains/moxon-aarch64`
  in the VM (399 MB), and `tools/build-image` runs it first if it's missing. Building
  GCC in each board's tree took 6.9 GB apiece. Changing the toolchain means rebuilding
  each board from scratch: `tools/build-image BOARD clean all`.
- Buildroot rejects paths containing spaces, so `tools/build-image` copies the repo into
  the VM and builds there.
- Buildroot silently drops a defconfig option whose dependencies aren't met. The first
  build lost glibc, Rust and the Moxon package this way, so run `make check-defconfigs`
  after editing a defconfig.
- `moxon-userspace` is a local package, so Buildroot doesn't vendor its crates;
  its `.mk` runs `cargo vendor` itself. `tools/build-image` cleans it on every build so
  the image always has the current code.
- Buildroot's `<pkg>-rebuild` copies a local package's source again but never deletes
  files, so a moved source file breaks the build. `tools/build-device-bins` mirrors
  the source with `rsync --delete` first, keeping cargo's `target` directory so the
  build stays incremental.
- Buildroot doesn't notice changes to `board/common/busybox.fragment`; rebuild BusyBox
  with `tools/build-image qemu busybox-dirclean all`.
- The root filesystem is read-only, so dropbear's host keys live on `/data`
  (`/etc/dropbear` is a link). They survive reboots but not a reflash.
- The workspace needs Rust 1.95 or newer (edition 2024; Wasmtime needs it). Buildroot 2026.08 ships 1.97; the 2026.02 LTS branch is stuck on
  1.88, so `tools/build-image` defaults to 2026.08.2.

## License

Copyright 2026 Josh Marinacci. Licensed under the [Apache License, Version 2.0](LICENSE).

Some files keep their own licenses: `crates/browser-host/src/gl.rs` is adapted from Servo
and stays under MPL-2.0, and the code in `third_party/` and the bundled fonts carry their
license files beside them. The globe background's maps (`apps/settings/assets/globe-*.jpg`)
are NASA Earth Observatory's, free to reuse with that credit.
