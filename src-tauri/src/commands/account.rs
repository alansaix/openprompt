//! OpenPrompt account commands (see [`crate::auth`]). Sign-in is `async`.

use serde_json::Value;

use crate::store::read_store;

/// Whether someone is signed in, plus their name/email/picture. Never a token.
#[tauri::command(async)]
pub fn auth_status() -> Value {
    crate::auth::status()
}

/// Open the Cognito hosted UI (federated to Google) and wait for the redirect.
#[tauri::command(async)]
pub async fn auth_sign_in() -> Result<Value, String> {
    let status = tauri::async_runtime::spawn_blocking(crate::auth::sign_in)
        .await
        .map_err(|e| e.to_string())??;
    // Startup may have tried to report while signed out (no token). Push the
    // real local count now so the dashboard's "N of 5" matches this machine.
    let n = read_store()["projects"]
        .as_array()
        .map(|p| p.len())
        .unwrap_or(0);
    let _ = tauri::async_runtime::spawn_blocking(move || {
        crate::account::report_projects(n);
    })
    .await;
    Ok(status)
}

/// Abandon a sign-in the user backed out of, freeing the loopback port.
#[tauri::command(async)]
pub fn auth_cancel_sign_in() {
    crate::auth::cancel();
}

#[tauri::command(async)]
pub fn auth_sign_out() -> Value {
    // Drop the cached plan with the session - the next person to sign in on this machine must not inherit the last one's tier.
    crate::account::forget();
    crate::auth::sign_out()
}

/// Plan, quota and project allowance for the signed-in account.
#[tauri::command(async)]
pub async fn account_state(refresh: Option<bool>) -> Value {
    let refresh = refresh == Some(true);
    if refresh {
        // Push local project count before reading the snapshot, so Settings /
        // the dashboard don't briefly show "0 of 5" after a fresh sign-in.
        let n = read_store()["projects"]
            .as_array()
            .map(|p| p.len())
            .unwrap_or(0);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            crate::account::report_projects(n);
        })
        .await;
    }
    crate::account::snapshot(refresh)
}

/// Debounced plan check for UI events (switch project, Agent Mode, …).
#[tauri::command(async)]
pub fn account_sync() -> Value {
    crate::account::sync()
}

/// The string [`auth_sign_in`] rejects with when the user cancelled, so the UI can drop it silently instead of showing an error.
#[tauri::command]
pub fn auth_cancelled_message() -> &'static str {
    crate::auth::CANCELLED
}
