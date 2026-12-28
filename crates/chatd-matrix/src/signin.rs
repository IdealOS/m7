//! Signing in to a homeserver, and being signed in again after a restart.
//!
//! A server that has its users approve devices in a browser (OAuth 2.0's device grant:
//! matrix.org, and any that signs in through another site) is signed in to that way, so
//! no password comes near this device. One that has only passwords is asked for one,
//! which is used once and never kept.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bus_client::service::error;
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::authentication::oauth::error::DeviceCodeLoginError;
use matrix_sdk::authentication::oauth::registration::{
    ApplicationType, ClientMetadata, Localized, OAuthGrantType,
};
use matrix_sdk::authentication::oauth::{ClientRegistrationData, OAuthSession};
use matrix_sdk::cross_process_lock::CrossProcessLockConfig;
use matrix_sdk::encryption::{BackupDownloadStrategy, EncryptionSettings};
use matrix_sdk::ruma::api::client::session::get_login_types::v3::LoginType;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::{AuthSession, Client, ClientBuildError, SqliteStoreConfig};
use protocol::BusError;
use protocol::chat::{SignInEvent, SignInParams, code};
use serde::{Deserialize, Serialize};

use crate::matrix::http_fail;
use crate::net::Fail;

/// What the server shows the user this device as.
const DEVICE: &str = "Moxon";
const HOME_PAGE: &str = "https://github.com/moxonhq/moxon-os";
/// The server when none is given.
pub const USUAL_SERVER: &str = "matrix.org";

/// Everything needed to be signed in again: a secret.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    /// Where the homeserver is.
    pub homeserver: String,
    /// What the user typed for it.
    pub server: String,
    /// The folder of the SDK's stores, under the service's state.
    pub folder: String,
    /// What they're encrypted with, in hex.
    pub key: String,
    pub session: Session,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Session {
    Password(MatrixSession),
    Oauth(Box<OAuthSession>),
}

/// The session `client` has now, to keep.
pub fn session_of(client: &Client) -> Option<Session> {
    if let Some(s) = client.oauth().full_session() {
        return Some(Session::Oauth(Box::new(s)));
    }
    client.matrix_auth().session().map(Session::Password)
}

/// Whether the server no longer takes `client`'s sign-in. Not if it can't be asked.
pub async fn ended(client: &Client) -> bool {
    let asked = client.whoami().await;
    asked.is_err_and(|e| matches!(e.client_api_error_kind(), Some(ErrorKind::UnknownToken(_))))
}

/// `bytes` random bytes, in hex.
fn random(bytes: usize) -> Result<String, String> {
    let mut b = vec![0u8; bytes];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len() / 2).filter_map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
}

/// HTTPS as the other services have it: ring, and Mozilla's roots built in.
pub fn http() -> Result<reqwest::Client, String> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_root_certificates(roots)
        .with_no_client_auth();
    reqwest::Client::builder()
        .user_agent(DEVICE)
        .tls_backend_preconfigured(tls)
        .connect_timeout(std::time::Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())
}

async fn client(server: Server<'_>, state: &Path, folder: &str, key: &str) -> Result<Client, String> {
    let folder = state.join(folder);
    bus_client::paths::private_dir(&folder)?;
    let store = SqliteStoreConfig::with_low_memory_config(&folder).key(Some(&unhex(key)));
    let builder = Client::builder()
        .http_client(http()?)
        .sqlite_store_with_config_and_cache_path(store, None::<&Path>)
        // Only this program opens the stores. The default is a lock for sharing them,
        // renewed on disk 20 times a second: 13 GB a day on the device's SD card.
        .cross_process_store_config(CrossProcessLockConfig::SingleProcess)
        .handle_refresh_tokens()
        .with_encryption_settings(EncryptionSettings {
            auto_enable_cross_signing: true,
            auto_enable_backups: true,
            backup_download_strategy: BackupDownloadStrategy::AfterDecryptionFailure,
        });
    let (builder, server) = match server {
        Server::Named(s) => (builder.server_name_or_homeserver_url(s), s),
        Server::At(url) => (builder.homeserver_url(url), url),
    };
    builder.build().await.map_err(|e| {
        log::info!("chatd-matrix: no client for {server}: {e}");
        match e {
            ClientBuildError::SqliteStore(e) => format!("This device can't store the account: {e}"),
            _ => format!("There's no Matrix server to be found at {server}."),
        }
    })
}

enum Server<'a> {
    Named(&'a str),
    At(&'a str),
}

/// Sign in again as `saved` says. It asks the server nothing.
pub async fn restore(saved: &Saved, state: &Path) -> Result<Client, String> {
    let client = client(Server::At(&saved.homeserver), state, &saved.folder, &saved.key).await?;
    let session: AuthSession = match &saved.session {
        Session::Password(s) => AuthSession::Matrix(s.clone()),
        Session::Oauth(s) => AuthSession::OAuth(s.clone()),
    };
    client.restore_session(session).await.map_err(|e| e.to_string())?;
    Ok(client)
}

/// Sign in as `p` says, telling the user on the way through `say`.
pub async fn sign_in(
    p: &SignInParams,
    state: &Path,
    say: Option<impl AsyncFn(SignInEvent)>,
) -> Result<(Client, Saved), BusError> {
    let server = match p.server.as_deref().map(str::trim) {
        None | Some("") => USUAL_SERVER,
        Some(s) => s,
    };
    let broken = |e: String| error(code::UNAVAILABLE, e);
    let folder = random(16).map_err(broken)?;
    let key = random(32).map_err(broken)?;
    // Before the client, so that the stores are closed when it goes.
    let mut stores = Unfinished(Some(state.join(&folder)));
    let client = client(Server::Named(server), state, &folder, &key).await.map_err(broken)?;
    with_client(&client, p, say).await?;
    let session = session_of(&client).ok_or_else(|| broken("the server gave no sign-in".into()))?;
    let homeserver = client.homeserver().to_string();
    stores.0 = None;
    Ok((client, Saved { homeserver, server: server.into(), folder, key, session }))
}

/// The stores of a sign-in under way, removed if it fails or is given up.
struct Unfinished(Option<PathBuf>);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(folder) = &self.0 {
            let _ = std::fs::remove_dir_all(folder);
        }
    }
}

async fn with_client(
    client: &Client,
    p: &SignInParams,
    say: Option<impl AsyncFn(SignInEvent)>,
) -> Result<(), BusError> {
    if p.password.is_none() && client.oauth().server_metadata().await.is_ok() {
        match approve(client, say).await {
            // It has no such way to sign in: a password may do.
            Err(None) => {}
            Err(Some(e)) => return Err(e),
            Ok(()) => return Ok(()),
        }
    }
    let types = client.matrix_auth().get_login_types().await.map_err(|e| said(http_fail(&e)))?;
    if !types.flows.iter().any(|f| matches!(f, LoginType::Password(_))) {
        return Err(error(code::REFUSED, "This server has no way to sign in that works here."));
    }
    let (user, Some(password)) = (p.user.trim(), &p.password) else {
        return Err(error(code::NEEDS_PASSWORD, "This server asks for a user name and a password."));
    };
    if user.is_empty() {
        return Err(error(code::NEEDS_PASSWORD, "This server asks for a user name and a password."));
    }
    client
        .matrix_auth()
        .login_username(user, password)
        .initial_device_display_name(DEVICE)
        .request_refresh_token()
        .send()
        .await
        .map_err(|e| match e {
            matrix_sdk::Error::Http(e) => match http_fail(&e) {
                Fail::Refused(_) => error(code::REFUSED, "The user name or the password is wrong."),
                later => said(later),
            },
            e => error(code::REFUSED, e.to_string()),
        })?;
    Ok(())
}

/// Have the user approve this device in a browser. The error is none if the server
/// can't do that.
async fn approve(client: &Client, say: Option<impl AsyncFn(SignInEvent)>) -> Result<(), Option<BusError>> {
    let home = HOME_PAGE.parse().expect("a URL");
    let metadata = ClientMetadata {
        client_name: Some(Localized::new(DEVICE.to_owned(), None)),
        ..ClientMetadata::new(
            ApplicationType::Native,
            vec![OAuthGrantType::DeviceCode],
            Localized::new(home, None),
        )
    };
    let metadata = Raw::new(&metadata).map_err(|e| Some(error(code::UNAVAILABLE, e.to_string())))?;
    let login = client
        .oauth()
        .login_with_device_code(None, Some(ClientRegistrationData::new(metadata)), None)
        .await
        .map_err(|e| match e {
            DeviceCodeLoginError::NoDeviceAuthorizationEndpoint => None,
            e => Some(error(code::UNAVAILABLE, format!("The server couldn't start a sign-in: {e}"))),
        })?;
    let Some(say) = say else {
        return Err(Some(error(
            code::REFUSED,
            "This server signs in through a browser: ask with a streamed sign_in",
        )));
    };
    let url = login.verification_uri_complete().unwrap_or(login.verification_uri());
    if url.scheme() != "https" {
        return Err(Some(error(code::REFUSED, "The server's sign-in page isn't secure.")));
    }
    say(SignInEvent::Approve { url: url.to_string(), code: login.user_code().to_owned() }).await;
    login.finish().await.map_err(|e| {
        let why = match e {
            DeviceCodeLoginError::ExpiredToken => "The code wasn't used in time. Try again.".to_owned(),
            DeviceCodeLoginError::AccessDenied => "The sign-in was refused in the browser.".to_owned(),
            e => format!("The sign-in didn't finish: {e}"),
        };
        Some(error(code::REFUSED, why))
    })
}

fn said(f: Fail) -> BusError {
    match f {
        Fail::Refused(e) => error(code::REFUSED, e),
        Fail::Later(e) => error(code::UNAVAILABLE, format!("The server can't be reached: {e}")),
    }
}
