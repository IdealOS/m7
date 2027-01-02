//! `backup-server`: the offsite backup server, and the commands that manage it.
//!
//! ```text
//! backup-server serve [--listen ADDR] [--max-object SIZE] [--max-manifest SIZE] [--rate N] [--burst N] [--removal-wait 30d]
//! backup-server new-vault NAME [--quota SIZE]         make a vault (10G unless given); prints its id
//! backup-server invite VAULT [--role device|admin] [--name NAME] [--expires 24h]
//!                                                     a one-time code a device enrols with
//! backup-server list                                  vaults with their usage, credentials, invites
//! backup-server revoke KEY_PREFIX                     a credential can't be used again, and the removals it asked for are off
//! backup-server removals VAULT                        objects devices asked to have removed, and when they go
//! backup-server keep VAULT NAME|all                   don't remove them
//! backup-server set-quota VAULT SIZE
//! ```
//!
//! Every command takes `--data DIR` (default: `$BACKUP_SERVER_DATA`). The management
//! commands change `registry.json` there under its lock; a running server picks the
//! change up on its next request. Sizes: `20G`, `512M`; durations: `24h`, `7d`.

use backup_server::registry::{self, Invite, Registry, RegistryFile, Role, Vault};
use backup_server::removals::Removals;
use backup_server::server::{self, Config, Server};
use backup_server::units::{format_size, parse_duration, parse_size};
use backup_server::{now, store};
use std::path::PathBuf;
use std::sync::Arc;

/// A vault's quota unless `--quota` says otherwise.
const DEFAULT_QUOTA: &str = "10G";

const USAGE: &str = "usage: backup-server [--data DIR] serve [--listen ADDR] [--max-object SIZE] [--max-manifest SIZE] [--rate N] [--burst N] [--removal-wait 30d]
       backup-server [--data DIR] new-vault NAME [--quota SIZE]   (default 10G)
       backup-server [--data DIR] invite VAULT [--role device|admin] [--name NAME] [--expires 24h]
       backup-server [--data DIR] list
       backup-server [--data DIR] revoke KEY_PREFIX
       backup-server [--data DIR] removals VAULT
       backup-server [--data DIR] keep VAULT NAME|all
       backup-server [--data DIR] set-quota VAULT SIZE
--data defaults to $BACKUP_SERVER_DATA.";

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let mut data = std::env::var_os("BACKUP_SERVER_DATA").map(PathBuf::from);
    let mut positional = Vec::new();
    let mut options = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--data" {
            data = args.next().map(PathBuf::from);
        } else if let Some(option) = arg.strip_prefix("--") {
            let Some(value) = args.next() else { fail(&format!("--{option} needs a value")) };
            options.push((option.to_string(), value));
        } else {
            positional.push(arg);
        }
    }
    let Some(data) = data else { fail("no data directory: pass --data DIR or set BACKUP_SERVER_DATA") };
    let option = |name: &str| options.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    let known = |allowed: &[&str]| {
        for (name, _) in &options {
            if !allowed.contains(&name.as_str()) {
                fail(&format!("unknown option --{name}"));
            }
        }
    };
    let file = RegistryFile::new(&data);
    let words: Vec<&str> = positional.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["serve"] => {
            known(&["listen", "max-object", "max-manifest", "rate", "burst", "removal-wait"]);
            let mut config = Config::new(data.clone());
            if let Some(v) = option("max-object") {
                config.max_object = parse_size(v).unwrap_or_else(|| fail("--max-object: a size, like 256M"));
            }
            if let Some(v) = option("max-manifest") {
                config.max_manifest =
                    parse_size(v).unwrap_or_else(|| fail("--max-manifest: a size, like 64M"));
            }
            if let Some(v) = option("rate") {
                config.rate = v.parse().unwrap_or_else(|_| fail("--rate: requests a second"));
            }
            if let Some(v) = option("burst") {
                config.burst = v.parse().unwrap_or_else(|_| fail("--burst: requests"));
            }
            if let Some(v) = option("removal-wait") {
                let wait = parse_duration(v).unwrap_or_else(|| fail("--removal-wait: like 30d"));
                config.removal_wait = std::time::Duration::from_secs(wait);
                config.sweep_every =
                    config.sweep_every.min(config.removal_wait.max(std::time::Duration::from_secs(1)));
            }
            serve(config, option("listen").unwrap_or("127.0.0.1:8470"));
        }
        ["new-vault", name] => {
            known(&["quota"]);
            let quota = parse_size(option("quota").unwrap_or(DEFAULT_QUOTA))
                .unwrap_or_else(|| fail("--quota: a size, like 20G"));
            let id = registry::new_id();
            let name = name.to_string();
            update(&file, |r| {
                r.vaults.insert(id.clone(), Vault { name, quota, created: now() });
                Ok(())
            });
            println!("{id}");
        }
        ["invite", vault] => {
            known(&["role", "name", "expires"]);
            let role = Role::parse(option("role").unwrap_or("device"))
                .unwrap_or_else(|| fail("--role: device or admin"));
            let expires = parse_duration(option("expires").unwrap_or("24h"))
                .unwrap_or_else(|| fail("--expires: like 24h"));
            let name = option("name").unwrap_or(role.as_str()).to_string();
            let code = registry::new_code();
            let vault = vault.to_string();
            update(&file, |r| {
                if !r.vaults.contains_key(&vault) {
                    return Err(format!("no vault {vault}"));
                }
                r.invites.push(Invite {
                    code_sha256: registry::code_sha256(&code),
                    vault: vault.clone(),
                    role,
                    name,
                    expires: now() + expires,
                });
                Ok(())
            });
            println!("{code}");
            eprintln!(
                "A one-time code for a {} credential in vault {vault}, for {}.",
                role.as_str(),
                option("expires").unwrap_or("24h")
            );
        }
        ["list"] => {
            known(&[]);
            list(&data, &load(&file));
        }
        ["revoke", prefix] => {
            known(&[]);
            let prefix = prefix.to_string();
            let key = update(&file, |r| {
                let keys = r.keys_starting(&prefix);
                let [key] = keys.as_slice() else {
                    return Err(format!("{} credentials start with {prefix}", keys.len()));
                };
                let credential = r.credentials.get_mut(key).expect("listed");
                if credential.revoked.is_some() {
                    return Err("already revoked".into());
                }
                credential.revoked = Some(now());
                Ok((key.clone(), credential.vault.clone()))
            });
            let (key, vault) = key;
            println!("revoked {key}");
            // A stolen device may have asked for things to go: they stay.
            let kept = Removals::new(&data).keep_asked_by(&vault, &key);
            let kept = kept.unwrap_or_else(|e| fail(&format!("calling off its removals: {e}")));
            if !kept.is_empty() {
                println!("{} objects it asked to have removed stay", kept.len());
            }
        }
        ["removals", vault] => {
            known(&[]);
            let pending = Removals::new(&data).pending(vault).unwrap_or_else(|e| fail(&e.to_string()));
            for (name, removal) in &pending {
                for step in &removal.pending {
                    println!(
                        "{name}  {} in {:.1} days, asked by {}…",
                        if step.replacement.is_some() { "partly blanked" } else { "deleted" },
                        step.due.saturating_sub(now()) as f64 / 86_400.0,
                        &step.by[..16.min(step.by.len())]
                    );
                }
            }
            println!("{} objects to go", pending.len());
        }
        ["keep", vault, name] => {
            known(&[]);
            let removals = Removals::new(&data);
            let names: Vec<String> = if *name == "all" {
                let pending = removals.pending(vault).unwrap_or_else(|e| fail(&e.to_string()));
                pending.into_iter().map(|(name, _)| name).collect()
            } else if store::Kind::Object.valid_name(name) {
                vec![name.to_string()]
            } else {
                fail("an object's name is 64 hex digits; or say all")
            };
            let mut kept = 0;
            for name in &names {
                kept += removals.keep(vault, name).unwrap_or_else(|e| fail(&e.to_string())) as u32;
            }
            println!("{kept} objects stay");
        }
        ["set-quota", vault, size] => {
            known(&[]);
            let quota = parse_size(size).unwrap_or_else(|| fail("a size, like 40G"));
            let vault = vault.to_string();
            update(&file, |r| {
                r.vaults.get_mut(&vault).ok_or(format!("no vault {vault}"))?.quota = quota;
                Ok(())
            });
        }
        _ => fail("unknown command"),
    }
}

fn serve(config: Config, listen: &str) {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("a tokio runtime");
    runtime.block_on(async {
        let server = match Server::open(config.clone()) {
            Ok(server) => Arc::new(server),
            Err(e) => fail(&format!("can't open {}: {e}", config.data.display())),
        };
        let listener = match tokio::net::TcpListener::bind(listen).await {
            Ok(listener) => listener,
            Err(e) => fail(&format!("can't listen on {listen}: {e}")),
        };
        log::info!(
            "backup-server {} on {listen}, data in {}",
            env!("CARGO_PKG_VERSION"),
            config.data.display()
        );
        server::run(listener, server, shutdown_signal()).await;
        log::info!("stopped");
    });
}

/// SIGINT (pm2's stop and reload) or SIGTERM.
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt()).expect("SIGINT handler");
    let mut terminate = signal(SignalKind::terminate()).expect("SIGTERM handler");
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
    }
}

fn list(data: &std::path::Path, registry: &Registry) {
    let store = store::Store::open(data).unwrap_or_else(|e| fail(&e.to_string()));
    println!("vaults:");
    for (id, vault) in &registry.vaults {
        let usage = store.usage(id);
        println!(
            "  {id}  {:<16} {} of {}  ({} objects, {} manifests)",
            vault.name,
            format_size(usage.bytes),
            format_size(vault.quota),
            usage.objects,
            usage.manifests
        );
    }
    println!("credentials:");
    for (key, credential) in &registry.credentials {
        let state = if credential.revoked.is_some() { "  REVOKED" } else { "" };
        println!(
            "  {}…  {:<6} {:<16} vault {}{state}",
            &key[..16],
            credential.role.as_str(),
            credential.name,
            credential.vault
        );
    }
    let invites: Vec<_> = registry.invites.iter().filter(|i| i.expires > now()).collect();
    println!("pending invites: {}", invites.len());
    for invite in invites {
        println!(
            "  {:<6} {:<16} vault {}, {} min left",
            invite.role.as_str(),
            invite.name,
            invite.vault,
            (invite.expires - now()) / 60
        );
    }
}

fn load(file: &RegistryFile) -> Registry {
    file.load().unwrap_or_else(|e| fail(&e.to_string()))
}

fn update<T>(file: &RegistryFile, change: impl FnOnce(&mut Registry) -> Result<T, String>) -> T {
    if let Some(dir) = file.path().parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| fail(&format!("{}: {e}", dir.display())));
    }
    file.update(now(), change).unwrap_or_else(|e| fail(&e.to_string()))
}

fn fail(message: &str) -> ! {
    eprintln!("backup-server: {message}\n{USAGE}");
    std::process::exit(2);
}
