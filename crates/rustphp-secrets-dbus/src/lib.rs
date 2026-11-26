//! The D-Bus keyrings of Linux and the BSDs for the password safe: the Secret Service API
//! (GNOME Keyring, KWallet, KeePassXC) and KWallet's native interface.
//!
//! `rustphp-secrets` selects them through [`rustphp_secrets::set_dbus_keyrings`], which the
//! `rustphp` binary calls via [`install`] at start-up. Libraries and tests that only read
//! settings or the encrypted file therefore do not link the D-Bus stack.
#![cfg(all(unix, not(target_os = "macos")))]

use std::sync::Arc;

use rustphp_secrets::Backend;

mod kwallet;
mod secret_service;

/// Registers the Secret Service and KWallet keyrings with `rustphp-secrets`.
pub fn install() {
    rustphp_secrets::set_dbus_keyrings(secret_service_keyring, kwallet::KWallet::connect);
}

fn secret_service_keyring() -> Result<Arc<dyn Backend>, String> {
    secret_service::SecretService::connect().map(|s| Arc::new(s) as Arc<dyn Backend>)
}
