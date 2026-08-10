//! The OpenPrompt account (see [`crate::auth`]).
//!
//! All `(async)`: [`auth_sign_in`] blocks for as long as the user takes in the
//! browser, and on the main thread that is a frozen window.

use serde_json::Value;

/// Whether someone is signed in, plus their name/email/picture. Never a token.
#[tauri::command(async)]
pub fn auth_status() -> Value {
    crate::auth::status()
}

/// Open the Cognito hosted UI (federated to Google) and wait for the redirect.
#[tauri::command(async)]
pub fn auth_sign_in() -> Result<Value, String> {
    crate::auth::sign_in()
}

/// Abandon a sign-in the user backed out of, freeing the loopback port.
#[tauri::command(async)]
pub fn auth_cancel_sign_in() {
    crate::auth::cancel();
}

#[tauri::command(async)]
pub fn auth_sign_out() -> Value {
    // Drop the cached plan with the session — the next person to sign in on
    // this machine must not inherit the last one's tier.
    crate::account::forget();
    crate::auth::sign_out()
}

/// Plan, quota and project allowance for the signed-in account.
///
/// Answers from a ~30s cache; `refresh: true` forces a fetch, which is what the
/// Settings screen does when it opens so a tier just changed on the website
/// shows up straight away. Never errors — offline, the last known snapshot
/// comes back marked `stale`.
#[tauri::command(async)]
pub fn account_state(refresh: Option<bool>) -> Value {
    crate::account::snapshot(refresh == Some(true))
}

/// The string [`auth_sign_in`] rejects with when the user cancelled, so the UI
/// can drop it silently instead of showing an error.
#[tauri::command]
pub fn auth_cancelled_message() -> &'static str {
    crate::auth::CANCELLED
}
