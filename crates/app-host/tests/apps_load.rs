//! Every app in the repository loads from its sources: each import resolves,
//! each file's types strip, and QuickJS links the modules. Type-checking doesn't
//! cover that last one: QuickJS refuses a name that two `export *` both give,
//! even when it's the same thing.

use std::path::{Path, PathBuf};

use app_host::modules::App;
use app_host::runtime::{self, Program};
use bus_client::Client;
use tokio::net::UnixListener;

#[tokio::test]
async fn every_app_loads_from_its_sources() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut apps: Vec<PathBuf> = ["apps", "fixtures/apps"]
        .iter()
        .flat_map(|d| std::fs::read_dir(repo.join(d)).unwrap())
        .map(|e| e.unwrap().path())
        .filter(|p| p.join("src/main.ts").is_file())
        .collect();
    apps.sort();
    assert!(apps.len() > 20, "{apps:?}");

    let dir = std::env::temp_dir().join(format!("ah-load-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let mut failed = Vec::new();
    for app in &apps {
        let bus = Client::connect(&socket).await.unwrap();
        let loaded = tokio::task::LocalSet::new()
            .run_until(async { runtime::load(bus, Program::Sources(App::from_dir(app)?))? })
            .await;
        if let Err(e) = loaded {
            failed.push(format!("{}: {e}", app.file_name().unwrap().to_string_lossy()));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
