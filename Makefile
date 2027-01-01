# Day-to-day entry points. Device builds run in the idealos-build Lima VM.
.PHONY: smoke-kms web browser-test hosted mac demo demo-content mac-default-bus bench text-bench html-bench html-replay html-compare bench-html slug-bench scroll-bench drag-bench bus bus-bench db audio load-bench mail-bench db-bench spike-db spike-js spike-kms spike-pdf pdf-bench screenshot gallery-shot app-shots desktop-shots demo-videos test lint lint-device fmt vm check-defconfigs image-qemu image-rpi3 image-rpi4 image-rpi4-demo image-x86_64 smoke-x86_64 smoke-x86_64-wake qemu smoke-qemu smoke-deploy smoke-report device-bins deploy deploy-one pi-state pi-shot pi-report sdk sdk-pack widget-docs apps apps-check app-host protocol tools-check lint-sh style-watch style-export arch-diagrams css-conformance

hosted:            ## Compositor demo in a window on this Mac
	cargo run -p compositor -- --windows 20

mac:               ## The desktop with apps (APPS="music gallery") in a window on this Mac, at its scale (2x on Retina), on a private bus; the apps relaunch as their sources change (WATCH=no: they don't); builds Servo for the Web app (WEB=no: it doesn't)
	tools/run-hosted $(if $(filter no,$(WATCH)),--no-watch) $(if $(filter no,$(WEB)),--no-web) $(APPS)

demo:              ## The desktop on this Mac with the demo library: generated music, photos, PDFs and Markdown, and a pretend mailbox, imported on first start (APPS="photos reader"; start over: rm -rf target/hosted-demo)
	tools/run-hosted --demo $(if $(filter no,$(WATCH)),--no-watch) $(if $(filter no,$(WEB)),--no-web) $(APPS)

demo-content:      ## Write the demo library (all generated, CC0) to target/demo-content, or OUT=dir
	cargo run -q -p demo-content -- $(or $(OUT),target/demo-content)

mac-default-bus:   ## The same on the default bus (make bus and make db running): your own library plays
	tools/run-hosted --default-bus $(APPS)

bench:             ## Redraw every frame and log frame times
	cargo run --release -p compositor -- --continuous --windows 20

bus:               ## Run the message bus broker here (osctl and services find it with no setup)
	cargo run --release -p busd

db:                ## Run the database service here, on a running `make bus` (data in ~/.local/share/moxon)
	cargo run --release -p dbd

audio:             ## Run the audio service here, on a running `make bus` and `make db`, playing through this Mac's speakers
	cargo run --release -p audiod

bus-bench:         ## Round trip and throughput through a running `make bus`
	cargo run --release -p osctl -- bus bench

text-bench:        ## A long document in a text area: time per keystroke, caret move and scroll, at 2 KB to 200 KB (SYNTAX=markdown styles it; PAGES=1: a document on pages, with things its text goes round)
	cargo run --release -p compositor --bin text-bench -- $(if $(SYNTAX),--syntax $(SYNTAX)) $(if $(PAGES),--pages)

html-bench:        ## HTML email and help pages: ms to normalize, keep, parse, lay out and draw each corpus page and perf email (ARGS="--runs 9 --email digest --dir DIR")
	cargo run --release -p compositor --bin html-bench -- $(ARGS)
html-replay:       ## Real mail through the HTML renderer: every .eml and .html under DIR, listing panics, fuel, depth and steps over 200 ms (ARGS="DIR")
	cargo run --release -p compositor --bin html-replay -- $(ARGS)
html-compare:      ## A page (target/html-compare/index.html) of each HTML corpus case in Chrome beside the compositor's drawing, most different first (ARGS="--only PREFIX --width 600 DIR")
	cargo run --release -p compositor --bin html-compare -- $(ARGS)
bench-html:        ## Instruction counts (Valgrind) of the compositor scrolling HTML pages, compared with the last run; Linux only, needs valgrind and gungraun-runner 0.20.1 (ARGS='"*::perf_stories_400" --save-baseline=main'). simplehtml's own counts: make bench in moxonhq/simplehtml
	cd crates/compositor/bench && cargo bench -- $(ARGS)

slug-bench:        ## Large text drawn from its curves against glyphon's atlas: ms per frame, still and zooming (ARGS="--size 1920x1080 --frames 60")
	cargo run --release -p compositor --bin slug-bench -- $(ARGS)
scroll-bench:      ## Scrolling a full window, drawn whole against on a display plane: ms per wheel notch (ARGS="--size 1920x1080 --frames 60")
	cargo run --release -p compositor --bin scroll-bench -- $(ARGS)

drag-bench:        ## Moving and resizing a window full of text (or --animate: window animations): ms per frame, damage share (ARGS="--size 3440x1440 --windows 20")
	cargo run --release -p compositor --bin drag-bench -- $(ARGS)

load-bench:        ## Apps loading from their sources and from an esbuild bundle: ms, QuickJS heap and peak memory, each way (APPS="music mail" RUNS=5)
	node tools/load-bench.ts --runs $(or $(RUNS),5) $(APPS)

mail-bench:        ## Mail with 10,000 threads: ms until a deleted or archived one leaves the list, and until one clicked shows its HTML (ARGS="--threads 2000 --rounds 4")
	node tools/build-app.ts apps/mail
	cargo run --release -p app-host --example mail-bench -- $(ARGS)

db-bench:          ## The document store at 10,000 emails: writes, queries, live queries, snapshots, blobs
	cargo run --release -p db --bin store-bench

spike-db:          ## Spike C: Loro + SQLite + FTS5 at 10,000 docs
	cargo run --release -p db-bench

spike-js:          ## Spike D: memory and startup of 8 QuickJS app processes
	cargo run --release -p js-bench

spike-pdf:         ## Spike H: hayro renders and reads PDFs (fetches pdf.js's test PDFs once)
	tools/spike-pdf-corpus
	cargo build --release -p pdf-bench
	target/release/pdf-bench bench target/pdf-corpus/picks/*.pdf
	target/release/pdf-bench sweep 10 target/pdf-corpus/pdfjs/test/pdfs/*.pdf

pdf-bench:         ## PDFs read through pdf::Document, each in its own process: outcome, open, page render at 1x/2x, text, peak memory (DIR="~/Documents/Papers" times your own folder instead of the checked-in corpus; ARGS="--json base.json", then ARGS="--compare base.json")
	cargo run --release -q -p pdf --bin pdf-perf -- $(if $(DIR),--dir "$(DIR)") $(ARGS)

spike-kms:         ## Spike A: wgpu -> KMS inside a QEMU VM (needs: brew install lima qemu)
	tools/spike-kms

screenshot:        ## Render the demo offscreen to docs/screenshots/phase0.png
	cargo run -p compositor -- --screenshot docs/screenshots/phase0.png --windows 20 --size 1440x900 --scale 1

gallery-shot:      ## The widget gallery's whole window to docs/screenshots/gallery.png, no desktop (THEME=dark, SCALE=1, OUT=file)
	node tools/build-app.ts apps/gallery/
	cargo run -q -p app-host --example app-shot -- apps/gallery/dist/sources.json $(or $(OUT),docs/screenshots/gallery$(if $(filter dark,$(THEME)),-dark).png) --scale $(or $(SCALE),2) --theme $(or $(THEME),light)

web:               ## Apps in a web browser with stand-in services and test data: http://localhost:8710/?app=clock (PORT=8710)
	node tools/web-host/serve.ts --port $(or $(PORT),8710)

browser-test:      ## One app in the web browser with your test data: make browser-test app=clock data=testdata.json (a setup file, as screenshot.json)
	@test -n "$(app)" || { echo "make browser-test app=NAME [data=FILE]"; exit 2; }
	node tools/web-host/serve.ts --port $(or $(PORT),8710) --app $(app) $(if $(data),--data "$(data)") --open

app-shots:         ## Every app but the web browser, each window alone, to target/app-shots/ (THEME=dark, SCALE=1, APPS="music editor", OUT_DIR=dir)
	node tools/app-shots.ts --theme $(or $(THEME),light) --scale $(or $(SCALE),2) --out $(or $(OUT_DIR),target/app-shots$(if $(filter dark,$(THEME)),/dark)) $(APPS)

desktop-shots:     ## Whole desktops, the scenes in tools/desktop-shots/, to target/desktop-shots/: pictures, and videos the scenes ask for (needs ffmpeg) (SCALE=1, SCENES="candy-cane-snow", OUT_DIR=dir, VIDEO_DIR=dir or none)
	node tools/desktop-shots.ts --scale $(or $(SCALE),2) --out $(or $(OUT_DIR),target/desktop-shots) $(if $(VIDEO_DIR),--videos $(VIDEO_DIR)) $(SCENES)

demo-videos:       ## Demo videos of the apps, the scenes in tools/demos/, filmed to target/demos/ (needs ffmpeg) (SCENES="mail cards", OUT_DIR=dir)
	node tools/demo-videos.ts --out $(or $(OUT_DIR),target/demos) $(SCENES)

test:
	cargo test --workspace

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo check -p compositor --no-default-features --features kms

lint-device:       ## Clippy on the Linux-only KMS code, in the build VM
	tools/lint-device

fmt:
	cargo fmt --all

protocol:          ## Regenerate crates/protocol/schema.json and sdk/src/protocol.ts from the Rust types
	cargo run -q -p protocol-schema > crates/protocol/schema.json
	node tools/gen-protocol.ts

sdk:               ## Type-check the TypeScript SDK and its tests, and run them
	sdk/check

sdk-pack:          ## Pack the app SDK for developers to download: target/sdk/moxonkit-VERSION.tar.gz (docs/sdk/)
	node tools/pack-sdk.ts

widget-docs:       ## The SDK's widget reference, docs/sdk/widgets.md, with a picture of each example in sdk/widget-examples/ (NAMES="button slider": just those pictures)
	node tools/widget-docs.ts $(NAMES)

apps:              ## Gather every app in apps/ and the test apps in fixtures/apps/ to install (dist/sources.json and dist/manifest.json)
	node tools/build-app.ts apps/*/ fixtures/apps/*/

apps-check:        ## Type-check and unit-test the apps that have tests (apps/*/check)
	for c in apps/*/check; do $$c || exit 1; done

app-host:          ## Build app-host, which session (or osctl app install) runs each app in
	cargo build -p app-host

tools-check:       ## Type-check and unit-test the TypeScript tools in tools/
	tools/check-tools

lint-sh:           ## Lint the shell scripts with shellcheck (needs: brew install shellcheck)
	tools/check-shell

vm:                ## Create the aarch64 build VM (needs: brew install lima)
	tools/setup-build-vm

check-defconfigs:  ## Fail if Buildroot drops any defconfig option (needs the build VM)
	tools/check-defconfigs

image-qemu:
	tools/build-image qemu

image-rpi3:        ## Buildroot image for the Pi 3 (software rendering) -> image/output/rpi3
	tools/build-image rpi3

image-rpi4:
	tools/build-image rpi4

image-x86_64:      ## Buildroot image for a 64-bit PC (UEFI, from a USB drive: tools/flash-usb) -> image/output/x86_64
	tools/build-image x86_64

smoke-x86_64:      ## Boot the PC image in QEMU from a USB drive, beside a disk it must not touch (emulated: minutes)
	node tools/x86-smoke.ts

smoke-x86_64-wake: ## Take the PC image's USB drive away while it sleeps, in QEMU, and check what it does (emulated: half an hour)
	node tools/x86-wake-smoke.ts

image-rpi4-demo:   ## A Pi 4 image that starts with the demo library and a pretend mailbox (any board: DEMO=1 tools/build-image qemu)
	DEMO=1 tools/build-image rpi4

qemu:              ## Boot the QEMU image (needs: brew install qemu)
	tools/run-qemu

smoke-kms:         ## The compositor's real display loop in the build VM on a pretend display (vkms): first frame, mouse, a drag, a bus call, a screenshot, a clean stop (~20 s once built)
	tools/kms-smoke

smoke-qemu:        ## Boot the QEMU image headless and check it (session, /data, compositor on KMS, input)
	node tools/qemu-smoke.ts --screenshot docs/screenshots/m1-kms-qemu.png

smoke-deploy:      ## smoke-qemu, then deploy fresh binaries to it over SSH and check the restart
	tools/build-device-bins
	node tools/qemu-smoke.ts --deploy

smoke-report:      ## smoke-qemu, then run the hardware report (tools/pi-report) against it
	node tools/qemu-smoke.ts --report

device-bins:       ## Build session/compositor/kms-probe with the image toolchain -> target/device
	tools/build-device-bins

deploy:            ## make deploy HOST=moxon.local [PORT=22]
	tools/deploy-to-pi $(HOST) $(or $(PORT),22)

deploy-one:        ## make deploy-one BIN=dbd HOST=moxon.local [PORT=22]: build one binary in the VM, push it, restart only what runs it
	tools/deploy-one $(BIN) $(HOST) $(or $(PORT),22)

style-watch:       ## make style-watch HOST=localhost:2222 (or HOST=mac) FILE=my.css [TARGET=system]: each save restyles the device
	node tools/style-watch.ts $(HOST) $(or $(TARGET),system) $(FILE)

pi-state:          ## make pi-state HOST=192.168.1.50: services, power, network, display and session's log
	tools/pi-state $(HOST) $(or $(PORT),22)

pi-shot:           ## make pi-shot HOST=192.168.1.50 OUT=shot.png [APP=org.moxon-os.editor]: a screenshot from the device
	tools/pi-shot $(HOST) $(or $(OUT),pi-shot.png) "$(APP)" $(or $(PORT),22)

pi-report:         ## make pi-report HOST=moxon.local: hardware report and Spike A-D numbers
	tools/pi-report $(HOST) $(or $(PORT),22)

style-export:      ## Write the system style into a gallery page to edit in a browser (EDITS=file OUT=file)
	node tools/style-export.ts $(EDITS) -o $(or $(OUT),style.html)

css-conformance:   ## Redraw the CSS conformance references with headless Chrome (ONLY=prefix); the compositor test compares with them
	node tools/css-conformance.ts $(ONLY)

arch-diagrams:     ## Redraw docs/architecture-{overview,diagram}.{svg,png} (needs Chrome)
	node tools/arch-diagrams.ts
