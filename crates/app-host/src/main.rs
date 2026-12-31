//! `app-host`: run one app, or install the apps that ship with the system.
//!
//! ```text
//! app-host --app ID        run installed app ID (what session's `launch` starts)
//! app-host --source DIR    run the app in DIR straight from its TypeScript
//!                          sources, read as they're imported (development)
//! app-host --bundle FILE   run a packed app (dist/sources.json), a WebAssembly
//!                          component (app.wasm) or a JavaScript bundle (app.js)
//!                          directly
//! app-host --install DIR   install each DIR/*/{manifest.json,sources.json}
//!                          (or app.wasm, or app.js), launching the ones marked autostart;
//!                          then exit
//! app-host --uninstall ID  remove installed app ID (what session's `uninstall`
//!                          starts, once it has stopped the app); then exit
//! ```
//!
//! It uses the bus connection session made for it (which identifies an app by its
//! id) or, run by hand, the default socket.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use app_host::install;
use app_host::modules::App;
use app_host::runtime::{self, Exit, Program};
use bus_client::Client;

enum Mode {
    App(String),
    Source(PathBuf),
    Bundle(PathBuf),
    Install(PathBuf),
    Uninstall(String),
}

fn main() -> ExitCode {
    // One `LEVEL message` line per record, which session reads back as the app's
    // logs (see app_host::logline).
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format(|buf, r| {
            std::io::Write::write_all(
                buf,
                app_host::logline::format(r.level(), &r.args().to_string()).as_bytes(),
            )
        })
        .init();
    let mode = match parse(std::env::args().skip(1)) {
        Ok(m) => m,
        Err(e) => {
            eprintln!(
                "app-host: {e}\nusage: app-host (--app ID | --source DIR | --bundle FILE | --install DIR | --uninstall ID)"
            );
            return ExitCode::from(2);
        }
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    let local = tokio::task::LocalSet::new();
    match local.block_on(&runtime, run(mode)) {
        Ok(code) => code,
        Err(e) => {
            log::error!("app-host: {e}");
            ExitCode::FAILURE
        }
    }
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Mode, String> {
    let (flag, value) = (args.next().ok_or("missing a mode")?, args.next());
    let value = value.ok_or(format!("{flag} needs a value"))?;
    if let Some(extra) = args.next() {
        return Err(format!("unexpected argument {extra}"));
    }
    match flag.as_str() {
        "--app" => Ok(Mode::App(value)),
        "--source" => Ok(Mode::Source(value.into())),
        "--bundle" => Ok(Mode::Bundle(value.into())),
        "--install" => Ok(Mode::Install(value.into())),
        "--uninstall" => Ok(Mode::Uninstall(value)),
        other => Err(format!("unknown argument {other}")),
    }
}

async fn run(mode: Mode) -> Result<ExitCode, String> {
    let bus = Client::connect_default().await.map_err(|e| format!("cannot reach the bus: {e}"))?;
    let (name, program, app) = match mode {
        Mode::Install(dir) => return install_all(&bus, &dir).await.map(|()| ExitCode::SUCCESS),
        Mode::Uninstall(id) => {
            let gone =
                install::uninstall(&bus, &id, false).await.map_err(|e| format!("uninstalling {id}: {e}"))?;
            log::info!(
                "app-host: uninstalled {} ({id}): {} files, {} permissions",
                gone.name,
                gone.erased.blobs,
                gone.grants
            );
            return Ok(ExitCode::SUCCESS);
        }
        Mode::Source(dir) => {
            let app = App::from_dir(&dir)?;
            (app.entry.clone(), Program::Sources(app), None)
        }
        Mode::Bundle(path) => {
            let name = path.display().to_string();
            let app = name.strip_suffix("/app.js").map(str::to_owned);
            (name, Program::read(&path)?, app)
        }
        Mode::App(id) => {
            let program = install::fetch_program(&bus, &id).await.map_err(|e| e.to_string())?;
            (id.clone(), program, Some(id))
        }
    };
    // A packed app may be older than the services: say which protocols it speaks,
    // so the broker can refuse what it would trip on, with what to do about it.
    if let Program::Sources(app) = &program
        && let Some(speaks) = app.speaks
        && let Err(e) = bus.speaks(speaks).await
    {
        log::warn!("app-host: couldn't tell the bus which protocols {name} speaks: {e}");
    }
    log::info!("app-host: running {name}");
    Ok(match runtime::run_program(bus, program, app.as_deref()).await? {
        Exit::Code(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Exit::Idle => ExitCode::SUCCESS,
        Exit::Failed(e) => {
            log::error!("app-host: {name} failed to load: {e}");
            ExitCode::FAILURE
        }
        Exit::Crashed(e) => {
            log::error!("app-host: {name} crashed: {e}");
            ExitCode::FAILURE
        }
    })
}

/// Wait (up to 30 s) until `names` are all on the bus: at boot, session starts
/// services together, and installing needs the database, launching needs session,
/// and apps need the compositor for their windows.
async fn wait_for(bus: &Client, names: &[&str]) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let missing: Vec<&str> = match bus.list().await {
            Ok(list) => names.iter().copied().filter(|n| !list.services.contains_key(*n)).collect(),
            Err(_) => names.to_vec(),
        };
        if missing.is_empty() {
            return;
        }
        if std::time::Instant::now() >= deadline {
            log::warn!("app-host: going ahead without {}", missing.join(", "));
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// Install every app under `dir`, and launch the autostart ones. One app's failure
/// doesn't stop the others.
async fn install_all(bus: &Client, dir: &Path) -> Result<(), String> {
    wait_for(
        bus,
        &[
            protocol::db::SERVICE,
            protocol::perm::SERVICE,
            protocol::session::SERVICE,
            protocol::scene::SERVICE,
        ],
    )
    .await;
    let scan = install::scan(dir)?;
    for why in &scan.skipped {
        log::error!("app-host: {why}");
    }
    for (app, manifest) in scan.apps {
        let Some(code) = install::code_file(&app) else { continue };
        match install::install_from_system(bus, &manifest, &code).await {
            Ok(done) => log::info!(
                "app-host: {} {}",
                manifest.id,
                if done.changed { "installed" } else { "already installed" }
            ),
            Err(e) => {
                log::error!("app-host: installing {}: {e}", manifest.id);
                continue;
            }
        }
        match install::grant(bus, &manifest).await {
            Ok(made) => {
                for g in made {
                    log::info!("app-host: granted {} to {}", g.rule.describe(), manifest.id);
                }
            }
            // It runs, with what it has; it can still ask.
            Err(e) => log::error!("app-host: granting {} its permissions: {e}", manifest.id),
        }
        if manifest.autostart
            && let Err(e) = install::launch(bus, &manifest.id).await
        {
            log::error!("app-host: launching {}: {e}", manifest.id);
        }
    }
    match install::remove_renamed(bus).await {
        Ok(gone) if gone.is_empty() => {}
        Ok(gone) => log::info!("app-host: removed under their old ids: {}", gone.join(", ")),
        Err(e) => log::error!("app-host: removing the system's apps under their old ids: {e}"),
    }
    Ok(())
}
