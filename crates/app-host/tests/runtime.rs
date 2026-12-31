//! app-host's runtime against a real broker: timers, requests, streams, cancels,
//! errors and how a run ends.

use std::path::PathBuf;
use std::time::Duration;

use app_host::modules::{App, Sources};
use app_host::runtime::{self, Exit, Program};
use bus_client::{Client, Incoming};
use serde_json::{Value, json};
use tokio::net::UnixListener;

struct Bus {
    dir: PathBuf,
    socket: PathBuf,
}

impl Bus {
    fn start(name: &str) -> Bus {
        let dir = std::env::temp_dir().join(format!("ah-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        Bus { dir, socket }
    }

    async fn client(&self) -> Client {
        Client::connect(&self.socket).await.unwrap()
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A service `svc`: `echo` answers its params, `fail` an error, `count` streams
/// 0..n then ends, `forever` streams until cancelled and then reports it on
/// `cancelled` requests. Every request is also published to `seen`.
async fn service(bus: &Bus) {
    let svc = bus.client().await;
    svc.claim("svc").await.unwrap();
    let mut requests = svc.take_requests().unwrap();
    tokio::spawn(async move {
        let mut cancels = 0;
        while let Some(incoming) = requests.next().await {
            match incoming {
                Incoming::Request { id, method, params, .. } => match method.as_str() {
                    "echo" => svc.respond(id, Ok(params)).await.unwrap(),
                    "fail" => {
                        let e = protocol::BusError { code: "nope".into(), message: "no".into() };
                        svc.respond(id, Err(e)).await.unwrap();
                    }
                    "count" => {
                        for n in 0..params.as_u64().unwrap() {
                            svc.stream(id, json!(n)).await.unwrap();
                        }
                        svc.respond(id, Ok(Value::Null)).await.unwrap();
                    }
                    "forever" => svc.stream(id, json!("tick")).await.unwrap(),
                    "cancels" => svc.respond(id, Ok(json!(cancels))).await.unwrap(),
                    _ => {}
                },
                Incoming::Cancel { .. } => cancels += 1,
            }
        }
    });
}

async fn run(bus: &Bus, source: &str) -> Exit {
    let client = bus.client().await;
    let local = tokio::task::LocalSet::new();
    let source = source.to_owned();
    tokio::time::timeout(Duration::from_secs(10), local.run_until(runtime::run(client, "test.js", &source)))
        .await
        .expect("finished in time")
        .unwrap()
}

/// Scripts report by exiting with a code: 0 when every check held, else which one failed.
#[tokio::test]
async fn timers_requests_and_streams() {
    let bus = Bus::start("basics");
    service(&bus).await;
    let script = r#"
        const fail = (n) => __moxon.exit(n);
        const order = [];
        setTimeout(() => order.push("b"), 20);
        setTimeout(() => order.push("a"), 5);
        const cancelled = setTimeout(() => fail(1), 10);
        clearTimeout(cancelled);
        let ticks = 0;
        const iv = setInterval(() => { if (++ticks === 3) clearInterval(iv); }, 1);
        await new Promise((r) => setTimeout(r, 40));
        if (order.join("") !== "ab") fail(2);
        if (ticks !== 3) fail(3);

        const echoed = await __moxon.request("svc", "echo", {x: [1, "two"]});
        if (JSON.stringify(echoed) !== '{"x":[1,"two"]}') fail(4);
        try { await __moxon.request("svc", "fail", null); fail(5); }
        catch (e) { if (e.code !== "nope" || e.message !== "no") fail(6); }
        try { await __moxon.request("nobody", "x", null); fail(7); }
        catch (e) { if (e.code !== "no_such_service") fail(8); }

        const parts = [];
        await new Promise((resolve) => __moxon.stream("svc", "count", 3, (p) => parts.push(p), (err) => err ? fail(9) : resolve()));
        if (parts.join() !== "0,1,2") fail(10);

        // Cancelling a stream tells the service.
        let cancel;
        await new Promise((resolve) => { cancel = __moxon.stream("svc", "forever", null, resolve, () => fail(11)); });
        cancel();
        cancel(); // harmless
        await new Promise((r) => setTimeout(r, 30));
        if (await __moxon.request("svc", "cancels", null) !== 1) fail(12);
        console.log("all good", {n: 1});
        __moxon.exit(0);
    "#;
    assert_eq!(run(&bus, script).await, Exit::Code(0));
}

#[tokio::test]
async fn a_run_ends_when_nothing_is_left_to_wait_for() {
    let bus = Bus::start("idle");
    assert_eq!(run(&bus, "setTimeout(() => {}, 10);").await, Exit::Idle);
}

#[tokio::test]
async fn load_failures_and_uncaught_errors() {
    let bus = Bus::start("errors");
    let Exit::Failed(why) = run(&bus, "throw new Error('broken at load');").await else { panic!() };
    assert!(why.contains("broken at load"), "{why}");
    let Exit::Failed(why) = run(&bus, "await Promise.reject(new Error('async load'));").await else {
        panic!()
    };
    assert!(why.contains("async load"), "{why}");
    let Exit::Failed(why) = run(&bus, "this is not javascript").await else { panic!() };
    assert!(why.to_lowercase().contains("syntax"), "{why}");
    // An error in a callback is logged, and the app carries on.
    let script =
        "setTimeout(() => { throw new Error('in a timer'); }, 1); setTimeout(() => __moxon.exit(7), 20);";
    assert_eq!(run(&bus, script).await, Exit::Code(7));
}

/// HTML the app made (the Editor's preview) is made a first-party tree; too
/// much of it is refused.
#[tokio::test]
async fn html_the_app_made_is_made_a_first_party_tree() {
    let bus = Bus::start("html-string");
    let script = r#"
        const fail = (n) => __moxon.exit(n);
        const tree = await __moxon.htmlString("<h1>Note</h1><p>See <a href='doc:1'>this</a>.<script>x()</script>");
        if (JSON.stringify(tree.links) !== '["doc:1"]') fail(1);
        if (tree.profile !== "FirstParty") fail(2);
        if (JSON.stringify(tree.nodes).includes("x()")) fail(3);
        try { await __moxon.htmlString("x".repeat(3 * 1024 * 1024)); fail(4); }
        catch (e) { if (e.code !== "too_large") fail(5); }
        __moxon.exit(0);
    "#;
    assert_eq!(run(&bus, script).await, Exit::Code(0));
}

/// A help page: a blob read as the app (from a pretend `db`), made a tree.
#[tokio::test]
async fn html_pages_are_read_from_blobs_and_made_trees() {
    let bus = Bus::start("html");
    let db = bus.client().await;
    db.claim("db").await.unwrap();
    let mut requests = db.take_requests().unwrap();
    let dir = bus.dir.clone();
    tokio::spawn(async move {
        while let Some(incoming) = requests.next().await {
            let Incoming::Request { id, method, params, .. } = incoming else { continue };
            assert_eq!(method, "get_blob");
            if params["hash"] != "aa" {
                let e = protocol::BusError { code: "not_found".into(), message: "no blob".into() };
                db.respond(id, Err(e)).await.unwrap();
                continue;
            }
            let path = dir.join("page.html");
            std::fs::write(
                &path,
                "<h1>Help</h1><p>See <a href='compose.html'>writing</a>.<script>x()</script>",
            )
            .unwrap();
            let fd = std::os::fd::OwnedFd::from(std::fs::File::open(&path).unwrap());
            db.respond_with(id, Ok(json!({"hash": "aa", "size": 1})), vec![fd]).await.unwrap();
        }
    });
    let script = r#"
        const fail = (n) => __moxon.exit(n);
        const tree = await __moxon.htmlPage("aa");
        if (JSON.stringify(tree.links) !== '["compose.html"]') fail(1);
        const texts = JSON.stringify(tree.nodes);
        if (!texts.includes("Help") || texts.includes("x()")) fail(2);
        try { await __moxon.htmlPage("bb"); fail(3); }
        catch (e) { if (e.code !== "not_found") fail(4); }
        __moxon.exit(0);
    "#;
    assert_eq!(run(&bus, script).await, Exit::Code(0));
}

/// Run the app packed in `sources` (a `sources.json`'s value).
async fn run_sources(bus: &Bus, sources: Value) -> Exit {
    let client = bus.client().await;
    let app = App::packed(Sources::parse(&sources.to_string()).unwrap());
    let local = tokio::task::LocalSet::new();
    let running = local.run_until(runtime::run_program(client, Program::Sources(app), None));
    tokio::time::timeout(Duration::from_secs(10), running).await.expect("finished in time").unwrap()
}

/// TypeScript files, each a module: imports (the SDK's by name, a dynamic one,
/// two that import each other), text files, assets, and errors that say where
/// in the `.ts` they are.
#[tokio::test]
async fn an_app_runs_from_its_typescript_sources() {
    let bus = Bus::start("sources");
    let main = r#"import { greet, type Greeting } from "moxonkit";
import style from "./style.css";
import { even } from "./even.ts";

const hi: Greeting = greet("you" as string);
const fail = (n: number): void => __moxon.exit(n);
if (hi !== "hi you") fail(1);
if (style !== "a { color: red }") fail(2);
if (!even(4)) fail(3);
if (__MOXON_ASSETS__["back.png"] !== "ab12") fail(4);
const later = await import("./later.ts");
if (later.default !== 7) fail(5);
function where(): string { return new Error().stack ?? ""; }
if (!where().includes("(apps/x/src/main.ts:13:")) { console.log(where()); fail(6); }
__moxon.exit(0);
"#;
    let files = json!({
        "apps/x/src/main.ts": main,
        "apps/x/src/style.css": "a { color: red }",
        "apps/x/src/even.ts": "import { odd } from './odd.ts';\nexport const even = (n: number): boolean => n === 0 || odd(n - 1);\n",
        "apps/x/src/odd.ts": "import { even } from './even.ts';\nexport const odd = (n: number): boolean => n !== 0 && even(n - 1);\n",
        "apps/x/src/later.ts": "const n: number = 7;\nexport default n;\n",
        "sdk/src/index.ts": "export type Greeting = string;\nexport * from './greet.ts';\n",
        "sdk/src/greet.ts": "export const greet = (who: string) => `hi ${who}`;\n",
    });
    let app = json!({
        "entry": "apps/x/src/main.ts",
        "imports": {"moxonkit": "sdk/src/index.ts"},
        "assets": {"back.png": "ab12"},
        "files": files,
    });
    assert_eq!(run_sources(&bus, app).await, Exit::Code(0));
}

/// An app installed before SDK 0.2 carries that SDK, which has the old names in it.
#[tokio::test]
async fn an_app_packed_with_the_old_names_still_runs() {
    let bus = Bus::start("old-names");
    let app = json!({
        "entry": "apps/x/src/main.ts",
        "imports": {"@idealos/sdk": "sdk/src/index.ts"},
        "assets": {"back.png": "ab12"},
        "files": {
            "apps/x/src/main.ts": "import { asset, exit } from '@idealos/sdk';\nexit(asset('back.png') === 'ab12' ? 0 : 1);\n",
            "sdk/src/index.ts": "export const asset = (n: string): string => __IDEALOS_ASSETS__[n];\nexport const exit = (n: number): void => __idealos.exit(n);\n",
        },
    });
    assert_eq!(run_sources(&bus, app).await, Exit::Code(0));
}

#[tokio::test]
async fn sources_that_wont_load_say_which_file_and_why() {
    let bus = Bus::start("bad-sources");
    let app = |main: &str, other: &str| json!({"entry": "a/main.ts", "files": {"a/main.ts": main, "a/b.ts": other}});
    for (main, other, want) in [
        ("import './gone.ts';", "", "a/gone.ts"),
        ("import 'left-pad';", "", "left-pad"),
        ("import './b.ts';", "enum E { A }", "a/b.ts"),
        ("enum E { A }", "", "a/main.ts"),
        ("import './b.ts';", "\nthrow new Error('broken');", "a/b.ts:2"),
    ] {
        let Exit::Failed(why) = run_sources(&bus, app(main, other)).await else { panic!("{main} ran") };
        assert!(why.contains(want), "{main}: {why}");
    }
}

/// Runs the WebAssembly app in tests/guest as test `name`.
async fn run_wasm(bus: &Bus, name: &str) -> Exit {
    run_guest(bus, "guest.wasm", name).await
}

async fn run_guest(bus: &Bus, file: &str, name: &str) -> Exit {
    let guest = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(file);
    let program = Program::read(&guest).unwrap();
    let client = bus.client().await;
    let local = tokio::task::LocalSet::new();
    let running = local.run_until(runtime::run_program(client, program, Some(name)));
    tokio::time::timeout(Duration::from_secs(60), running).await.expect("finished in time").unwrap()
}

#[tokio::test]
async fn a_webassembly_app_has_timers_requests_and_streams() {
    let bus = Bus::start("wasm-bus");
    service(&bus).await;
    assert_eq!(run_wasm(&bus, "bus").await, Exit::Code(7));
    assert_eq!(run_wasm(&bus, "idle").await, Exit::Idle);
}

/// Its sound goes down a pipe, a little at a time as it's asked for, and goes on when
/// the output changes.
#[tokio::test]
async fn a_webassembly_app_plays_its_own_sound() {
    let bus = Bus::start("wasm-sound");
    let audio = bus.client().await;
    audio.claim("audio").await.unwrap();
    let mut requests = audio.take_requests().unwrap();
    let audiod = async move {
        let mut opened = async |rate: u32| {
            let Some(Incoming::Request { id, method, stream, mut fds, .. }) = requests.next().await else {
                panic!("no request")
            };
            assert_eq!((method.as_str(), stream, fds.len()), ("samples", true, 1));
            audio.stream(id, json!({"rate": rate})).await.unwrap();
            (id, std::fs::File::from(fds.remove(0)))
        };
        let (id, mut pipe) = opened(1000).await;
        let read = tokio::task::spawn_blocking(move || {
            // More than it's asked for at once: it was asked again.
            let mut got = [0; 60 * 4];
            std::io::Read::read_exact(&mut pipe, &mut got).unwrap();
            got
        });
        let got: Vec<f32> =
            read.await.unwrap().as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        let want: Vec<f32> = (0..40).chain(0..20).map(|n| n as f32).collect();
        assert_eq!(got, want);
        let e = protocol::BusError { code: "output_changed".into(), message: "another".into() };
        audio.respond(id, Err(e)).await.unwrap();
        let (id, _pipe) = opened(2000).await;
        audio.respond(id, Ok(Value::Null)).await.unwrap();
    };
    let ((), exit) = tokio::join!(audiod, run_wasm(&bus, "sound"));
    assert_eq!(exit, Exit::Code(0));
}

/// guest-idealos.wasm is the same guest built before SDK 0.2, against `idealos:app`.
#[tokio::test]
async fn a_webassembly_app_built_with_the_old_name_still_runs() {
    let bus = Bus::start("wasm-old");
    service(&bus).await;
    assert_eq!(run_guest(&bus, "guest-idealos.wasm", "bus").await, Exit::Code(7));
    assert_eq!(run_guest(&bus, "guest-idealos.wasm", "jobs").await, Exit::Code(0));
}

#[tokio::test]
async fn a_webassembly_apps_standard_library_works_without_files() {
    let bus = Bus::start("wasm-std");
    assert_eq!(run_wasm(&bus, "std").await, Exit::Code(0));
    assert_eq!(run_wasm(&bus, "files").await, Exit::Code(0));
    assert_eq!(run_wasm(&bus, "exit").await, Exit::Code(1));
}

#[tokio::test]
async fn a_webassembly_apps_memory_is_limited() {
    let bus = Bus::start("wasm-memory");
    // Of 256 MB, in blocks of 16, all but the one its own things are in.
    assert_eq!(run_wasm(&bus, "memory").await, Exit::Code(15));
}

/// Jobs run on workers: other instances, which can't reach the bus.
#[tokio::test]
async fn a_webassembly_app_has_workers() {
    let bus = Bus::start("wasm-jobs");
    assert_eq!(run_wasm(&bus, "jobs").await, Exit::Code(0));
}

/// A panic is a trap, which says where: the guest's own functions.
#[tokio::test]
async fn a_webassembly_app_that_panics_ends_with_its_stack() {
    let bus = Bus::start("wasm-panic");
    let Exit::Failed(why) = run_wasm(&bus, "panic").await else { panic!("it loaded") };
    assert!(why.contains("unreachable") && why.contains("start"), "{why}");
    let Exit::Crashed(why) = run_wasm(&bus, "panic-later").await else { panic!("it went on") };
    assert!(why.contains("unreachable") && why.contains("::explode"), "{why}");
    let Exit::Failed(why) = run_wasm(&bus, "sleep").await else { panic!("it slept") };
    assert!(why.contains("set a timer instead"), "{why}");
}

#[tokio::test]
async fn webassembly_that_isnt_an_app_says_so() {
    let bus = Bus::start("wasm-bad");
    let client = bus.client().await;
    let module = Program::Wasm(b"\0asm\x01\0\0\0".to_vec());
    let local = tokio::task::LocalSet::new();
    let exit = local.run_until(runtime::run_program(client, module, None)).await.unwrap();
    assert!(matches!(&exit, Exit::Failed(why) if why.contains("component")), "{exit:?}");
}
