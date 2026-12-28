//! Showing the user's other devices, and everyone they write to, that this device is
//! theirs. Until then it's given no keys to what was written before it signed in, and
//! other people's apps may not trust it.
//!
//! There are two ways: from another device, where both show the same emoji, or with the
//! account's recovery key. Either gives this device the account's own keys, and with
//! them the key backup.

use std::cell::RefCell;

use bus_client::service::error;
use futures_util::StreamExt;
use matrix_sdk::Client;
use matrix_sdk::encryption::VerificationState;
use matrix_sdk::encryption::recovery::RecoveryError;
use matrix_sdk::encryption::verification::{
    CancelInfo, SasState, SasVerification, VerificationRequest, VerificationRequestState,
};
use protocol::BusError;
use protocol::chat::{VerifyEmoji, VerifyEvent, code};

/// Whether the user's other devices trust this one. None if that isn't known yet.
pub fn verified(client: &Client) -> Option<bool> {
    match client.encryption().verification_state().get() {
        VerificationState::Unknown => None,
        VerificationState::Verified => Some(true),
        VerificationState::Unverified => Some(false),
    }
}

/// Cancels a request that's dropped before it's done: the other device stops asking.
struct Asked(VerificationRequest);

impl Drop for Asked {
    fn drop(&mut self) {
        if !self.0.is_done() && !self.0.is_cancelled() {
            let request = self.0.clone();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(async move { request.cancel().await });
            }
        }
    }
}

fn unavailable(e: impl std::fmt::Display) -> BusError {
    error(code::UNAVAILABLE, format!("The server can't be reached: {e}"))
}

fn cancelled(c: Option<CancelInfo>) -> BusError {
    let why = match c {
        Some(c) if c.cancel_code().as_str() == "m.mismatched_sas" => {
            "The emoji weren't the same, so the other device isn't trusted."
        }
        Some(c) if c.cancel_code().as_str() == "m.timeout" => "The other device took too long to answer.",
        _ => "It was cancelled on the other device.",
    };
    error(code::REFUSED, why)
}

/// Verify this device from another of the user's. `say` shows the emoji to compare, and
/// `comparing` holds them meanwhile, for [`answer`].
pub async fn verify(
    client: &Client,
    say: impl AsyncFn(VerifyEvent),
    comparing: &RefCell<Option<SasVerification>>,
) -> Result<(), BusError> {
    let user = client.user_id().ok_or_else(|| error(code::NOT_SIGNED_IN, "not signed in"))?;
    let me = client.encryption().request_user_identity(user).await.map_err(unavailable)?;
    let me = me.ok_or_else(|| error(code::REFUSED, "This account has no other device to verify with."))?;
    let asked = Asked(me.request_verification().await.map_err(unavailable)?);

    let mut states = asked.0.changes();
    let sas = loop {
        match states.next().await {
            Some(VerificationRequestState::Ready { .. }) => {
                // Unless the other device started already, which comes next.
                if let Some(sas) = asked.0.start_sas().await.map_err(unavailable)? {
                    break sas;
                }
            }
            Some(VerificationRequestState::Transitioned { verification }) => match verification.sas() {
                Some(sas) => break sas,
                None => return Err(error(code::REFUSED, "The other device can't compare emoji.")),
            },
            Some(VerificationRequestState::Cancelled(c)) => return Err(cancelled(Some(c))),
            Some(VerificationRequestState::Done) => return Ok(()),
            Some(_) => {}
            None => return Err(cancelled(asked.0.cancel_info())),
        }
    };
    if !sas.we_started() {
        sas.accept().await.map_err(unavailable)?;
    }
    let mut states = sas.changes();
    while let Some(state) = states.next().await {
        match state {
            SasState::KeysExchanged { emojis, .. } => {
                let Some(emojis) = emojis else {
                    return Err(error(code::REFUSED, "The other device can't compare emoji."));
                };
                *comparing.borrow_mut() = Some(sas.clone());
                let emoji = emojis
                    .emojis
                    .iter()
                    .map(|e| VerifyEmoji { symbol: e.symbol.into(), name: e.description.into() });
                say(VerifyEvent::Compare { emoji: emoji.collect() }).await;
            }
            SasState::Done { .. } => return Ok(()),
            SasState::Cancelled(c) => return Err(cancelled(Some(c))),
            _ => {}
        }
    }
    Err(cancelled(sas.cancel_info()))
}

/// The user compared the emoji.
pub async fn answer(sas: SasVerification, same: bool) -> Result<(), BusError> {
    let done = if same { sas.confirm().await } else { sas.mismatch().await };
    done.map_err(unavailable)
}

/// Verify this device with the account's recovery key, or the passphrase it was made from.
pub async fn recover(client: &Client, key: &str) -> Result<(), BusError> {
    client.encryption().recovery().recover(key.trim()).await.map_err(|e| match e {
        RecoveryError::SecretStorage(e) => {
            log::info!("chatd-matrix: a recovery key wasn't taken: {e}");
            error(code::REFUSED, "That isn't this account's recovery key, or it has none.")
        }
        e => unavailable(e),
    })
}
