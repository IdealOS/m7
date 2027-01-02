# System map

Which crate owns what, and which may depend on which. This page is written by `node tools/system-map.ts --write` from each crate's `description` and from `tools/system-map.json`; CI fails if it is out of date or if a dependency breaks the rules below.

## The rules

- **Contract.** The messages every program speaks. Depends on no other crate here.
- **Libraries.** Code that programs link. A library depends on the contract and on other libraries only.
- **Programs.** What runs on the device: the services, the bus, the compositor, the session and the app host. A program depends on the contract and on libraries, never on another program's crate. Programs meet on the bus.
- **Tools.** Command-line tools, benchmarks and probes. They may depend on anything.
- **The document store.** Only `backupd`, `dbd`, `importd`, `permd` link `db`. Every other program reads and writes documents through the `db` service, where permissions are checked.

`crates/browser-host` (the web engine's host) builds on its own outside the workspace and isn't listed; it is a program.

A new crate needs a kind in `tools/system-map.json`. A dependency that breaks a rule needs a line under `exceptions` there and a reason in the pull request; the list is meant to shrink.

Exceptions today:

- `backupd -> passwordsd`
- `printd -> pdfd`

## Contract

| crate | owns | depends on |
|---|---|---|
| [`protocol`](https://github.com/moxonhq/moxon-os/tree/main/crates/protocol) | Wire types shared by every service and app: bus envelope, scene-graph ops. |  |

## Libraries

| crate | owns | depends on |
|---|---|---|
| [`avcodec`](https://github.com/moxonhq/moxon-os/tree/main/crates/avcodec) | Video decoded by the processor, through FFmpeg's libavcodec when the system has it: H.264 and H.265, for PCs whose graphics don't. | `va` |
| [`backup-crypto`](https://github.com/moxonhq/moxon-os/tree/main/crates/backup-crypto) | Encryption for offsite backups: the recovery code, the key hierarchy, and encrypted objects. |  |
| [`bus-client`](https://github.com/moxonhq/moxon-os/tree/main/crates/bus-client) | Async client for the message bus, used by every service, osctl and (later) the app host. | `protocol` |
| [`computer-link`](https://github.com/moxonhq/moxon-os/tree/main/crates/computer-link) | The encrypted connection between two of the user's computers, for sharing a mouse and keyboard. | `protocol` |
| [`db`](https://github.com/moxonhq/moxon-os/tree/main/crates/db) | The document store behind the db service: Loro documents, a SQLite JSON copy, queries and search. | `protocol` |
| [`desk`](https://github.com/moxonhq/moxon-os/tree/main/crates/desk) | The desktop: windows, the apps that own them, the shell and the bus's calls. No back end. | `bus-client`, `h264-encoder`, `mp4`, `osfonts`, `protocol`, `renderer`, `ui` |
| [`docx`](https://github.com/moxonhq/moxon-os/tree/main/crates/docx) | Word files as Writer's documents: reads a .docx, and says what it left out. | `ooxml` |
| [`drawing`](https://github.com/moxonhq/moxon-os/tree/main/crates/drawing) | Vector pages, written as SVG, PDF, JPEG and PNG: what a canvas is exported as. |  |
| [`drive-guard`](https://github.com/moxonhq/moxon-os/tree/main/crates/drive-guard) | After a computer wakes, checks that the drive it runs from is still there, and says so if not. | `efi` |
| [`drives`](https://github.com/moxonhq/moxon-os/tree/main/crates/drives) | USB drives: finding FAT and exFAT volumes and mounting them, for backupd and importd. |  |
| [`efi`](https://github.com/moxonhq/moxon-os/tree/main/crates/efi) | Having a PC's firmware start Moxon again next time, for osctl and drive-guard. |  |
| [`fetch`](https://github.com/moxonhq/moxon-os/tree/main/crates/fetch) | Fetching one web page safely for a service (feeds): HTTPS only, public addresses only, every redirect checked, time and size capped. Its net-fetch helper runs it sandboxed. | `protocol`, `sandbox` |
| [`h264`](https://github.com/moxonhq/moxon-os/tree/main/crates/h264) | H.264 headers: parameter sets, slice headers, and which pictures each one refers to and when each is shown. What a decoder that only does the pixels, as Intel's graphics have, needs told about every frame. | `hevc` |
| [`h264-encoder`](https://github.com/moxonhq/moxon-os/tree/main/crates/h264-encoder) | Frames to H.264 with whatever encoder the machine has: the video hardware of the Pi 4, of a Mac, or of a PC with Intel graphics. | `v4l2`, `va` |
| [`hevc`](https://github.com/moxonhq/moxon-os/tree/main/crates/hevc) | H.265 headers: parameter sets, slice headers, and which pictures each one refers to and when each is shown. What the Pi 4's stateless HEVC decoder needs told about every frame. |  |
| [`httpfile`](https://github.com/moxonhq/moxon-os/tree/main/crates/httpfile) | A file on a web server read as a local one: Read and Seek over HTTP Range requests, read ahead on a thread of its own. | `mdns` |
| [`keyframes`](https://github.com/moxonhq/moxon-os/tree/main/crates/keyframes) | Where a video file's keyframes are, from its index (Matroska Cues, MP4 sample tables), and a Matroska file read so that symphonia seeks in it rightly. |  |
| [`mdns`](https://github.com/moxonhq/moxon-os/tree/main/crates/mdns) | Looks up .local names (Bonjour / multicast DNS) for the services that reach servers on the home network, since the device's own resolver doesn't, and finds what's offered there. |  |
| [`mp4`](https://github.com/moxonhq/moxon-os/tree/main/crates/mp4) | MP4 files: written a sample at a time, their sample tables read, and cut at keyframes without decoding anything. |  |
| [`ooxml`](https://github.com/moxonhq/moxon-os/tree/main/crates/ooxml) | What Word and Excel files have in common: a zip of XML parts, and the relationships between them. |  |
| [`osfonts`](https://github.com/moxonhq/moxon-os/tree/main/crates/osfonts) | The system's built-in fonts, and which of them each CSS family means. |  |
| [`pages`](https://github.com/moxonhq/moxon-os/tree/main/crates/pages) | An HTML page or plain text as a PDF: laid out as on screen, split into pages of paper, its text real text. | `osfonts`, `pdf`, `protocol` |
| [`pdf`](https://github.com/moxonhq/moxon-os/tree/main/crates/pdf) | Reading PDFs with hayro: what a PDF says about itself, its outline, each page's text, and a page as pixels. |  |
| [`print`](https://github.com/moxonhq/moxon-os/tree/main/crates/print) | Printing to AirPrint and IPP Everywhere printers: what a printer takes (IPP), how pages go on its paper, and PWG raster. | `mdns`, `pdf` |
| [`renderer`](https://github.com/moxonhq/moxon-os/tree/main/crates/renderer) | The renderer: draws the toolkit's draw list with the GPU, to a window, a display or a picture in memory. | `protocol`, `ui` |
| [`sandbox`](https://github.com/moxonhq/moxon-os/tree/main/crates/sandbox) | Sandboxes set up between fork and exec: a network namespace, Landlock, seccomp, another user and resource limits. |  |
| [`ui`](https://github.com/moxonhq/moxon-os/tree/main/crates/ui) | The UI toolkit: the scene apps send, its styles, layout and text, and the draw list it becomes. | `drawing`, `osfonts`, `protocol` |
| [`v4l2`](https://github.com/moxonhq/moxon-os/tree/main/crates/v4l2) | Just enough of V4L2 for the Pi 4's codecs: the device wrapper the compositor's screen sharing and videod share, the H.264 and HEVC decoders, and Annex B splitting. | `hevc` |
| [`va`](https://github.com/moxonhq/moxon-os/tree/main/crates/va) | Video decoded by a PC's graphics, through libva when the system has it: H.264 and H.265, frames as dma-bufs in the graphics' own tiles. And pictures coded as H.264. | `h264`, `hevc`, `v4l2` |
| [`webfilter`](https://github.com/moxonhq/moxon-os/tree/main/crates/webfilter) | Which requests of a web page are for adverts or trackers: for Web and Web Lite, which don't make them. |  |
| [`webimage`](https://github.com/moxonhq/moxon-os/tree/main/crates/webimage) | Pictures from the web for the html node (Feeds' articles, Mail's remote pictures): found in a simple HTML tree, fetched through the sandboxed net-fetch, and checked before they're kept. | `fetch` |
| [`xlsx`](https://github.com/moxonhq/moxon-os/tree/main/crates/xlsx) | Excel files as Sheets' spreadsheets: reads what's in an .xlsx, says what it left out, and makes one. | `ooxml` |

## Programs

| crate | owns | depends on |
|---|---|---|
| [`app-host`](https://github.com/moxonhq/moxon-os/tree/main/crates/app-host) | Runs one app: its TypeScript sources (or a JavaScript bundle) in QuickJS, with the bus. | `bus-client`, `protocol` |
| [`audiod`](https://github.com/moxonhq/moxon-os/tree/main/crates/audiod) | The audio service: plays Track documents from the database, and owns the queue. | `bus-client`, `httpfile`, `keyframes`, `protocol` |
| [`backup-server`](https://github.com/moxonhq/moxon-os/tree/main/crates/backup-server) | The offsite backup server: encrypted objects and snapshot manifests from enrolled devices, append-only for them. | `backup-crypto`, `protocol` |
| [`backupd`](https://github.com/moxonhq/moxon-os/tree/main/crates/backupd) | The backup service: the database and its blobs, to and from a USB drive, and offsite to a backup server. | `backup-crypto`, `bus-client`, `db`, `drives`, `passwordsd`, `protocol` |
| [`btd`](https://github.com/moxonhq/moxon-os/tree/main/crates/btd) | The bluetooth service: pairing and connecting devices, over BlueZ. | `bus-client`, `protocol` |
| [`busd`](https://github.com/moxonhq/moxon-os/tree/main/crates/busd) | Message bus broker: request routing, pub/sub, peer identity and the permission hook. | `bus-client`, `protocol` |
| [`chatd-dummy`](https://github.com/moxonhq/moxon-os/tree/main/crates/chatd-dummy) | A pretend chat service: made-up friends who answer, for the Chat app and its tests. | `bus-client`, `protocol` |
| [`chatd-imessage`](https://github.com/moxonhq/moxon-os/tree/main/crates/chatd-imessage) | The chat service that shows a Mac's messages, which the Companion app passes on. For reading only. | `bus-client`, `computer-link`, `protocol` |
| [`chatd-matrix`](https://github.com/moxonhq/moxon-os/tree/main/crates/chatd-matrix) | The Matrix chat service: an account's rooms and messages as documents, through matrix-rust-sdk. | `bus-client`, `protocol`, `sandbox` |
| [`compositor`](https://github.com/moxonhq/moxon-os/tree/main/crates/compositor) | Scene-graph compositor: wgpu renderer, hosted (winit) and KMS backends. | `bus-client`, `desk`, `h264-encoder`, `mp4`, `osfonts`, `protocol`, `renderer`, `ui`, `v4l2` |
| [`computersd`](https://github.com/moxonhq/moxon-os/tree/main/crates/computersd) | Lets the user's other computers control this one with their mouse and keyboard, over the home network. | `bus-client`, `computer-link`, `mdns`, `protocol` |
| [`dbd`](https://github.com/moxonhq/moxon-os/tree/main/crates/dbd) | The db service: the document store on the bus. | `bus-client`, `db`, `protocol` |
| [`devd`](https://github.com/moxonhq/moxon-os/tree/main/crates/devd) | The dev service: saves the Inspector's edits to an app's source, on the Mac that develops it. | `bus-client`, `protocol` |
| [`feedd`](https://github.com/moxonhq/moxon-os/tree/main/crates/feedd) | Feeds: parses RSS, Atom and JSON Feed in a sandboxed worker into Feed and FeedItem documents. | `bus-client`, `fetch`, `protocol`, `sandbox`, `webimage` |
| [`importd`](https://github.com/moxonhq/moxon-os/tree/main/crates/importd) | The import service: files from a share or a folder, into the database as typed documents. | `bus-client`, `db`, `docx`, `drives`, `mdns`, `pdf`, `protocol`, `sandbox`, `xlsx` |
| [`jellyfind`](https://github.com/moxonhq/moxon-os/tree/main/crates/jellyfind) | Jellyfin: signs in to a Jellyfin server and keeps its video library as documents. | `bus-client`, `mdns`, `protocol` |
| [`maild`](https://github.com/moxonhq/moxon-os/tree/main/crates/maild) | The mail service: keeps a Gmail account in sync as documents. | `bus-client`, `fetch`, `protocol`, `sandbox`, `webimage` |
| [`modeld`](https://github.com/moxonhq/moxon-os/tree/main/crates/modeld) | The model service: runs on-device models over documents in the background, one at a time; first, OCR for PDFs that have no text of their own. | `bus-client`, `pdf`, `protocol`, `sandbox` |
| [`netd`](https://github.com/moxonhq/moxon-os/tree/main/crates/netd) | The net service: Wi-Fi and connection status, over NetworkManager. | `bus-client`, `protocol` |
| [`passwordsd`](https://github.com/moxonhq/moxon-os/tree/main/crates/passwordsd) | The passwords service: a vault of website logins, locked by the person's passphrase. | `backup-crypto`, `bus-client`, `protocol` |
| [`pdfd`](https://github.com/moxonhq/moxon-os/tree/main/crates/pdfd) | The pdf service: draws a Document's pages into surfaces the compositor shows, each document read by a sandboxed worker. | `bus-client`, `pdf`, `protocol`, `sandbox` |
| [`permd`](https://github.com/moxonhq/moxon-os/tree/main/crates/permd) | The perm service: app grants, the audit log, and permission prompts. | `bus-client`, `db`, `protocol` |
| [`printd`](https://github.com/moxonhq/moxon-os/tree/main/crates/printd) | The print service: finds printers on the network, and draws and sends documents to them, a queue for each. | `bus-client`, `pages`, `pdfd`, `print`, `protocol` |
| [`ptyd`](https://github.com/moxonhq/moxon-os/tree/main/crates/ptyd) | The pty service: shells on pseudo-terminals, and their screens. | `bus-client`, `protocol` |
| [`remoted`](https://github.com/moxonhq/moxon-os/tree/main/crates/remoted) | Remote files: reads files on other machines over SSH into TextDocuments and writes edits back. | `bus-client`, `protocol`, `sandbox` |
| [`schedd`](https://github.com/moxonhq/moxon-os/tree/main/crates/schedd) | Wakeups: apps ask to be woken at a time, and schedd tells them then, launching them through session if they aren't running. | `bus-client`, `protocol` |
| [`secretsd`](https://github.com/moxonhq/moxon-os/tree/main/crates/secretsd) | The secrets service: an encrypted store, keyed by the service or app that owns each secret. | `bus-client`, `protocol` |
| [`session`](https://github.com/moxonhq/moxon-os/tree/main/crates/session) | First userspace process after init: starts and supervises system services. | `drive-guard`, `protocol`, `sandbox` |
| [`sociald`](https://github.com/moxonhq/moxon-os/tree/main/crates/sociald) | Social accounts: posts to Bluesky for the user, with sign-ins kept in secretsd. | `bus-client`, `fetch`, `protocol`, `webimage` |
| [`speechd`](https://github.com/moxonhq/moxon-os/tree/main/crates/speechd) | Text to speech and speech to text: runs a built-in voice, or the sherpa-onnx runtime on a voice's or recognizer's model, sandboxed, and has audiod play the speech. | `bus-client`, `protocol`, `sandbox` |
| [`spelld`](https://github.com/moxonhq/moxon-os/tree/main/crates/spelld) | Spelling: checks text against a language's dictionary and the person's own words, and suggests corrections. | `bus-client`, `protocol` |
| [`synthd`](https://github.com/moxonhq/moxon-os/tree/main/crates/synthd) | Synthesized sound: builds Web Audio–style graphs (oscillator, filters, envelopes) with web-audio-api-rs and streams what they play to audiod. | `bus-client`, `protocol` |
| [`sysmond`](https://github.com/moxonhq/moxon-os/tree/main/crates/sysmond) | The sysmon service: CPU, memory, GPU, disk, network and processes, from /proc and /sys. | `bus-client`, `protocol` |
| [`videod`](https://github.com/moxonhq/moxon-os/tree/main/crates/videod) | The video service: plays a Video's H.264 or H.265 stream into a surface, decoded by the Pi 4's hardware or a PC's graphics or processor, frames shown in place as NV12 dma-bufs. | `avcodec`, `bus-client`, `h264`, `h264-encoder`, `hevc`, `httpfile`, `keyframes`, `mp4`, `protocol`, `v4l2`, `va` |
| [`weatherd`](https://github.com/moxonhq/moxon-os/tree/main/crates/weatherd) | The weather: finds places by name and says what the weather is like there, from Open-Meteo, fetched through net-fetch. | `bus-client`, `fetch`, `protocol` |
| [`weblited`](https://github.com/moxonhq/moxon-os/tree/main/crates/weblited) | Simple web pages for the Web Lite app: fetches a page, its style sheets and its pictures through the sandboxed net-fetch, and gives the page as a simple HTML tree, made by a sandboxed weblite-worker. | `bus-client`, `fetch`, `protocol`, `sandbox`, `webfilter`, `webimage` |
| [`zimd`](https://github.com/moxonhq/moxon-os/tree/main/crates/zimd) | Offline wikis: reads ZIM archives (Kiwix's Wikipedia and others) from a folder, finds articles by title and gives each as a simple HTML tree, made by a sandboxed zim-worker. | `bus-client`, `protocol`, `sandbox` |

## Tools

| crate | owns | depends on |
|---|---|---|
| [`db-bench`](https://github.com/moxonhq/moxon-os/tree/main/spikes/db-bench) | Spike C: Loro documents with a SQLite JSON copy and FTS5 index |  |
| [`decode-probe`](https://github.com/moxonhq/moxon-os/tree/main/spikes/decode-probe) | Spike for #221: H.264 decoded by the Pi 4's hardware (V4L2 bcm2835-codec) onto a KMS overlay plane | `compositor`, `hevc`, `protocol`, `v4l2` |
| [`demo-content`](https://github.com/moxonhq/moxon-os/tree/main/crates/demo-content) | Writes the demo library (music, photos, PDFs and Markdown documents), every file made by this program, for starting the system with something in it. |  |
| [`intl-bench`](https://github.com/moxonhq/moxon-os/tree/main/spikes/intl-bench) | Intl spike: app-host startup, first-Intl-touch and memory, before and after |  |
| [`js-bench`](https://github.com/moxonhq/moxon-os/tree/main/spikes/js-bench) | Spike D: memory and startup time of QuickJS app processes |  |
| [`kms-probe`](https://github.com/moxonhq/moxon-os/tree/main/spikes/kms-probe) | Spike A/B: render the compositor demo with wgpu and scan it out through DRM/KMS | `compositor`, `protocol` |
| [`loro-interop`](https://github.com/moxonhq/moxon-os/tree/main/spikes/loro-interop) | Rust half of the Loro and XChaCha20-Poly1305 interop check with loro-crdt (#155) |  |
| [`osctl`](https://github.com/moxonhq/moxon-os/tree/main/crates/osctl) | Command-line tool for the running system: bus tracing, calls and benchmarks (and later db and apps). | `app-host`, `bus-client`, `efi`, `pdfd`, `print`, `printd`, `protocol` |
| [`pdf-bench`](https://github.com/moxonhq/moxon-os/tree/main/spikes/pdf-bench) | Spike H: rendering PDFs with hayro, and reading their text |  |
| [`photo-bench`](https://github.com/moxonhq/moxon-os/tree/main/spikes/photo-bench) | Spike J: photo thumbnails, HEIC and EXIF, and a grid of thumbnails in the compositor | `compositor`, `protocol` |
| [`protocol-schema`](https://github.com/moxonhq/moxon-os/tree/main/crates/protocol-schema) | Exports the protocol crate's wire types as JSON Schema, for the TypeScript SDK. | `protocol` |
| [`share-probe`](https://github.com/moxonhq/moxon-os/tree/main/spikes/share-probe) | Spike I: screen sharing through the Pi 4's hardware ISP and H.264 encoder (V4L2 bcm2835-codec) | `compositor`, `protocol` |
